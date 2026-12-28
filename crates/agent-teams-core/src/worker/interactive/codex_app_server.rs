//! OpenAI Codex (`codex app-server --stdio`) JSON-RPC 2.0 interactive bidirectional worker runner.

use super::{
    await_live_question, decide_tool_permission, flush_intermediate_agent_response,
    write_json_line, InteractiveWorkerRequest, StreamThrottle, RPC_HANDSHAKE_TIMEOUT,
    STREAM_THROTTLE,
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

/// Extracts `(tool_name, kind, title, detail)` from Claude Code `control_request` (`can_use_tool`).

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
            ApprovalDecision::AllowOnce
            | ApprovalDecision::UpgradeInPlace
            | ApprovalDecision::UpgradeWorktree
            | ApprovalDecision::Answer { .. } => json!({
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
        ApprovalDecision::AllowOnce
        | ApprovalDecision::UpgradeInPlace
        | ApprovalDecision::UpgradeWorktree
        | ApprovalDecision::Answer { .. } => "accept",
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
        | ApprovalDecision::UpgradeInPlace
        | ApprovalDecision::UpgradeWorktree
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

pub(super) async fn run_codex_app_server_worker(
    req: InteractiveWorkerRequest,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let mut cmd = Command::new(&req.binary_path);
    cmd.current_dir(&req.workdir);
    if req.native_team {
        cmd.args(["-c", "features.multi_agent_v2=true"]);
    }
    let mut extra_env = default_provider_env();
    if let Some(url) = req
        .mcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((clean_url, token)) = crate::mcp::split_mcp_url_and_token(url) {
            if let Ok(toml_str) = serde_json::to_string(&clean_url) {
                cmd.arg("-c")
                    .arg(format!("mcp_servers.agent_teams_board.url={}", toml_str))
                    .arg("-c")
                    .arg(format!(
                        "mcp_servers.agent_teams_board.bearer_token_env_var=\"{}\"",
                        crate::mcp::CODEX_MCP_TOKEN_ENV_VAR
                    ));
                extra_env.insert(crate::mcp::CODEX_MCP_TOKEN_ENV_VAR.to_string(), token);
            }
        } else if let Ok(toml_str) = serde_json::to_string(url) {
            cmd.arg("-c")
                .arg(format!("mcp_servers.agent_teams_board.url={}", toml_str));
        }
    }
    cmd.args(["app-server", "--stdio"])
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

    let (approval_policy, sandbox_mode, reviewer) = PermissionPolicy::codex_app_server_policy(req.mode);
    let (base_model, reasoning_effort) = split_model_and_effort(&req.model);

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
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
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
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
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
                match method {
                    "item/agentMessage/delta" => {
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
                                    || matches!(
                                        status,
                                        "completed" | "failed" | "declined" | "cancelled" | "canceled"
                                    )
                                {
                                    workers.record_tool_finished(
                                        &req.task_id,
                                        req.run_id,
                                        &item_call_id,
                                    );
                                } else {
                                    workers.record_tool_started(
                                        &req.task_id,
                                        req.run_id,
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
                                    || matches!(
                                        status,
                                        "completed" | "failed" | "declined" | "cancelled" | "canceled"
                                    )
                                {
                                    workers.record_tool_finished(
                                        &req.task_id,
                                        req.run_id,
                                        &item_call_id,
                                    );
                                } else {
                                    workers.record_tool_started(
                                        &req.task_id,
                                        req.run_id,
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
                            // Child subagent turn finished: emit its final report if captured,
                            // and keep listening until the root thread finishes!
                            let child_tid = params
                                .get("threadId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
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

