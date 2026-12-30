//! OpenAI Codex (`codex app-server --stdio`) JSON-RPC 2.0 interactive bidirectional worker runner.

use super::{
    await_live_question, decide_tool_permission, flush_intermediate_agent_response,
    worktree_writable_cargo_target_dir, write_json_line, InteractiveWorkerRequest, StreamThrottle,
    RPC_HANDSHAKE_TIMEOUT, STREAM_THROTTLE,
};
use crate::logging;
use crate::worker::approval::{
    ApprovalBroker, ApprovalDecision, InteractionQuestion, QuestionOption,
};
use crate::worker::permission::{PermissionPolicy, ToolDescriptor};
use crate::worker::provider::{
    append_image_attachment_instructions, default_provider_env, split_model_and_effort,
    truncate_hint,
};
use crate::worker::{kill_process_group_async, WorkerEvent, WorkerPool};
use anyhow::anyhow;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

pub(crate) fn parse_codex_user_input_request(
    params: &Value,
) -> Option<(String, String, Vec<InteractionQuestion>)> {
    let raw_questions = params.get("questions").and_then(|v| v.as_array())?;
    let mut questions = Vec::new();
    for (idx, item) in raw_questions.iter().enumerate() {
        let q_text = item
            .get("question")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if q_text.is_empty() {
            continue;
        }
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("q{}", idx));
        let header = item
            .get("header")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let is_other = item
            .get("isOther")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_secret = item
            .get("isSecret")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let options: Vec<QuestionOption> = item
            .get("options")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|opt| {
                        let label = opt
                            .get("label")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())?
                            .to_string();
                        let description = opt
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        Some(QuestionOption {
                            id: label.clone(),
                            label,
                            description,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        questions.push(InteractionQuestion {
            id,
            header,
            question: q_text,
            allow_other: is_other || options.is_empty(),
            options,
            multi_select: false,
            is_secret,
        });
    }

    if questions.is_empty() {
        return None;
    }

    let title = truncate_hint(&questions[0].question, 96);
    let detail = questions
        .iter()
        .map(|q| {
            if q.header.is_empty() {
                q.question.clone()
            } else {
                format!("[{}] {}", q.header, q.question)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some((title, detail, questions))
}

/// Builds a Codex `app-server` JSON-RPC response for `item/tool/requestUserInput`.
pub(crate) fn build_codex_user_input_response(
    rpc_id: &Value,
    questions: &[InteractionQuestion],
    decision: &ApprovalDecision,
) -> Value {
    let mut answers_obj = serde_json::Map::new();
    if let ApprovalDecision::Answer { answers } = decision {
        for q in questions {
            let vals: Vec<Value> = answers
                .get(&q.id)
                .map(|list| {
                    list.iter()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            answers_obj.insert(q.id.clone(), json!({ "answers": vals }));
        }
    }
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "answers": Value::Object(answers_obj)
        }
    })
}

pub(crate) struct CodexApprovalRequest {
    pub tool_name: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub shell_command: Option<String>,
}

fn shell_quote_argv_token(tok: &str) -> String {
    if !tok.is_empty()
        && tok.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | '@' | '+' | '%')
        })
    {
        tok.to_string()
    } else {
        format!("'{}'", tok.replace('\'', "'\\''"))
    }
}

pub(crate) fn parse_codex_approval_request(
    method: &str,
    params: &Value,
) -> CodexApprovalRequest {
    match method {
        "item/commandExecution/requestApproval" | "execCommandApproval" => {
            let cmd = params
                .get("command")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    params
                        .get("command")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str())
                                .map(shell_quote_argv_token)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                })
                .unwrap_or_default();
            let reason = params.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            let cwd = params.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
            let title = if !cmd.is_empty() {
                truncate_hint(&cmd, 96)
            } else {
                "执行终端命令".to_string()
            };
            // Never auto-allow managed-network escalation approvals as local read-only shell commands.
            let is_network_escalation = params
                .get("networkApprovalContext")
                .map(|v| !v.is_null())
                .unwrap_or(false);
            let shell_command = if cmd.trim().is_empty() || is_network_escalation {
                None
            } else {
                Some(cmd.clone())
            };
            let mut detail = cmd;
            if !cwd.is_empty() {
                detail = format!("{} (cwd: {})", detail, cwd);
            }
            if !reason.is_empty() {
                detail = format!("{}\n{}", detail, reason);
            }
            CodexApprovalRequest {
                tool_name: "command_execution".to_string(),
                kind: "command".to_string(),
                title,
                detail,
                shell_command,
            }
        }
        "item/fileChange/requestApproval" | "applyPatchApproval" => {
            let reason = params.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            let root = params
                .get("grantRoot")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let title = if !root.is_empty() {
                format!("修改文件: {}", truncate_hint(root, 72))
            } else if !reason.is_empty() {
                truncate_hint(reason, 96)
            } else {
                "修改项目文件".to_string()
            };
            let detail = if !reason.is_empty() && !root.is_empty() {
                format!("{}\n目标目录: {}", reason, root)
            } else if !reason.is_empty() {
                reason.to_string()
            } else if !root.is_empty() {
                root.to_string()
            } else {
                serde_json::to_string_pretty(params)
                    .unwrap_or_default()
                    .chars()
                    .take(500)
                    .collect()
            };
            CodexApprovalRequest {
                tool_name: "file_change".to_string(),
                kind: "file_edit".to_string(),
                title,
                detail,
                shell_command: None,
            }
        }
        _ => {
            let reason = params.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            let title = if !reason.is_empty() {
                truncate_hint(reason, 96)
            } else {
                format!("权限申请 ({})", method)
            };
            let detail = serde_json::to_string_pretty(params)
                .unwrap_or_default()
                .chars()
                .take(600)
                .collect();
            CodexApprovalRequest {
                tool_name: method.to_string(),
                kind: "permissions".to_string(),
                title,
                detail,
                shell_command: None,
            }
        }
    }
}

/// Builds a Codex `app-server` JSON-RPC response for an approval server request.
pub(crate) fn build_codex_approval_response(
    rpc_id: &Value,
    method: &str,
    params: &Value,
    decision: &ApprovalDecision,
) -> Value {
    if method == "item/permissions/requestApproval" {
        let result = match decision {
            ApprovalDecision::AllowOnce | ApprovalDecision::Answer { .. } => json!({
                "permissions": params.get("permissions").cloned().unwrap_or_else(|| json!({})),
                "scope": "turn"
            }),
            ApprovalDecision::AllowTask => json!({
                "permissions": params.get("permissions").cloned().unwrap_or_else(|| json!({})),
                "scope": "session"
            }),
            ApprovalDecision::Deny { .. } => json!({
                "permissions": {}
            }),
        };
        return json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": result
        });
    }

    let decision_str = match decision {
        ApprovalDecision::AllowOnce | ApprovalDecision::Answer { .. } => "accept",
        ApprovalDecision::AllowTask => "acceptForSession",
        ApprovalDecision::Deny { .. } => "decline",
    };

    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "decision": decision_str
        }
    })
}


pub(crate) struct CodexMcpElicitation {
    pub raw_tool_name: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub mcp_server: Option<String>,
    pub mcp_tool: Option<String>,
}

/// Parses a Codex `app-server` `mcpServer/elicitation/request` payload into
/// structured fields so it routes through `ToolDescriptor::normalize`
/// and `PermissionPolicy::requires_interactive_approval` like every other tool.
pub(crate) fn parse_codex_mcp_elicitation_request(params: &Value) -> CodexMcpElicitation {
    let server_name = params
        .get("serverName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let server_display = server_name.unwrap_or("mcp");
    let meta = params.get("_meta");
    let tool_hint = meta
        .and_then(|m| {
            m.get("tool_name")
                .or_else(|| m.get("toolName"))
                .or_else(|| m.get("codex_mcp_tool_name"))
                .or_else(|| m.get("tool"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let raw_tool_name = match tool_hint {
        Some(t) => format!("mcp__{}__{}", server_display, t),
        None => format!("mcp__{}", server_display),
    };

    let message = params
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let title = if !message.is_empty() {
        truncate_hint(message, 96)
    } else if let Some(t) = tool_hint {
        format!("MCP 工具 {}/{}", server_display, t)
    } else {
        format!("MCP 工具 {}", server_display)
    };
    let detail = if !message.is_empty() {
        format!("[{}] {}", server_display, message)
    } else {
        serde_json::to_string_pretty(params)
            .unwrap_or_default()
            .chars()
            .take(600)
            .collect()
    };

    CodexMcpElicitation {
        raw_tool_name,
        kind: "tool".to_string(),
        title,
        detail,
        mcp_server: server_name.map(|s| s.to_string()),
        mcp_tool: tool_hint.map(|s| s.to_string()),
    }
}

/// Builds a Codex `app-server` JSON-RPC response for `mcpServer/elicitation/request`.
pub(crate) fn build_codex_mcp_elicitation_response(
    rpc_id: &Value,
    decision: &ApprovalDecision,
) -> Value {
    match decision {
        ApprovalDecision::AllowOnce
        | ApprovalDecision::AllowTask
        | ApprovalDecision::Answer { .. } => json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "action": "accept",
                "content": {}
            }
        }),
        ApprovalDecision::Deny { .. } => json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "action": "decline",
                "content": null
            }
        }),
    }
}

pub(crate) fn is_codex_terminal_item_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "completed"
            | "complete"
            | "done"
            | "failed"
            | "error"
            | "declined"
            | "rejected"
            | "denied"
            | "cancelled"
            | "canceled"
            | "aborted"
            | "interrupted"
            | "timed_out"
            | "timedout"
            | "timeout"
    )
}

/// Returns whether a Codex `app-server` notification belongs to the root thread.
/// In `multi_agent_v2` mode, child subagents emit their own `item/agentMessage/delta`
/// and `turn/completed` notifications with distinct `threadId` values — those MUST NOT
/// pollute the root response or prematurely terminate the root worker.
pub(crate) fn is_root_codex_thread(params: &Value, root_thread_id: &str) -> bool {
    params
        .get("threadId")
        .and_then(|v| v.as_str())
        .map(|tid| tid == root_thread_id)
        .unwrap_or(true)
}

/// Normalizes a Codex `multi_agent_v2` `agentPath` (e.g. `"/root/db_audit"`) to a clean
/// subagent name (`"db_audit"`), returning `None` for the root coordinator itself.
pub(crate) fn normalize_codex_subagent_name(agent_path: &str) -> Option<String> {
    let trimmed = agent_path.trim();
    if trimmed.is_empty() || trimmed == "/root" || trimmed == "root" {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("/root/")
        .or_else(|| trimmed.strip_prefix('/'))
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() || stripped == "root" {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Extracts `agentThreadId -> normalized subagent name` mappings from `subAgentActivity`
/// and `collabAgentToolCall` items so subsequent child-thread tool calls can be attributed.
pub(crate) fn record_codex_subagent_names_from_item(
    item_type: &str,
    item: &Value,
    names: &mut std::collections::HashMap<String, String>,
) {
    match item_type {
        "subAgentActivity" | "sub_agent_activity" => {
            let thread_id = item
                .get("agentThreadId")
                .or_else(|| item.get("agent_thread_id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let agent_path = item
                .get("agentPath")
                .or_else(|| item.get("agent_path"))
                .and_then(|v| v.as_str());
            if let (Some(tid), Some(path)) = (thread_id, agent_path) {
                if let Some(norm) = normalize_codex_subagent_name(path) {
                    names.insert(tid.to_string(), norm);
                }
            }
        }
        "collabAgentToolCall" | "collab_agent_tool_call" => {
            if let (Some(tid), Some(path)) = (
                item.get("agentThreadId")
                    .or_else(|| item.get("agent_thread_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                item.get("agentPath")
                    .or_else(|| item.get("agent_path"))
                    .or_else(|| item.get("agentName"))
                    .or_else(|| item.get("nickname"))
                    .and_then(|v| v.as_str()),
            ) {
                if let Some(norm) = normalize_codex_subagent_name(path) {
                    names.insert(tid.to_string(), norm);
                }
            }
            if let Some(states) = item
                .get("agentsStates")
                .or_else(|| item.get("agents_states"))
                .and_then(|v| v.as_object())
            {
                for (tid, st) in states {
                    if let Some(path) = st
                        .get("agentPath")
                        .or_else(|| st.get("agent_path"))
                        .or_else(|| st.get("agentName"))
                        .or_else(|| st.get("name"))
                        .or_else(|| st.get("nickname"))
                        .and_then(|v| v.as_str())
                    {
                        if let Some(norm) = normalize_codex_subagent_name(path) {
                            names.insert(tid.clone(), norm);
                        }
                    }
                }
            }
            if let Some(receivers) = item
                .get("receiverThreadIds")
                .or_else(|| item.get("receiver_thread_ids"))
                .and_then(|v| v.as_array())
            {
                if receivers.len() == 1 {
                    if let (Some(tid), Some(path)) = (
                        receivers[0]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty()),
                        item.get("agentPath")
                            .or_else(|| item.get("agent_path"))
                            .or_else(|| item.get("agentName"))
                            .or_else(|| item.get("name"))
                            .or_else(|| item.get("nickname"))
                            .and_then(|v| v.as_str()),
                    ) {
                        if let Some(norm) = normalize_codex_subagent_name(path) {
                            names.entry(tid.to_string()).or_insert(norm);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// Resolves the display name for a child Codex thread ID from `names`, falling back
/// to a short deterministic suffix if no `agentPath` has been observed yet.
pub(crate) fn resolve_codex_subagent_name(
    params: &Value,
    names: &std::collections::HashMap<String, String>,
) -> String {
    let Some(tid) = params
        .get("threadId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return "subagent".to_string();
    };
    if let Some(name) = names.get(tid) {
        return name.clone();
    }
    let suffix: String = tid
        .chars()
        .rev()
        .take(6)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if suffix.is_empty() {
        "subagent".to_string()
    } else {
        format!("subagent-{}", suffix)
    }
}

/// Builds deterministic CLI arguments for `codex ... app-server --stdio`, forwarding
/// deduplicated `--add-dir` paths for `req.extra_dirs` and image attachments while strictly
/// keeping peer directories OUT of `sandbox_workspace_write.writable_roots`.
pub(crate) fn build_codex_app_server_launch_args(
    req: &InteractiveWorkerRequest,
) -> (Vec<String>, BTreeMap<String, String>) {
    let mut args: Vec<String> = Vec::new();
    let mut extra_env: BTreeMap<String, String> = BTreeMap::new();

    if req.native_team {
        args.push("-c".to_string());
        args.push("features.multi_agent_v2=true".to_string());
    }
    if let Some(cargo_target) = worktree_writable_cargo_target_dir(req) {
        if let Ok(roots_toml) = serde_json::to_string(&[cargo_target]) {
            args.push("-c".to_string());
            args.push(format!("sandbox_workspace_write.writable_roots={}", roots_toml));
        }
    }

    let mut added_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
    if !req.attachment_paths.is_empty() {
        let att_dir = crate::attachments::attachments_dir()
            .to_string_lossy()
            .to_string();
        let _ = std::fs::create_dir_all(&att_dir);
        if !att_dir.is_empty() && added_dirs.insert(att_dir.clone()) {
            args.push("--add-dir".to_string());
            args.push(att_dir);
        }
    }
    for dir in &req.extra_dirs {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && added_dirs.insert(trimmed.to_string()) {
            args.push("--add-dir".to_string());
            args.push(trimmed.to_string());
        }
    }

    if let Some(url) = req
        .mcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((clean_url, token)) = crate::mcp::split_mcp_url_and_token(url) {
            if let Ok(toml_str) = serde_json::to_string(&clean_url) {
                args.push("-c".to_string());
                args.push(format!("mcp_servers.agent_teams_board.url={}", toml_str));
                args.push("-c".to_string());
                args.push(format!(
                    "mcp_servers.agent_teams_board.bearer_token_env_var=\"{}\"",
                    crate::mcp::CODEX_MCP_TOKEN_ENV_VAR
                ));
                extra_env.insert(crate::mcp::CODEX_MCP_TOKEN_ENV_VAR.to_string(), token);
            }
        } else if let Ok(toml_str) = serde_json::to_string(url) {
            args.push("-c".to_string());
            args.push(format!("mcp_servers.agent_teams_board.url={}", toml_str));
        }
    }

    args.push("app-server".to_string());
    args.push("--stdio".to_string());
    (args, extra_env)
}

/// Builds transient `developerInstructions` enumerating mounted read-only extra directories
/// for Codex threads (never persisted to `tasks.prompt` or `task_events` per `AGENTS.md §1.3`).
pub(crate) fn build_codex_extra_dirs_developer_instructions(
    req: &InteractiveWorkerRequest,
) -> Option<String> {
    let mut dirs: Vec<&str> = Vec::new();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for d in &req.extra_dirs {
        let trimmed = d.trim();
        if !trimmed.is_empty() && seen.insert(trimmed) {
            dirs.push(trimmed);
        }
    }
    if dirs.is_empty() {
        return None;
    }
    let list = dirs
        .into_iter()
        .map(|d| format!("- {}", d))
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!(
        "Additional read-only mounted reference directories (do not modify files inside these paths):\n{}",
        list
    ))
}

pub(super) async fn run_codex_app_server_worker(
    req: InteractiveWorkerRequest,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let (launch_args, mcp_env) = build_codex_app_server_launch_args(&req);
    let mut extra_env = default_provider_env();
    for (k, v) in &req.extra_env {
        extra_env.insert(k.clone(), v.clone());
    }
    for (k, v) in mcp_env {
        extra_env.insert(k, v);
    }

    let mut cmd = Command::new(&req.binary_path);
    cmd.current_dir(&req.workdir)
        .args(&launch_args)
        .envs(extra_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    {
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: req.task_id,
                run_id: req.run_id,
                message: format!("无法启动 codex app-server ({}): {}", req.binary_path, e),
            });
            return;
        }
    };

    let pid = child.id().unwrap_or(0);
    if pid > 0 {
        workers.set_pid(&req.task_id, req.run_id, pid);
    }

    let mut stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            kill_process_group_async(pid).await;
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: req.task_id,
                run_id: req.run_id,
                message: "无法获取 codex app-server stdin 管道".into(),
            });
            return;
        }
    };
    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            kill_process_group_async(pid).await;
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: req.task_id,
                run_id: req.run_id,
                message: "无法获取 codex app-server stdout 管道".into(),
            });
            return;
        }
    };
    let stderr = child.stderr.take();
    let stderr_handle = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(se) = stderr {
            let mut r = BufReader::new(se).lines();
            while let Ok(Some(line)) = r.next_line().await {
                if !line.trim().is_empty() {
                    logging::warn("worker-codex-appserver-stderr", &line);
                    if buf.len() < 4000 {
                        buf.push_str(&line);
                        buf.push('\n');
                    }
                }
            }
        }
        buf
    });

    let mut lines = BufReader::new(stdout).lines();
    let mut next_id: u64 = 1;

    enum RpcOutcome {
        Ok(Value),
        Err(anyhow::Error),
        Cancelled,
    }

    // Cancellable handshake RPC helper: clicking Stop immediately aborts instead of waiting 30s.
    async fn codex_rpc(
        stdin: &mut ChildStdin,
        lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        next_id: &mut u64,
        cancel_rx: &mut oneshot::Receiver<()>,
        method: &str,
        params: Value,
    ) -> RpcOutcome {
        let id = *next_id;
        *next_id += 1;
        let payload = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => return RpcOutcome::Cancelled,
            res = write_json_line(stdin, &payload) => {
                if let Err(e) = res {
                    return RpcOutcome::Err(e);
                }
            }
        }
        let fut = async {
            while let Some(line) = lines.next_line().await? {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                    if val.get("id").and_then(|v| v.as_u64()) == Some(id) && val.get("method").is_none()
                    {
                        if let Some(err) = val.get("error") {
                            return Err(anyhow!("codex {} 失败: {}", method, err));
                        }
                        return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
            }
            Err(anyhow!("codex app-server 在 {} 期间意外退出", method))
        };
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => RpcOutcome::Cancelled,
            res = tokio::time::timeout(RPC_HANDSHAKE_TIMEOUT, fut) => match res {
                Ok(Ok(val)) => RpcOutcome::Ok(val),
                Ok(Err(e)) => RpcOutcome::Err(e),
                Err(_) => RpcOutcome::Err(anyhow!("codex {} 响应超时", method)),
            },
        }
    }

    macro_rules! abort_handshake_cancelled {
        () => {{
            approvals.cancel_for_task(&req.task_id);
            kill_process_group_async(pid).await;
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = event_tx.send(WorkerEvent::Stream {
                task_id: req.task_id.clone(),
                run_id: req.run_id,
                active: false,
                text: String::new(),
            });
            let _ = event_tx.send(WorkerEvent::Stopped {
                task_id: req.task_id,
                run_id: req.run_id,
            });
            return;
        }};
    }

    // 1. initialize
    match codex_rpc(
        &mut stdin,
        &mut lines,
        &mut next_id,
        &mut cancel_rx,
        "initialize",
        json!({ "clientInfo": { "name": "agent-teams", "version": "0.2.0" } }),
    )
    .await
    {
        RpcOutcome::Ok(_) => {}
        RpcOutcome::Cancelled => abort_handshake_cancelled!(),
        RpcOutcome::Err(e) => {
            kill_process_group_async(pid).await;
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: req.task_id,
                run_id: req.run_id,
                message: e.to_string(),
            });
            return;
        }
    }

    let (approval_policy, sandbox_mode, reviewer) =
        PermissionPolicy::codex_app_server_policy_for_policy(req.mode, &req.write_policy);
    let (base_model, reasoning_effort) = split_model_and_effort(&req.model);
    let extra_dirs_instructions = build_codex_extra_dirs_developer_instructions(&req);

    // 2. thread/resume or thread/start
    let mut thread_id = String::new();
    if let Some(ref saved_tid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        let mut resume_params = json!({
            "threadId": saved_tid,
            "cwd": req.workdir,
            "approvalPolicy": approval_policy,
            "approvalsReviewer": reviewer,
            "sandbox": sandbox_mode
        });
        if !base_model.is_empty() {
            resume_params["model"] = json!(base_model);
        }
        if let Some(ref dev_instr) = extra_dirs_instructions {
            resume_params["developerInstructions"] = json!(dev_instr);
        }
        match codex_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            &mut cancel_rx,
            "thread/resume",
            resume_params,
        )
        .await
        {
            RpcOutcome::Ok(res) => {
                thread_id = res
                    .get("thread")
                    .and_then(|t| t.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(saved_tid)
                    .to_string();
            }
            RpcOutcome::Cancelled => abort_handshake_cancelled!(),
            RpcOutcome::Err(_) => {}
        }
    }

    if thread_id.is_empty() {
        let mut start_params = json!({
            "cwd": req.workdir,
            "approvalPolicy": approval_policy,
            "approvalsReviewer": reviewer,
            "sandbox": sandbox_mode
        });
        if !base_model.is_empty() {
            start_params["model"] = json!(base_model);
        }
        if let Some(ref dev_instr) = extra_dirs_instructions {
            start_params["developerInstructions"] = json!(dev_instr);
        }
        match codex_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            &mut cancel_rx,
            "thread/start",
            start_params,
        )
        .await
        {
            RpcOutcome::Ok(res) => {
                if let Some(tid) = res
                    .get("thread")
                    .and_then(|t| t.get("id"))
                    .or_else(|| res.get("threadId"))
                    .and_then(|v| v.as_str())
                {
                    thread_id = tid.to_string();
                } else {
                    kill_process_group_async(pid).await;
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    let _ = event_tx.send(WorkerEvent::Error {
                        task_id: req.task_id,
                        run_id: req.run_id,
                        message: "codex thread/start 未返回 threadId".into(),
                    });
                    return;
                }
            }
            RpcOutcome::Cancelled => abort_handshake_cancelled!(),
            RpcOutcome::Err(e) => {
                kill_process_group_async(pid).await;
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = event_tx.send(WorkerEvent::Error {
                    task_id: req.task_id,
                    run_id: req.run_id,
                    message: e.to_string(),
                });
                return;
            }
        }
    }

    let _ = event_tx.send(WorkerEvent::Init {
        task_id: req.task_id.clone(),
        run_id: req.run_id,
        conversation_id: thread_id.clone(),
        model: if base_model.is_empty() {
            None
        } else {
            Some(base_model.to_string())
        },
    });

    // 3. turn/start
    let codex_base_prompt = if req.native_team {
        format!(
            "{}\n\n[Codex multi_agent_v2 原生多 Agent 模式已启用：请将独立子模块并行委派给子 Agent 协同完成，并在收尾时统一验证与汇总]",
            req.prompt
        )
    } else {
        req.prompt.clone()
    };
    let effective_prompt =
        append_image_attachment_instructions(&codex_base_prompt, &req.attachment_paths, "read_file");
    let mut turn_params = json!({
        "threadId": thread_id,
        "input": [{ "type": "text", "text": effective_prompt }]
    });
    if let Some(eff) = reasoning_effort {
        turn_params["effort"] = json!(eff);
    }
    match codex_rpc(
        &mut stdin,
        &mut lines,
        &mut next_id,
        &mut cancel_rx,
        "turn/start",
        turn_params,
    )
    .await
    {
        RpcOutcome::Ok(_) => {}
        RpcOutcome::Cancelled => abort_handshake_cancelled!(),
        RpcOutcome::Err(e) => {
            kill_process_group_async(pid).await;
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: req.task_id,
                run_id: req.run_id,
                message: e.to_string(),
            });
            return;
        }
    }

    let mut accumulated_response = String::new();
    let mut last_flushed_response: Option<String> = None;
    let mut current_root_msg_item_id: Option<String> = None;
    let mut last_root_final_answer: Option<String> = None;
    let mut last_tokens: Option<i64> = None;
    let mut stream_throttle = StreamThrottle::new(STREAM_THROTTLE);
    let mut allow_all_for_run = false;
    let mut cancelled = false;
    let mut saw_terminal = false;
    let mut subagent_thread_names: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut subagent_last_text: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                cancelled = true;
                break;
            }
            _ = stream_throttle.next_flush() => {
                stream_throttle.flush_if_dirty(&req, &event_tx, &accumulated_response);
            }
            line_res = lines.next_line() => {
                let Ok(Some(line)) = line_res else {
                    break;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };

                let method = val.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let has_id = val.get("id").is_some();

                // Server-initiated RPC request (structured questions + approvals!)
                if has_id && !method.is_empty() {
                    let rpc_id = val.get("id").cloned().unwrap_or(Value::Null);
                    let params = val.get("params").cloned().unwrap_or(Value::Null);
                    if method == "item/tool/requestUserInput" {
                        if let Some((title, detail, questions)) =
                            parse_codex_user_input_request(&params)
                        {
                            let Some(decision) = await_live_question(
                                &req,
                                &approvals,
                                &event_tx,
                                &mut cancel_rx,
                                "requestUserInput".to_string(),
                                title,
                                detail,
                                questions.clone(),
                            )
                            .await
                            else {
                                cancelled = true;
                                break;
                            };
                            let resp = build_codex_user_input_response(
                                &rpc_id,
                                &questions,
                                &decision,
                            );
                            if let Err(e) = write_json_line(&mut stdin, &resp).await {
                                logging::warn(
                                    "worker-codex-appserver",
                                    &format!("回写选项确认响应失败: {}", e),
                                );
                                break;
                            }
                            continue;
                        }
                    }

                    if method == "mcpServer/elicitation/request" {
                        let elicitation = parse_codex_mcp_elicitation_request(&params);
                        let desc = ToolDescriptor::normalize(
                            &elicitation.raw_tool_name,
                            elicitation.mcp_server.as_deref(),
                            elicitation.mcp_tool.as_deref(),
                        );
                        let Some(decision) = decide_tool_permission(
                            &req,
                            &approvals,
                            &event_tx,
                            &mut allow_all_for_run,
                            &mut cancel_rx,
                            desc,
                            elicitation.kind,
                            elicitation.title,
                            elicitation.detail,
                            None,
                            Some(&params),
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
                        workers.record_activity(
                            &req.task_id,
                            req.run_id,
                            chrono::Utc::now().timestamp_millis(),
                        );
                        if matches!(decision, ApprovalDecision::Deny { .. }) {
                            if let Some(iid) = params
                                .get("itemId")
                                .or_else(|| params.get("item_id"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                workers.record_tool_finished(&req.task_id, req.run_id, iid);
                            }
                        }
                        let resp = build_codex_mcp_elicitation_response(&rpc_id, &decision);
                        if let Err(e) = write_json_line(&mut stdin, &resp).await {
                            logging::warn(
                                "worker-codex-appserver",
                                &format!("回写 MCP 审批响应失败: {}", e),
                            );
                            break;
                        }
                        continue;
                    }

                    let is_approval = matches!(
                        method,
                        "item/commandExecution/requestApproval"
                            | "item/fileChange/requestApproval"
                            | "item/permissions/requestApproval"
                            | "applyPatchApproval"
                            | "execCommandApproval"
                    );
                    if is_approval {
                        let parsed = parse_codex_approval_request(method, &params);
                        let desc = ToolDescriptor::normalize_with_input(
                            &parsed.tool_name,
                            None,
                            None,
                            Some(&params),
                        );
                        let Some(decision) = decide_tool_permission(
                            &req,
                            &approvals,
                            &event_tx,
                            &mut allow_all_for_run,
                            &mut cancel_rx,
                            desc,
                            parsed.kind,
                            parsed.title,
                            parsed.detail,
                            parsed.shell_command.as_deref(),
                            Some(&params),
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
                        workers.record_activity(
                            &req.task_id,
                            req.run_id,
                            chrono::Utc::now().timestamp_millis(),
                        );
                        if matches!(decision, ApprovalDecision::Deny { .. }) {
                            if let Some(iid) = params
                                .get("itemId")
                                .or_else(|| params.get("item_id"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                workers.record_tool_finished(&req.task_id, req.run_id, iid);
                            }
                        }
                        let resp =
                            build_codex_approval_response(&rpc_id, method, &params, &decision);
                        if let Err(e) = write_json_line(&mut stdin, &resp).await {
                            logging::warn(
                                "worker-codex-appserver",
                                &format!("回写审批响应失败: {}", e),
                            );
                            break;
                        }
                    } else {
                        // Safe non-blocking rejection for unsupported server requests so app-server never stalls
                        let _ = write_json_line(
                            &mut stdin,
                            &json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "error": { "code": -32601, "message": format!("Unsupported request: {}", method) }
                            }),
                        )
                        .await;
                    }
                    continue;
                }

                // Server notifications
                let params = val.get("params").cloned().unwrap_or(Value::Null);
                let is_root_thread = is_root_codex_thread(&params, &thread_id);
                let codex_scope = if is_root_thread {
                    None
                } else {
                    params
                        .get("threadId")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                };
                match method {
                    "item/agentMessage/delta" => {
                        workers.record_activity(
                            &req.task_id,
                            req.run_id,
                            chrono::Utc::now().timestamp_millis(),
                        );
                        workers.mark_tool_wave_boundary(&req.task_id, req.run_id, codex_scope);
                        if !is_root_thread {
                            continue;
                        }
                        let delta = params.get("delta").and_then(|v| v.as_str()).unwrap_or("");
                        if !delta.is_empty() {
                            let item_id = params
                                .get("itemId")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);
                            if item_id.is_some()
                                && current_root_msg_item_id.is_some()
                                && item_id != current_root_msg_item_id
                                && !accumulated_response.trim_end().is_empty()
                            {
                                accumulated_response.push_str("\n\n");
                            }
                            if item_id.is_some() {
                                current_root_msg_item_id = item_id;
                            }
                            accumulated_response.push_str(delta);
                            stream_throttle.push(
                                &req,
                                &event_tx,
                                &accumulated_response,
                                false,
                            );
                        }
                    }
                    "item/started" | "item/completed" => {
                        let Some(item) = params.get("item") else {
                            continue;
                        };
                        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        record_codex_subagent_names_from_item(
                            item_type,
                            item,
                            &mut subagent_thread_names,
                        );
                        match item_type {
                            "agentMessage" | "agent_message" => {
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                                workers.mark_tool_wave_boundary(
                                    &req.task_id,
                                    req.run_id,
                                    codex_scope,
                                );
                                if is_root_thread && method == "item/completed" {
                                    if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
                                        let trimmed_txt = txt.trim();
                                        if !trimmed_txt.is_empty() {
                                            if item.get("phase").and_then(|v| v.as_str())
                                                == Some("final_answer")
                                            {
                                                last_root_final_answer =
                                                    Some(trimmed_txt.to_string());
                                            }
                                            if accumulated_response.trim().is_empty() {
                                                accumulated_response = trimmed_txt.to_string();
                                            }
                                        }
                                    }
                                } else if !is_root_thread && method == "item/completed" {
                                    if let (Some(child_tid), Some(txt)) = (
                                        params.get("threadId").and_then(|v| v.as_str()),
                                        item.get("text").and_then(|v| v.as_str()),
                                    ) {
                                        let trimmed_txt = txt.trim();
                                        if !trimmed_txt.is_empty() {
                                            subagent_last_text.insert(
                                                child_tid.to_string(),
                                                trimmed_txt.to_string(),
                                            );
                                        }
                                    }
                                }
                            }
                            "commandExecution" | "command_execution" => {
                                if is_root_thread {
                                    stream_throttle.clear();
                                    flush_intermediate_agent_response(
                                        &req,
                                        &event_tx,
                                        &mut accumulated_response,
                                        &mut last_flushed_response,
                                        last_tokens,
                                    );
                                }
                                let cmd_str = item
                                    .get("command")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let status = item
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(if method == "item/completed" { "completed" } else { "running" });
                                let item_call_id = item
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.trim().is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("command_execution:{}", cmd_str));
                                if method == "item/completed"
                                    || is_codex_terminal_item_status(status)
                                {
                                    workers.record_tool_finished(
                                        &req.task_id,
                                        req.run_id,
                                        &item_call_id,
                                    );
                                } else {
                                    workers.record_tool_started_in_scope(
                                        &req.task_id,
                                        req.run_id,
                                        codex_scope,
                                        &item_call_id,
                                        "command_execution",
                                        cmd_str,
                                        chrono::Utc::now().timestamp_millis(),
                                    );
                                }
                                let is_err = status == "failed" || status == "declined";
                                let base_summary = if cmd_str.is_empty() {
                                    format!("执行命令 ({})", status)
                                } else if is_err {
                                    format!("⚠ 执行命令 失败: {}", truncate_hint(cmd_str, 64))
                                } else {
                                    format!("执行命令: {}", truncate_hint(cmd_str, 64))
                                };
                                let base_raw = format!("[tool:command_execution {}] {}", status, cmd_str);
                                let (summary, raw_content) = if !is_root_thread {
                                    let subagent_name = resolve_codex_subagent_name(
                                        &params,
                                        &subagent_thread_names,
                                    );
                                    (
                                        format!("@{} · {}", subagent_name, base_summary),
                                        format!("[@{}] {}", subagent_name, base_raw),
                                    )
                                } else {
                                    (base_summary, base_raw)
                                };
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content,
                                    total_tokens: last_tokens,
                                });
                            }
                            "fileChange" | "file_change" => {
                                if is_root_thread {
                                    stream_throttle.clear();
                                    flush_intermediate_agent_response(
                                        &req,
                                        &event_tx,
                                        &mut accumulated_response,
                                        &mut last_flushed_response,
                                        last_tokens,
                                    );
                                }
                                let status = item
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(if method == "item/completed" { "completed" } else { "running" });
                                let base_summary = format!("修改代码 ({})", status);
                                let base_raw = format!("[tool:file_change {}]", status);
                                let (summary, raw_content) = if !is_root_thread {
                                    let subagent_name = resolve_codex_subagent_name(
                                        &params,
                                        &subagent_thread_names,
                                    );
                                    (
                                        format!("@{} · {}", subagent_name, base_summary),
                                        format!("[@{}] {}", subagent_name, base_raw),
                                    )
                                } else {
                                    (base_summary, base_raw)
                                };
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content,
                                    total_tokens: last_tokens,
                                });
                            }
                            "mcpToolCall" | "mcp_tool_call" => {
                                if is_root_thread {
                                    stream_throttle.clear();
                                    flush_intermediate_agent_response(
                                        &req,
                                        &event_tx,
                                        &mut accumulated_response,
                                        &mut last_flushed_response,
                                        last_tokens,
                                    );
                                }
                                let server = item
                                    .get("server")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("mcp");
                                let tool = item
                                    .get("tool")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("tool");
                                let status = item
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(if method == "item/completed" { "completed" } else { "inProgress" });
                                let item_call_id = item
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.trim().is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("mcp:{}/{}", server, tool));
                                if method == "item/completed"
                                    || is_codex_terminal_item_status(status)
                                {
                                    workers.record_tool_finished(
                                        &req.task_id,
                                        req.run_id,
                                        &item_call_id,
                                    );
                                } else {
                                    workers.record_tool_started_in_scope(
                                        &req.task_id,
                                        req.run_id,
                                        codex_scope,
                                        &item_call_id,
                                        &format!("mcp/{}/{}", server, tool),
                                        &format!("{}/{}", server, tool),
                                        chrono::Utc::now().timestamp_millis(),
                                    );
                                }
                                let err_msg = item
                                    .get("error")
                                    .and_then(|e| {
                                        e.get("message")
                                            .and_then(|v| v.as_str())
                                            .or_else(|| e.as_str())
                                    })
                                    .unwrap_or("");
                                let desc = ToolDescriptor::normalize(
                                    &format!("mcp__{}__{}", server, tool),
                                    Some(server),
                                    Some(tool),
                                );
                                let is_err = status == "failed" || !err_msg.is_empty();
                                let base_summary = if is_err {
                                    format!(
                                        "⚠ {} 失败{}",
                                        desc.display_label,
                                        if err_msg.is_empty() {
                                            String::new()
                                        } else {
                                            format!(": {}", truncate_hint(err_msg, 64))
                                        }
                                    )
                                } else {
                                    format!("{} ({})", desc.display_label, status)
                                };
                                let base_raw = format!(
                                    "[tool:mcp/{}/{} {}]{}",
                                    server,
                                    tool,
                                    status,
                                    if err_msg.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" {}", err_msg)
                                    }
                                );
                                let (summary, raw_content) = if !is_root_thread {
                                    let subagent_name = resolve_codex_subagent_name(
                                        &params,
                                        &subagent_thread_names,
                                    );
                                    (
                                        format!("@{} · {}", subagent_name, base_summary),
                                        format!("[@{}] {}", subagent_name, base_raw),
                                    )
                                } else {
                                    (base_summary, base_raw)
                                };
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content,
                                    total_tokens: last_tokens,
                                });
                            }
                            "collabAgentToolCall" | "collab_agent_tool_call" => {
                                let tool = item
                                    .get("tool")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("agent");
                                let status = item
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(if method == "item/completed" { "completed" } else { "inProgress" });
                                let prompt_hint = item
                                    .get("prompt")
                                    .and_then(|v| v.as_str())
                                    .map(|p| truncate_hint(p, 56))
                                    .unwrap_or_default();
                                let summary = if prompt_hint.is_empty() {
                                    format!("协同子 Agent · {} ({})", tool, status)
                                } else {
                                    format!("协同子 Agent · {}: {}", tool, prompt_hint)
                                };
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content: format!("[tool:collab/{} {}] {}", tool, status, prompt_hint),
                                    total_tokens: last_tokens,
                                });
                            }
                            "subAgentActivity" | "sub_agent_activity" => {
                                // Emit once per activity item (`item/completed`) to avoid duplicate rows
                                if method != "item/completed" {
                                    continue;
                                }
                                let agent_path = item
                                    .get("agentPath")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("subagent");
                                let kind = item
                                    .get("kind")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("activity");
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: format!("子 Agent {} · {}", agent_path, kind),
                                    raw_content: format!("[subagent:{} {}]", agent_path, kind),
                                    total_tokens: last_tokens,
                                });
                            }
                            _ => {}
                        }
                    }
                    "thread/tokenUsage/updated" => {
                        workers.record_activity(
                            &req.task_id,
                            req.run_id,
                            chrono::Utc::now().timestamp_millis(),
                        );
                        if let Some(tot) = params
                            .get("tokenUsage")
                            .and_then(|u| u.get("total"))
                            .and_then(|t| t.get("totalTokens"))
                            .and_then(|v| v.as_i64())
                        {
                            last_tokens = Some(tot);
                        }
                    }
                    "turn/completed" => {
                        if !is_root_thread {
                            // Child subagent turn finished: clear any active tools scoped to
                            // this child thread, emit its final report if captured, and keep
                            // listening until the root thread finishes!
                            let child_tid = params
                                .get("threadId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !child_tid.trim().is_empty() {
                                workers.finish_tools_for_scope(&req.task_id, req.run_id, child_tid);
                            }
                            let report_text = subagent_last_text
                                .remove(child_tid)
                                .filter(|s| !s.trim().is_empty())
                                .or_else(|| {
                                    let turn = params.get("turn").unwrap_or(&params);
                                    turn.get("items")
                                        .and_then(|v| v.as_array())
                                        .and_then(|items| {
                                            items.iter().rev().find_map(|it| {
                                                let ty = it
                                                    .get("type")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("");
                                                if ty == "agentMessage" || ty == "agent_message" {
                                                    it.get("text")
                                                        .and_then(|v| v.as_str())
                                                        .map(str::trim)
                                                        .filter(|s| !s.is_empty())
                                                        .map(str::to_string)
                                                } else {
                                                    None
                                                }
                                            })
                                        })
                                });
                            if let Some(txt) = report_text {
                                let subagent_name = resolve_codex_subagent_name(
                                    &params,
                                    &subagent_thread_names,
                                );
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "subagent_report".to_string(),
                                    summary_text: format!("子 Agent @{} 已回报结果", subagent_name),
                                    raw_content: format!(
                                        "[subagent_report:{}] {}",
                                        subagent_name,
                                        truncate_hint(&txt, 4000)
                                    ),
                                    total_tokens: last_tokens,
                                });
                            }
                            continue;
                        }
                        saw_terminal = true;
                        workers.clear_active_tools(&req.task_id, req.run_id);
                        stream_throttle.clear();
                        let _ = event_tx.send(WorkerEvent::Stream {
                            task_id: req.task_id.clone(),
                            run_id: req.run_id,
                            active: false,
                            text: String::new(),
                        });
                        let turn = params.get("turn").unwrap_or(&params);
                        let status = turn
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("completed");
                        if status == "failed" {
                            let err_msg = turn
                                .get("error")
                                .and_then(|e| e.get("message"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("codex 任务执行失败")
                                .to_string();
                            let _ = event_tx.send(WorkerEvent::Error {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                message: err_msg,
                            });
                        } else {
                            // Extract final text from turn.items if streaming deltas were empty
                            if accumulated_response.trim().is_empty() {
                                if let Some(items) = turn.get("items").and_then(|v| v.as_array()) {
                                    for it in items.iter().rev() {
                                        if it.get("type").and_then(|v| v.as_str())
                                            == Some("agentMessage")
                                        {
                                            if let Some(txt) =
                                                it.get("text").and_then(|v| v.as_str())
                                            {
                                                if !txt.trim().is_empty() {
                                                    accumulated_response = txt.to_string();
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            let final_resp = if let Some(ans) = last_root_final_answer.take() {
                                ans
                            } else if !accumulated_response.trim().is_empty() {
                                accumulated_response.clone()
                            } else if let Some(prev) = last_flushed_response.take() {
                                prev
                            } else {
                                "任务已执行结束。".to_string()
                            };
                            let _ = event_tx.send(WorkerEvent::Done {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                response: final_resp,
                                total_tokens: last_tokens,
                                denied_actions: vec![],
                            });
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    approvals.cancel_for_task(&req.task_id);
    kill_process_group_async(pid).await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    let stderr_text = stderr_handle.await.unwrap_or_default();

    if cancelled {
        let _ = event_tx.send(WorkerEvent::Stream {
            task_id: req.task_id.clone(),
            run_id: req.run_id,
            active: false,
            text: String::new(),
        });
        let _ = event_tx.send(WorkerEvent::Stopped {
            task_id: req.task_id,
            run_id: req.run_id,
        });
    } else if !saw_terminal {
        let detail = stderr_text.trim();
        let msg = if detail.is_empty() {
            "codex app-server 进程意外退出".to_string()
        } else {
            format!(
                "codex app-server 进程意外退出: {}",
                truncate_hint(detail, 300)
            )
        };
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: msg,
        });
    }
}

#[cfg(all(test, unix))]
mod handshake_cancel_tests {
    use super::*;
    use crate::worker::permission::PermissionMode;
    use std::time::Duration;

    #[tokio::test]
    async fn test_codex_handshake_cancel_emits_stopped_immediately() {
        let dir = std::env::temp_dir().join(format!("codex-cancel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("hang-codex.sh");
        std::fs::write(&stub, "#!/bin/sh\nsleep 30\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&stub).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&stub, perms).unwrap();
        }

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-codex-cancel".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-codex-cancel".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "codex".into(),
            binary_path: stub.to_string_lossy().to_string(),
            workdir: dir.to_string_lossy().to_string(),
            prompt: "hi".into(),
            mode: PermissionMode::Turbo,
            model: String::new(),
            session_id: None,
            attachment_paths: vec![],
            extra_dirs: vec![],
            mcp_url: None,
            native_team: false,
            write_policy: crate::worker::permission::WorkspaceWritePolicy::scoped_to_workdir(
                &dir,
                vec![],
            ),
            extra_env: std::collections::BTreeMap::new(),
        };

        let start = std::time::Instant::now();
        let handle = tokio::spawn(async move {
            run_codex_app_server_worker(req, event_tx, workers, approvals, cancel_rx).await;
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        let _ = cancel_tx.send(());

        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("codex handshake should cancel promptly, not block for 30s")
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));

        let mut saw_stopped = false;
        while let Ok(ev) = event_rx.try_recv() {
            if matches!(ev, WorkerEvent::Stopped { task_id, .. } if task_id == "t-codex-cancel") {
                saw_stopped = true;
            }
        }
        assert!(saw_stopped, "expected WorkerEvent::Stopped on handshake cancel");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::worker::permission::PermissionMode;
    use std::collections::HashMap;

    #[test]
    fn test_parse_and_build_codex_user_input_edge_cases() {
        // Missing or blank questions return None
        assert!(parse_codex_user_input_request(&json!({})).is_none());
        assert!(
            parse_codex_user_input_request(&json!({ "questions": [{ "question": "  " }] }))
                .is_none()
        );

        // Secret free-text question without options (allow_other automatically true) + optioned question
        let params = json!({
            "questions": [
                {
                    "header": "Secrets",
                    "question": "Enter API token",
                    "isOther": false,
                    "isSecret": true,
                    "options": []
                },
                {
                    "id": "env",
                    "question": "Select environment",
                    "isOther": false,
                    "isSecret": false,
                    "options": [
                        { "label": " ", "description": "ignored" },
                        { "label": "Staging", "description": "Pre-prod" }
                    ]
                }
            ]
        });
        let (title, detail, questions) = parse_codex_user_input_request(&params).unwrap();
        assert_eq!(title, "Enter API token");
        assert_eq!(detail, "[Secrets] Enter API token\nSelect environment");
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].id, "q0");
        assert!(questions[0].allow_other);
        assert!(questions[0].is_secret);
        assert_eq!(questions[1].id, "env");
        assert!(!questions[1].allow_other);
        assert!(!questions[1].is_secret);
        assert_eq!(questions[1].options.len(), 1);

        // Answer trims whitespace and emits empty array for unanswered question
        let mut ans = HashMap::new();
        ans.insert("q0".to_string(), vec![" tok-123 ".into(), "".into()]);
        let resp = build_codex_user_input_response(
            &json!("rpc-q1"),
            &questions,
            &ApprovalDecision::Answer { answers: ans },
        );
        assert_eq!(resp["id"], "rpc-q1");
        assert_eq!(resp["result"]["answers"]["q0"]["answers"], json!(["tok-123"]));
        assert_eq!(resp["result"]["answers"]["env"]["answers"], json!([]));

        // Deny produces empty answers object
        let deny_resp = build_codex_user_input_response(
            &json!(8),
            &questions,
            &ApprovalDecision::Deny { reason: None },
        );
        assert_eq!(deny_resp["result"]["answers"], json!({}));
    }

    #[test]
    fn test_parse_codex_approval_request_variants_and_network_escalation() {
        // Argv array quoting (including spaces and single quotes)
        let argv_params = json!({
            "command": ["git", "commit", "-m", "fix it's bug"],
            "cwd": "/repo",
            "reason": "commit fix"
        });
        let parsed = parse_codex_approval_request("execCommandApproval", &argv_params);
        assert_eq!(parsed.tool_name, "command_execution");
        assert_eq!(parsed.kind, "command");
        assert_eq!(
            parsed.shell_command.as_deref(),
            Some("git commit -m 'fix it'\\''s bug'")
        );
        assert!(parsed.detail.contains("(cwd: /repo)"));
        assert!(parsed.detail.contains("commit fix"));

        // Managed network escalation MUST clear shell_command so it is never auto-allowed as read-only
        let net_params = json!({
            "command": "curl https://api.example.com",
            "networkApprovalContext": { "host": "api.example.com" }
        });
        let net_parsed =
            parse_codex_approval_request("item/commandExecution/requestApproval", &net_params);
        assert!(net_parsed.shell_command.is_none());

        // File change approval with grantRoot + reason
        let patch_params = json!({
            "grantRoot": "/workspace/crates",
            "reason": "Apply refactor patch"
        });
        let patch = parse_codex_approval_request("applyPatchApproval", &patch_params);
        assert_eq!(patch.tool_name, "file_change");
        assert_eq!(patch.kind, "file_edit");
        assert!(patch.title.contains("/workspace/crates"));
        assert!(patch.detail.contains("Apply refactor patch"));
        assert!(patch.detail.contains("目标目录: /workspace/crates"));

        // Permissions request approval & response scoping (turn / session / deny)
        let perm_params = json!({
            "reason": "Write outside sandbox",
            "permissions": { "fileSystem": { "write": ["/tmp/out"] } }
        });
        let perm_parsed =
            parse_codex_approval_request("item/permissions/requestApproval", &perm_params);
        assert_eq!(perm_parsed.kind, "permissions");
        assert_eq!(perm_parsed.title, "Write outside sandbox");

        let once = build_codex_approval_response(
            &json!(1),
            "item/permissions/requestApproval",
            &perm_params,
            &ApprovalDecision::AllowOnce,
        );
        assert_eq!(once["result"]["scope"], "turn");
        assert_eq!(once["result"]["permissions"], perm_params["permissions"]);

        let session = build_codex_approval_response(
            &json!(2),
            "item/permissions/requestApproval",
            &perm_params,
            &ApprovalDecision::AllowTask,
        );
        assert_eq!(session["result"]["scope"], "session");

        let denied = build_codex_approval_response(
            &json!(3),
            "item/permissions/requestApproval",
            &perm_params,
            &ApprovalDecision::Deny { reason: None },
        );
        assert_eq!(denied["result"], json!({ "permissions": {} }));
    }

    #[test]
    fn test_parse_codex_mcp_elicitation_fallbacks() {
        // Fallback when serverName, tool_name, and message are missing
        let minimal = parse_codex_mcp_elicitation_request(&json!({ "mode": "form" }));
        assert_eq!(minimal.raw_tool_name, "mcp__mcp");
        assert!(minimal.mcp_server.is_none());
        assert!(minimal.mcp_tool.is_none());
        assert_eq!(minimal.title, "MCP 工具 mcp");

        // Alternate `_meta.codex_mcp_tool_name` key without message
        let alt = parse_codex_mcp_elicitation_request(&json!({
            "serverName": "linear",
            "_meta": { "codex_mcp_tool_name": "list_issues" }
        }));
        assert_eq!(alt.raw_tool_name, "mcp__linear__list_issues");
        assert_eq!(alt.mcp_server.as_deref(), Some("linear"));
        assert_eq!(alt.mcp_tool.as_deref(), Some("list_issues"));
        assert_eq!(alt.title, "MCP 工具 linear/list_issues");
    }

    #[test]
    fn test_codex_subagent_helpers_snake_case_and_edge_cases() {
        assert_eq!(normalize_codex_subagent_name(""), None);
        assert_eq!(normalize_codex_subagent_name("/"), None);
        assert_eq!(
            normalize_codex_subagent_name("/custom_worker").as_deref(),
            Some("custom_worker")
        );

        let mut names = HashMap::new();
        record_codex_subagent_names_from_item(
            "sub_agent_activity",
            &json!({ "agent_thread_id": "thr_s1", "agent_path": "/root/sec_scan" }),
            &mut names,
        );
        record_codex_subagent_names_from_item(
            "collab_agent_tool_call",
            &json!({
                "receiver_thread_ids": ["thr_s2"],
                "nickname": "qa_runner"
            }),
            &mut names,
        );
        assert_eq!(names.get("thr_s1").map(String::as_str), Some("sec_scan"));
        assert_eq!(names.get("thr_s2").map(String::as_str), Some("qa_runner"));

        assert_eq!(resolve_codex_subagent_name(&json!({}), &names), "subagent");
        assert_eq!(
            resolve_codex_subagent_name(&json!({ "threadId": "abc" }), &names),
            "subagent-abc"
        );
    }

    #[tokio::test]
    async fn test_codex_worker_spawn_failure_emits_error() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-codex-spawn".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-codex-spawn".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "codex".into(),
            binary_path: "/nonexistent/path/to/codex-missing-bin".into(),
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            prompt: "hi".into(),
            mode: PermissionMode::Auto,
            model: String::new(),
            session_id: None,
            attachment_paths: vec![],
            extra_dirs: vec![],
            mcp_url: None,
            native_team: false,
            write_policy: crate::worker::permission::WorkspaceWritePolicy::scoped_to_workdir(
                std::env::temp_dir(),
                vec![],
            ),
            extra_env: std::collections::BTreeMap::new(),
        };

        run_codex_app_server_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut error_msg = None;
        while let Ok(ev) = event_rx.try_recv() {
            if let WorkerEvent::Error { message, .. } = ev {
                error_msg = Some(message);
            }
        }
        assert!(
            error_msg
                .as_deref()
                .map(|m| m.contains("无法启动 codex app-server"))
                .unwrap_or(false),
            "expected spawn error, got: {:?}",
            error_msg
        );
    }
}

#[cfg(all(test, unix))]
mod protocol_runner_tests {
    use super::*;
    use crate::worker::permission::PermissionMode;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("{}-{}", prefix, uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write_executable(&self, name: &str, body: &str) -> PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let p = self.0.join(name);
            std::fs::write(&p, body).unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn make_req(
        task_id: &str,
        run_id: u64,
        binary: &Path,
        workdir: &Path,
        mode: PermissionMode,
    ) -> InteractiveWorkerRequest {
        InteractiveWorkerRequest {
            task_id: task_id.into(),
            run_id,
            project_name: "demo".into(),
            task_title: "Codex Protocol Test".into(),
            provider_id: "codex".into(),
            binary_path: binary.to_string_lossy().to_string(),
            workdir: workdir.to_string_lossy().to_string(),
            prompt: "Audit protocol".into(),
            mode,
            model: "gpt-5.4@medium".into(),
            session_id: None,
            attachment_paths: vec![],
            extra_dirs: vec![],
            mcp_url: None,
            native_team: false,
            write_policy: crate::worker::permission::WorkspaceWritePolicy::scoped_to_workdir(
                workdir,
                vec![],
            ),
            extra_env: std::collections::BTreeMap::new(),
        }
    }

    #[tokio::test]
    async fn test_codex_streaming_multi_agent_isolation_tools_and_done() {
        let dir = TempDirGuard::new("codex-stream");
        let args_log = dir.path().join("args.txt");
        let rpc_log = dir.path().join("rpc.jsonl");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args_log}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{rpc_log}"
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"serverInfo":{{"name":"codex"}}}}}}\n' "$id"
      ;;
    *'"method":"thread/resume"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"error":{{"code":-32000,"message":"thread not found"}}}}\n' "$id"
      ;;
    *'"method":"thread/start"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"thread":{{"id":"thr-root-1"}}}}}}\n' "$id"
      ;;
    *'"method":"turn/start"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"turn":{{"id":"turn-1"}}}}}}\n' "$id"
      # Root text deltas across two itemIds (should insert paragraph break)
      printf '{{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{{"threadId":"thr-root-1","itemId":"msg-1","delta":"Paragraph one."}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{{"threadId":"thr-root-1","itemId":"msg-2","delta":"Paragraph two."}}}}\n'
      # Root commandExecution started + completed (flushes prose, tracks active tool)
      printf '{{"jsonrpc":"2.0","method":"item/started","params":{{"threadId":"thr-root-1","item":{{"type":"commandExecution","id":"cmd-1","command":"cargo test","status":"running"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-root-1","item":{{"type":"commandExecution","id":"cmd-1","command":"cargo test","status":"completed"}}}}}}\n'
      # Root fileChange and failed mcpToolCall
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-root-1","item":{{"type":"fileChange","status":"completed"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/started","params":{{"threadId":"thr-root-1","item":{{"type":"mcpToolCall","id":"mcp-1","server":"github","tool":"list_prs","status":"inProgress"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-root-1","item":{{"type":"mcpToolCall","id":"mcp-1","server":"github","tool":"list_prs","status":"failed","error":{{"message":"403 forbidden"}}}}}}}}\n'
      # Multi-agent v2 child activity, child delta (must NOT leak), child tool, child turn/completed (must NOT end root!)
      printf '{{"jsonrpc":"2.0","method":"item/started","params":{{"threadId":"thr-root-1","item":{{"type":"subAgentActivity","agentThreadId":"thr-child-1","agentPath":"/root/db_audit","kind":"started"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-root-1","item":{{"type":"subAgentActivity","agentThreadId":"thr-child-1","agentPath":"/root/db_audit","kind":"completed"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-root-1","item":{{"type":"collabAgentToolCall","tool":"spawn","status":"completed","prompt":"check schema"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{{"threadId":"thr-child-1","itemId":"cmsg-1","delta":"CHILD_DELTA_MUST_NOT_LEAK"}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-child-1","item":{{"type":"commandExecution","id":"ccmd-1","command":"sqlite3 --version","status":"completed"}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-child-1","item":{{"type":"agentMessage","text":"DB schema audit OK."}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"turn/completed","params":{{"threadId":"thr-child-1","turn":{{"status":"completed"}}}}}}\n'
      # Token usage + final answer + root turn/completed
      printf '{{"jsonrpc":"2.0","method":"thread/tokenUsage/updated","params":{{"threadId":"thr-root-1","tokenUsage":{{"total":{{"totalTokens":987}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"item/completed","params":{{"threadId":"thr-root-1","item":{{"type":"agentMessage","phase":"final_answer","text":"Final root summary."}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"turn/completed","params":{{"threadId":"thr-root-1","turn":{{"status":"completed"}}}}}}\n'
      exit 0
      ;;
  esac
done
"#,
            args_log = args_log.display(),
            rpc_log = rpc_log.display(),
        );
        let stub = dir.write_executable("codex-stream.sh", &script);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-codex-stream".into(), oneshot::channel().0);

        let mut req = make_req(
            "t-codex-stream",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Turbo,
        );
        // Set stale session_id to also exercise thread/resume -> fallback to thread/start
        req.session_id = Some("stale-thr-0".into());
        req.native_team = true;

        run_codex_app_server_worker(req, event_tx, Arc::clone(&workers), approvals, cancel_rx)
            .await;

        // Verify multi_agent_v2 CLI flag & turn/start effort
        let args_txt = std::fs::read_to_string(&args_log).unwrap();
        assert!(args_txt.contains("features.multi_agent_v2=true"));
        let rpc_lines: Vec<Value> = std::fs::read_to_string(&rpc_log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let turn_start = rpc_lines
            .iter()
            .find(|v| v["method"] == "turn/start")
            .expect("expected turn/start RPC");
        assert_eq!(turn_start["params"]["effort"], "medium");
        assert!(turn_start["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("multi_agent_v2"));

        let mut init_evt = None;
        let mut steps: Vec<(String, String, String)> = Vec::new();
        let mut stream_texts = Vec::new();
        let mut done_evt = None;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::Init {
                    conversation_id,
                    model,
                    ..
                } => init_evt = Some((conversation_id, model)),
                WorkerEvent::Stream { active, text, .. } => stream_texts.push((active, text)),
                WorkerEvent::Step {
                    step_type,
                    summary_text,
                    raw_content,
                    ..
                } => steps.push((step_type, summary_text, raw_content)),
                WorkerEvent::Done {
                    response,
                    total_tokens,
                    ..
                } => done_evt = Some((response, total_tokens)),
                other => panic!("unexpected event: {:?}", other),
            }
        }

        assert_eq!(
            init_evt,
            Some(("thr-root-1".to_string(), Some("gpt-5.4".to_string())))
        );
        assert!(stream_texts
            .iter()
            .all(|(_, t)| !t.contains("CHILD_DELTA_MUST_NOT_LEAK")));
        assert!(matches!(stream_texts.last(), Some((false, t)) if t.is_empty()));

        // Flushed intermediate root prose has paragraph break between msg-1 and msg-2
        assert!(steps.iter().any(|(ty, _, raw)| {
            ty == "agent_response" && raw == "Paragraph one.\n\nParagraph two."
        }));
        // Failed MCP tool step includes error message
        assert!(steps.iter().any(|(ty, summary, raw)| {
            ty == "tool" && summary.contains("403 forbidden") && raw.contains("github/list_prs")
        }));
        // subAgentActivity emitted only once (on item/completed, not item/started)
        let sub_activity_count = steps
            .iter()
            .filter(|(_, _, raw)| raw.starts_with("[subagent:/root/db_audit"))
            .count();
        assert_eq!(sub_activity_count, 1);
        // Child tool call attributed to @db_audit
        assert!(steps.iter().any(|(ty, summary, raw)| {
            ty == "tool"
                && summary.starts_with("@db_audit · ")
                && raw.starts_with("[@db_audit] ")
        }));
        // Child turn/completed emitted subagent_report without terminating root
        assert!(steps.iter().any(|(ty, _, raw)| {
            ty == "subagent_report" && raw == "[subagent_report:db_audit] DB schema audit OK."
        }));

        assert_eq!(done_evt, Some(("Final root summary.".to_string(), Some(987))));
        assert!(workers
            .runtime_activity("t-codex-stream")
            .unwrap()
            .active_tools
            .is_empty());
    }

    #[tokio::test]
    async fn test_codex_approvals_mcp_elicitation_question_and_unsupported_rpc() {
        let dir = TempDirGuard::new("codex-callbacks");
        let resp_log = dir.path().join("server_resp.jsonl");
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
    *'"method":"thread/start"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"thread":{{"id":"thr-cb-1"}}}}}}\n' "$id"
      ;;
    *'"method":"turn/start"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      # 1. Built-in team board MCP elicitation -> auto-accepted (InternalSafe)
      printf '{{"jsonrpc":"2.0","id":101,"method":"mcpServer/elicitation/request","params":{{"serverName":"agent_teams_board","message":"Post to board","_meta":{{"tool_name":"team_post"}}}}}}\n'
      IFS= read -r r1
      printf '%s\n' "$r1" >> "{resp_log}"
      # 2. External MCP elicitation -> prompts user in Auto mode (Deny)
      printf '{{"jsonrpc":"2.0","id":102,"method":"mcpServer/elicitation/request","params":{{"serverName":"github","message":"Create PR","_meta":{{"tool_name":"create_pr"}}}}}}\n'
      IFS= read -r r2
      printf '%s\n' "$r2" >> "{resp_log}"
      # 3. Dangerous shell approval -> guardrail blocks immediately (decline)
      printf '{{"jsonrpc":"2.0","id":103,"method":"item/commandExecution/requestApproval","params":{{"command":"rm -rf /","cwd":"/tmp"}}}}\n'
      IFS= read -r r3
      printf '%s\n' "$r3" >> "{resp_log}"
      # 4. Safe shell approval -> prompts user (AllowOnce -> accept)
      printf '{{"jsonrpc":"2.0","id":104,"method":"item/commandExecution/requestApproval","params":{{"command":"cargo check","cwd":"/tmp"}}}}\n'
      IFS= read -r r4
      printf '%s\n' "$r4" >> "{resp_log}"
      # 5. Permissions approval -> prompts user (AllowTask -> scope: session)
      printf '{{"jsonrpc":"2.0","id":105,"method":"item/permissions/requestApproval","params":{{"reason":"Write cache","permissions":{{"fileSystem":{{"write":["/tmp/cache"]}}}}}}}}\n'
      IFS= read -r r5
      printf '%s\n' "$r5" >> "{resp_log}"
      # 6. Structured user question -> MUST still prompt even after AllowTask!
      printf '{{"jsonrpc":"2.0","id":106,"method":"item/tool/requestUserInput","params":{{"questions":[{{"id":"mode","header":"Deploy","question":"Target env?","isOther":false,"options":[{{"label":"prod","description":"Production"}}]}}]}}}}\n'
      IFS= read -r r6
      printf '%s\n' "$r6" >> "{resp_log}"
      # 7. Unsupported server request -> JSON-RPC -32601 error
      printf '{{"jsonrpc":"2.0","id":107,"method":"unknown/serverCall","params":{{}}}}\n'
      IFS= read -r r7
      printf '%s\n' "$r7" >> "{resp_log}"
      printf '{{"jsonrpc":"2.0","method":"turn/completed","params":{{"threadId":"thr-cb-1","turn":{{"status":"completed","items":[{{"type":"agentMessage","text":"Callbacks verified."}}]}}}}}}\n'
      exit 0
      ;;
  esac
done
"#,
            resp_log = resp_log.display(),
        );
        let stub = dir.write_executable("codex-cb.sh", &script);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-codex-cb".into(), oneshot::channel().0);

        let req = make_req(
            "t-codex-cb",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Auto,
        );

        let approvals_bg = Arc::clone(&approvals);
        let resolver = tokio::spawn(async move {
            let mut seen_kinds = Vec::new();
            for _ in 0..300 {
                let pending = approvals_bg.list_pending();
                if let Some(item) = pending.first() {
                    seen_kinds.push((item.tool_name.clone(), item.kind.clone()));
                    let decision = if item.tool_name == "requestUserInput" {
                        let mut answers = HashMap::new();
                        answers.insert("mode".to_string(), vec!["prod".to_string()]);
                        ApprovalDecision::Answer { answers }
                    } else if item.kind == "tool" {
                        ApprovalDecision::Deny {
                            reason: Some("拒绝外部 MCP".into()),
                        }
                    } else if item.kind == "command" {
                        ApprovalDecision::AllowOnce
                    } else {
                        ApprovalDecision::AllowTask
                    };
                    let _ = approvals_bg.resolve(&item.approval_id, decision);
                    if seen_kinds.len() == 4 {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            seen_kinds
        });

        tokio::time::timeout(
            Duration::from_secs(5),
            run_codex_app_server_worker(req, event_tx, workers, approvals, cancel_rx),
        )
        .await
        .expect("codex callback test timed out");

        let seen = resolver.await.unwrap();
        assert_eq!(seen.len(), 4, "expected 4 interactive prompts, got: {:?}", seen);
        assert_eq!(seen[0].1, "tool");
        assert_eq!(seen[1].1, "command");
        assert_eq!(seen[2].1, "permissions");
        assert_eq!(seen[3].0, "requestUserInput");

        let responses: Vec<Value> = std::fs::read_to_string(&resp_log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(responses.len(), 7);

        // 1. InternalSafe MCP auto-accepted
        assert_eq!(responses[0]["id"], 101);
        assert_eq!(responses[0]["result"]["action"], "accept");
        // 2. External MCP declined
        assert_eq!(responses[1]["id"], 102);
        assert_eq!(responses[1]["result"]["action"], "decline");
        // 3. Guardrail blocked shell command declined
        assert_eq!(responses[2]["id"], 103);
        assert_eq!(responses[2]["result"]["decision"], "decline");
        // 4. Safe shell accepted once
        assert_eq!(responses[3]["id"], 104);
        assert_eq!(responses[3]["result"]["decision"], "accept");
        // 5. Permissions accepted for session
        assert_eq!(responses[4]["id"], 105);
        assert_eq!(responses[4]["result"]["scope"], "session");
        assert_eq!(
            responses[4]["result"]["permissions"]["fileSystem"]["write"],
            json!(["/tmp/cache"])
        );
        // 6. Question answered
        assert_eq!(responses[5]["id"], 106);
        assert_eq!(
            responses[5]["result"]["answers"]["mode"]["answers"],
            json!(["prod"])
        );
        // 7. Unsupported server request rejected with -32601
        assert_eq!(responses[6]["id"], 107);
        assert_eq!(responses[6]["error"]["code"], -32601);

        let mut saw_done_fallback = false;
        let mut saw_guardrail = false;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::Step { step_type, .. } if step_type == "guardrail" => {
                    saw_guardrail = true;
                }
                WorkerEvent::Done { response, .. } if response == "Callbacks verified." => {
                    saw_done_fallback = true;
                }
                _ => {}
            }
        }
        assert!(saw_guardrail);
        assert!(saw_done_fallback);
    }

    #[tokio::test]
    async fn test_codex_abnormal_exits_and_protocol_errors() {
        let dir = TempDirGuard::new("codex-errors");
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());

        // Case 1: initialize returns JSON-RPC error
        let init_err = dir.write_executable(
            "codex-init-err.sh",
            r#"#!/bin/sh
IFS= read -r _
printf '{"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"bad protocol"}}\n'
exit 0
"#,
        );
        let (tx1, mut rx1) = mpsc::unbounded_channel();
        let (_c1, crx1) = oneshot::channel();
        let r1 = workers.start_new_run("t-cx-err1".into(), oneshot::channel().0);
        run_codex_app_server_worker(
            make_req("t-cx-err1", r1, &init_err, dir.path(), PermissionMode::Turbo),
            tx1,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx1,
        )
        .await;
        let err1 = std::iter::from_fn(|| rx1.try_recv().ok()).find_map(|e| match e {
            WorkerEvent::Error { message, .. } => Some(message),
            _ => None,
        });
        assert!(
            err1.as_deref()
                .map(|m| m.contains("initialize") && m.contains("bad protocol"))
                .unwrap_or(false),
            "expected initialize RPC error, got: {:?}",
            err1
        );

        // Case 2: thread/start returns result without threadId
        let no_tid = dir.write_executable(
            "codex-no-tid.sh",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"thread/start"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"; exit 0 ;;
  esac
done
"#,
        );
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let (_c2, crx2) = oneshot::channel();
        let r2 = workers.start_new_run("t-cx-err2".into(), oneshot::channel().0);
        run_codex_app_server_worker(
            make_req("t-cx-err2", r2, &no_tid, dir.path(), PermissionMode::Turbo),
            tx2,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx2,
        )
        .await;
        let err2 = std::iter::from_fn(|| rx2.try_recv().ok()).find_map(|e| match e {
            WorkerEvent::Error { message, .. } => Some(message),
            _ => None,
        });
        assert!(
            err2.as_deref()
                .map(|m| m.contains("未返回 threadId"))
                .unwrap_or(false),
            "expected missing threadId error, got: {:?}",
            err2
        );

        // Case 3: turn/completed with status == "failed"
        let turn_fail = dir.write_executable(
            "codex-turn-fail.sh",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"thread/start"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"thr-f1"}}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"thr-f1","turn":{"status":"failed","error":{"message":"context window exceeded"}}}}\n'
      exit 0
      ;;
  esac
done
"#,
        );
        let (tx3, mut rx3) = mpsc::unbounded_channel();
        let (_c3, crx3) = oneshot::channel();
        let r3 = workers.start_new_run("t-cx-err3".into(), oneshot::channel().0);
        run_codex_app_server_worker(
            make_req("t-cx-err3", r3, &turn_fail, dir.path(), PermissionMode::Turbo),
            tx3,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx3,
        )
        .await;
        let err3 = std::iter::from_fn(|| rx3.try_recv().ok()).find_map(|e| match e {
            WorkerEvent::Error { message, .. } => Some(message),
            _ => None,
        });
        assert_eq!(err3.as_deref(), Some("context window exceeded"));

        // Case 4: crash mid-turn (EOF before turn/completed) with stderr
        let crash_mid = dir.write_executable(
            "codex-crash.sh",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"thread/start"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"thr-c1"}}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      echo "panic: broken pipe in app-server" >&2
      exit 1
      ;;
  esac
done
"#,
        );
        let (tx4, mut rx4) = mpsc::unbounded_channel();
        let (_c4, crx4) = oneshot::channel();
        let r4 = workers.start_new_run("t-cx-err4".into(), oneshot::channel().0);
        run_codex_app_server_worker(
            make_req("t-cx-err4", r4, &crash_mid, dir.path(), PermissionMode::Turbo),
            tx4,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx4,
        )
        .await;
        let err4 = std::iter::from_fn(|| rx4.try_recv().ok()).find_map(|e| match e {
            WorkerEvent::Error { message, .. } => Some(message),
            _ => None,
        });
        assert!(
            err4.as_deref()
                .map(|m| m.contains("broken pipe in app-server"))
                .unwrap_or(false),
            "expected stderr crash message, got: {:?}",
            err4
        );
    }

    #[tokio::test]
    async fn test_codex_cancel_while_waiting_on_user_input_emits_stopped() {
        let dir = TempDirGuard::new("codex-cancel-q");
        let stub = dir.write_executable(
            "codex-wait-q.sh",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"thread/start"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"thr-q1"}}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      printf '{"jsonrpc":"2.0","id":55,"method":"item/tool/requestUserInput","params":{"questions":[{"id":"confirm","question":"Continue deployment?"}]}}\n'
      sleep 30
      ;;
  esac
done
"#,
        );

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-codex-cancel-q".into(), oneshot::channel().0);

        let req = make_req(
            "t-codex-cancel-q",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Auto,
        );

        let approvals_wait = Arc::clone(&approvals);
        let handle = tokio::spawn(async move {
            run_codex_app_server_worker(req, event_tx, workers, approvals, cancel_rx).await;
        });

        let mut saw_pending = false;
        for _ in 0..200 {
            if !approvals_wait.list_pending().is_empty() {
                saw_pending = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(saw_pending, "expected pending question before cancelling");
        let _ = cancel_tx.send(());

        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("codex worker should cancel promptly")
            .unwrap();

        let mut saw_resolved_denied = false;
        let mut saw_stopped = false;
        let mut saw_error = false;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::ApprovalResolved { allowed: false, .. } => saw_resolved_denied = true,
                WorkerEvent::Stopped { task_id, .. } if task_id == "t-codex-cancel-q" => {
                    saw_stopped = true;
                }
                WorkerEvent::Error { .. } => saw_error = true,
                _ => {}
            }
        }
        assert!(saw_resolved_denied);
        assert!(saw_stopped);
        assert!(!saw_error);
        assert!(approvals_wait.list_pending().is_empty());
    }

    #[test]
    fn test_codex_extra_dirs_forwarded_via_add_dir_and_developer_instructions_not_writable_roots() {
        let dir = TempDirGuard::new("codex-extra-dirs");
        let stub = dir.path().join("codex");
        let mut req = make_req("t-codex-extra", 1, &stub, dir.path(), PermissionMode::Turbo);
        req.extra_dirs = vec![
            "/tmp/repo-fe-wt".to_string(),
            "/tmp/repo-be-wt".to_string(),
            " /tmp/repo-fe-wt ".to_string(), // duplicate must be deduplicated
            "   ".to_string(),
        ];
        req.write_policy = crate::worker::permission::WorkspaceWritePolicy::read_only_locked(
            dir.path(),
            vec![],
            "read-only reviewer",
        );

        let (args, _env) = build_codex_app_server_launch_args(&req);
        // Must contain `--add-dir` for both distinct extra_dirs before `app-server --stdio`
        let add_dir_vals: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "--add-dir")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(add_dir_vals, vec!["/tmp/repo-fe-wt", "/tmp/repo-be-wt"]);
        assert_eq!(&args[args.len() - 2..], &["app-server", "--stdio"]);

        // Peer extra_dirs must NEVER be placed into `sandbox_workspace_write.writable_roots`
        assert!(
            !args.iter().any(|a| a.contains("writable_roots")),
            "read-only reviewer with extra_dirs must not populate writable_roots: {:?}",
            args
        );

        let dev_instr = build_codex_extra_dirs_developer_instructions(&req)
            .expect("expected developerInstructions listing mounted read-only dirs");
        assert!(dev_instr.contains("/tmp/repo-fe-wt"));
        assert!(dev_instr.contains("/tmp/repo-be-wt"));
        assert!(dev_instr.contains("read-only"));
    }
}

