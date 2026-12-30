//! Antigravity (`agy acp`) JSON-RPC 2.0 interactive bidirectional worker runner.

use super::{
    await_live_question, decide_tool_permission, flush_intermediate_agent_response,
    prepare_agy_acp_prompt, worktree_writable_cargo_target_dir, write_json_line,
    InteractiveWorkerRequest, StreamThrottle, PROSE_IDLE_FLUSH_DELAY, RPC_HANDSHAKE_TIMEOUT,
    STREAM_THROTTLE,
};
use crate::attachments;
use crate::logging;
use crate::worker::approval::{
    ApprovalBroker, ApprovalDecision, InteractionQuestion, QuestionOption,
};
use crate::worker::permission::{PermissionPolicy, ToolDescriptor};
use crate::worker::provider::{
    append_image_attachment_instructions, default_provider_env, localize_tool_label,
    split_model_and_effort, truncate_hint,
};
use crate::worker::{kill_process_group_async, WorkerEvent, WorkerPool};
use anyhow::anyhow;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

const THOUGHT_PREVIEW_THROTTLE: Duration = Duration::from_millis(500);
const THOUGHT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const THOUGHT_HINT_MAX_CHARS: usize = 48;
const DEFAULT_THOUGHT_HINT: &str = "正在分析与规划...";

fn clean_thought_fragment(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches(['#', '>', '-', '*', '•', '·'])
        .trim_end_matches(['*', ':', '：'])
        .trim();
    let collapsed = trimmed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('`', "");
    collapsed
        .trim_matches(|c: char| matches!(c, '*' | '_' | '#' | ':' | '：'))
        .trim()
        .to_string()
}

fn truncate_thought_hint(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    if max_chars <= 1 {
        return trimmed.chars().take(max_chars).collect();
    }
    let short: String = trimmed.chars().take(max_chars - 1).collect();
    format!("{}…", short.trim_end())
}

/// Extracts a concise single-line thinking hint (<= 48 chars) from accumulated
/// `agent_thought_chunk` text: prefers the latest complete bold markdown title
/// (`**...**`), otherwise falls back to the latest clean non-empty line, or
/// `"正在分析与规划..."`.
pub(crate) fn extract_thought_hint(thought_text: &str) -> String {
    let mut latest_bold: Option<String> = None;
    let mut rest = thought_text;
    while let Some(start) = rest.find("**") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("**") else {
            break;
        };
        let candidate = &after_open[..end];
        if !candidate.contains('\n') {
            let cleaned = clean_thought_fragment(candidate);
            if !cleaned.is_empty() && cleaned.chars().any(|c| c.is_alphanumeric() || !c.is_ascii())
            {
                latest_bold = Some(cleaned);
            }
        }
        rest = &after_open[end + 2..];
    }

    if let Some(title) = latest_bold {
        return truncate_thought_hint(&title, THOUGHT_HINT_MAX_CHARS);
    }

    for line in thought_text.lines().rev() {
        let cleaned = clean_thought_fragment(line);
        if !cleaned.is_empty() && cleaned.chars().any(|c| c.is_alphanumeric() || !c.is_ascii()) {
            return truncate_thought_hint(&cleaned, THOUGHT_HINT_MAX_CHARS);
        }
    }

    DEFAULT_THOUGHT_HINT.to_string()
}

pub(crate) struct AcpPermissionRequest {
    pub tool_name: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub mcp_server: Option<String>,
    pub mcp_tool: Option<String>,
    pub shell_command: Option<String>,
    pub raw_input: Option<Value>,
}

pub(crate) fn parse_acp_permission_request(params: &Value) -> AcpPermissionRequest {
    let tc = params.get("toolCall").unwrap_or(params);
    let tool_name = tc
        .get("name")
        .or_else(|| tc.get("toolName"))
        .and_then(|v| v.as_str())
        .unwrap_or("tool")
        .to_string();
    let raw_kind = tc.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let kind = match raw_kind {
        "execute" | "command" => "command",
        "edit" | "write" => "file_edit",
        _ => match tool_name.as_str() {
            "run_command" | "Bash" | "command_execution" => "command",
            "edit_file" | "write_file" | "write_to_file" | "replace_file_content" => "file_edit",
            _ => "tool",
        },
    }
    .to_string();

    let input = tc.get("rawInput").or_else(|| tc.get("args"));
    let mcp_server = input
        .and_then(|i| {
            i.get("ServerName")
                .or_else(|| i.get("serverName"))
                .or_else(|| i.get("server_name"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mcp_tool = input
        .and_then(|i| {
            i.get("ToolName")
                .or_else(|| i.get("toolName"))
                .or_else(|| i.get("tool_name"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cmd_str = input
        .and_then(|i| {
            i.get("CommandLine")
                .or_else(|| i.get("command"))
                .or_else(|| i.get("commandLine"))
                .or_else(|| i.get("cmd"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");
    let path_str = input
        .and_then(|i| {
            i.get("Path")
                .or_else(|| i.get("AbsolutePath"))
                .or_else(|| i.get("TargetFile"))
                .or_else(|| i.get("file_path"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");

    let explicit_title = tc.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
    let title = if !explicit_title.is_empty() {
        truncate_hint(explicit_title, 96)
    } else if let Some(srv) = mcp_server {
        match mcp_tool {
            Some(t) => truncate_hint(&format!("{}/{}", srv, t), 96),
            None => truncate_hint(srv, 96),
        }
    } else if !cmd_str.is_empty() {
        truncate_hint(cmd_str, 96)
    } else if !path_str.is_empty() {
        truncate_hint(path_str, 96)
    } else {
        localize_tool_label(&tool_name).to_string()
    };

    let detail = if tool_name.eq_ignore_ascii_case("call_mcp_tool") || mcp_server.is_some() {
        // Always put ServerName/ToolName at the front of `detail` so long `Arguments` JSON
        // (sorted alphabetically before `ServerName` in serde_json) can never truncate it away.
        let header = match (mcp_server, mcp_tool) {
            (Some(srv), Some(t)) => format!("[mcp:{}/{}]", srv, t),
            (Some(srv), None) => format!("[mcp:{}]", srv),
            (None, Some(t)) => format!("[mcp_tool:{}]", t),
            (None, None) => String::new(),
        };
        let body: String = input
            .map(|inp| {
                serde_json::to_string_pretty(inp)
                    .unwrap_or_default()
                    .chars()
                    .take(600)
                    .collect()
            })
            .unwrap_or_else(|| title.clone());
        if header.is_empty() {
            body
        } else if body.is_empty() {
            header
        } else {
            format!("{}\n{}", header, body)
        }
    } else if !cmd_str.is_empty() {
        cmd_str.to_string()
    } else if !path_str.is_empty() {
        path_str.to_string()
    } else if let Some(inp) = input {
        serde_json::to_string_pretty(inp)
            .unwrap_or_default()
            .chars()
            .take(600)
            .collect()
    } else {
        title.clone()
    };

    AcpPermissionRequest {
        tool_name,
        kind,
        title,
        detail,
        mcp_server: mcp_server.map(|s| s.to_string()),
        mcp_tool: mcp_tool.map(|s| s.to_string()),
        shell_command: if cmd_str.trim().is_empty() {
            None
        } else {
            Some(cmd_str.to_string())
        },
        raw_input: input.cloned(),
    }
}

/// Parses native `agy acp` `ask_question` tool updates (`sessionUpdate == "tool_call_update"`,
/// `name == "ask_question"`, `status == "pending"`).
pub(crate) fn parse_acp_ask_question_tool_update(
    update: &Value,
) -> Option<(String, String, Vec<InteractionQuestion>)> {
    let name = update.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let status = update.get("status").and_then(|v| v.as_str()).unwrap_or("");
    if name != "ask_question" || status != "pending" {
        return None;
    }

    let raw_questions = update
        .get("args")
        .or_else(|| update.get("rawInput"))
        .and_then(|a| a.get("questions"))
        .and_then(|q| q.as_array())?;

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
        let header = item
            .get("header")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let multi_select = item
            .get("is_multi_select")
            .or_else(|| item.get("multiSelect"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let options: Vec<QuestionOption> = item
            .get("options")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|opt| {
                        if let Some(s) = opt.as_str() {
                            let trimmed = s.trim();
                            if trimmed.is_empty() {
                                return None;
                            }
                            return Some(QuestionOption {
                                id: trimmed.to_string(),
                                label: trimmed.to_string(),
                                description: String::new(),
                            });
                        }
                        let label = opt
                            .get("label")
                            .or_else(|| opt.get("name"))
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
            id: format!("q{}", idx),
            header,
            question: q_text,
            options,
            multi_select,
            allow_other: true,
            is_secret: false,
        });
    }

    if questions.is_empty() {
        return None;
    }

    let title = truncate_hint(&questions[0].question, 96);
    let detail = questions
        .iter()
        .map(|q| q.question.clone())
        .collect::<Vec<_>>()
        .join("\n");
    Some((title, detail, questions))
}

/// Formats the user's answer for a follow-up `agy acp` `session/prompt` reply to `ask_question`.
pub(crate) fn format_acp_question_reply(
    questions: &[InteractionQuestion],
    decision: &ApprovalDecision,
) -> String {
    match decision {
        ApprovalDecision::Answer { answers } => {
            if questions.len() == 1 {
                let joined = answers
                    .get(&questions[0].id)
                    .map(|list| {
                        list.iter()
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                if !joined.is_empty() {
                    return joined;
                }
            }
            let lines: Vec<String> = questions
                .iter()
                .enumerate()
                .filter_map(|(idx, q)| {
                    let vals = answers.get(&q.id)?;
                    let joined = vals
                        .iter()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if joined.is_empty() {
                        None
                    } else {
                        Some(format!("{}. {}: {}", idx + 1, q.question, joined))
                    }
                })
                .collect();
            if lines.is_empty() {
                "请按推荐选项继续。".to_string()
            } else {
                lines.join("\n")
            }
        }
        ApprovalDecision::Deny { reason } => reason
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("我取消了本次选择，请停止修改或直接给出简要建议。")
            .to_string(),
        ApprovalDecision::AllowOnce | ApprovalDecision::AllowTask => "继续。".to_string(),
    }
}

/// Detects whether an ACP `session/request_permission` payload actually presents
/// custom selectable user options (non-standard option kinds) rather than standard allow/deny.
pub(crate) fn parse_acp_custom_question(
    params: &Value,
) -> Option<(String, String, Vec<InteractionQuestion>)> {
    let options = params.get("options").and_then(|v| v.as_array())?;
    let is_standard_kind = |k: &str| {
        matches!(
            k,
            "allow_once" | "allow_always" | "reject_once" | "reject_always"
        )
    };
    let has_custom = options.iter().any(|opt| {
        let k = opt.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        !is_standard_kind(k)
    });
    if !has_custom || options.is_empty() {
        return None;
    }

    let parsed = parse_acp_permission_request(params);
    let (title, detail) = (parsed.title, parsed.detail);
    let parsed_opts: Vec<QuestionOption> = options
        .iter()
        .filter_map(|opt| {
            let id = opt.get("optionId").and_then(|v| v.as_str())?.trim();
            if id.is_empty() {
                return None;
            }
            let label = opt
                .get("name")
                .or_else(|| opt.get("label"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            let description = opt
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(QuestionOption {
                id: id.to_string(),
                label,
                description,
            })
        })
        .collect();
    if parsed_opts.is_empty() {
        return None;
    }

    let q = InteractionQuestion {
        id: "acp_option".to_string(),
        header: "选项确认".to_string(),
        question: if title.is_empty() {
            "请选择一个选项".to_string()
        } else {
            title.clone()
        },
        options: parsed_opts,
        multi_select: false,
        allow_other: false,
        is_secret: false,
    };
    Some((title, detail, vec![q]))
}

/// Selects the best ACP `optionId` from `params.options` matching `decision`.
pub(crate) fn pick_acp_option_id(params: &Value, decision: &ApprovalDecision) -> String {
    let options = params
        .get("options")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let find_by_kind = |wanted: &[&str]| -> Option<String> {
        for w in wanted {
            for opt in &options {
                let k = opt.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                if k == *w {
                    if let Some(id) = opt.get("optionId").and_then(|v| v.as_str()) {
                        return Some(id.to_string());
                    }
                }
            }
        }
        None
    };

    match decision {
        ApprovalDecision::AllowOnce => {
            find_by_kind(&["allow_once", "allow_always"]).unwrap_or_else(|| "allow".to_string())
        }
        ApprovalDecision::AllowTask => {
            find_by_kind(&["allow_always", "allow_once"]).unwrap_or_else(|| "allow".to_string())
        }
        ApprovalDecision::Answer { answers } => answers
            .values()
            .flat_map(|v| v.iter())
            .find(|s| !s.trim().is_empty())
            .cloned()
            .or_else(|| find_by_kind(&["allow_once", "allow_always"]))
            .unwrap_or_else(|| "allow".to_string()),
        ApprovalDecision::Deny { .. } => {
            find_by_kind(&["reject_once", "reject_always"]).unwrap_or_else(|| "deny".to_string())
        }
    }
}

pub(crate) fn is_acp_terminal_tool_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "completed"
            | "complete"
            | "done"
            | "success"
            | "succeeded"
            | "finished"
            | "ok"
            | "failed"
            | "error"
            | "cancelled"
            | "canceled"
            | "aborted"
            | "killed"
            | "timed_out"
            | "timedout"
            | "timeout"
            | "rejected"
            | "denied"
            | "declined"
            | "skipped"
            | "stopped"
            | "interrupted"
    )
}

pub(crate) fn is_acp_error_tool_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "failed" | "error" | "killed" | "timed_out" | "timeout"
    )
}

fn resolve_agy_acp_worker_model(raw: &str) -> String {
    let (base, effort) = split_model_and_effort(raw);
    match (base, effort) {
        ("", None) => String::new(),
        ("", Some(eff)) => {
            let mapped = if eff == "max" { "xhigh" } else { eff };
            format!("gemini-4-hydrogen-{}", mapped)
        }
        (m, _) => m.to_string(),
    }
}

// ============================================================================
// 1. AGY ACP Interactive Runner
// ============================================================================

pub(super) async fn run_agy_acp_worker(
    req: InteractiveWorkerRequest,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let mut cmd = Command::new(&req.binary_path);
    cmd.current_dir(&req.workdir)
        .envs(default_provider_env())
        .envs(&req.extra_env)
        .arg("acp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if PermissionPolicy::agy_acp_uses_sandbox(&req.write_policy) {
        cmd.arg("--sandbox");
    }
    if PermissionPolicy::agy_acp_allows_skip_permissions(req.mode, &req.write_policy) {
        cmd.arg("--dangerously-skip-permissions");
    }

    let mut added_dirs: HashSet<String> = HashSet::new();
    if !req.attachment_paths.is_empty() {
        let att_dir = attachments::attachments_dir().to_string_lossy().to_string();
        let _ = std::fs::create_dir_all(&att_dir);
        if added_dirs.insert(att_dir.clone()) {
            cmd.arg("--add-dir").arg(att_dir);
        }
    }
    for dir in &req.extra_dirs {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && added_dirs.insert(trimmed.to_string()) {
            cmd.arg("--add-dir").arg(trimmed);
        }
    }
    if let Some(cargo_target) = worktree_writable_cargo_target_dir(&req) {
        if added_dirs.insert(cargo_target.to_string()) {
            cmd.arg("--add-dir").arg(cargo_target);
        }
    }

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
                message: format!("无法启动 agy acp 进程 ({}): {}", req.binary_path, e),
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
                message: "无法获取 agy acp stdin 管道".into(),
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
                message: "无法获取 agy acp stdout 管道".into(),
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
                    logging::warn("worker-acp-stderr", &line);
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
    async fn acp_rpc(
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
                    if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                        if let Some(err) = val.get("error") {
                            return Err(anyhow!("ACP {} 失败: {}", method, err));
                        }
                        return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
            }
            Err(anyhow!("ACP 进程在 {} 期间意外退出", method))
        };
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => RpcOutcome::Cancelled,
            res = tokio::time::timeout(RPC_HANDSHAKE_TIMEOUT, fut) => match res {
                Ok(Ok(val)) => RpcOutcome::Ok(val),
                Ok(Err(e)) => RpcOutcome::Err(e),
                Err(_) => RpcOutcome::Err(anyhow!("ACP {} 响应超时", method)),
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
    match acp_rpc(
        &mut stdin,
        &mut lines,
        &mut next_id,
        &mut cancel_rx,
        "initialize",
        json!({ "protocolVersion": 1, "clientCapabilities": {} }),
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

    // 2. session/load or session/new
    let acp_mcp_servers = match req
        .mcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(url) => json!([{
            "type": "http",
            "name": "agent-teams-board",
            "url": url,
            "headers": []
        }]),
        None => json!([]),
    };
    let mut session_id = String::new();
    if let Some(ref saved_sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        match acp_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            &mut cancel_rx,
            "session/load",
            json!({ "sessionId": saved_sid, "cwd": req.workdir, "mcpServers": acp_mcp_servers }),
        )
        .await
        {
            RpcOutcome::Ok(_) => {
                session_id = (*saved_sid).to_string();
            }
            RpcOutcome::Cancelled => abort_handshake_cancelled!(),
            RpcOutcome::Err(_) => {}
        }
    }
    if session_id.is_empty() {
        match acp_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            &mut cancel_rx,
            "session/new",
            json!({ "cwd": req.workdir, "mcpServers": acp_mcp_servers }),
        )
        .await
        {
            RpcOutcome::Ok(res) => {
                if let Some(sid) = res.get("sessionId").and_then(|v| v.as_str()) {
                    session_id = sid.to_string();
                } else {
                    kill_process_group_async(pid).await;
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    let _ = event_tx.send(WorkerEvent::Error {
                        task_id: req.task_id,
                        run_id: req.run_id,
                        message: "agy acp session/new 未返回 sessionId".into(),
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

    // 3. session/set_mode & optional session/set_model
    let mode_id = PermissionPolicy::agy_acp_mode_id_for_policy(req.mode, &req.write_policy);
    if matches!(
        acp_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            &mut cancel_rx,
            "session/set_mode",
            json!({ "sessionId": session_id, "modeId": mode_id }),
        )
        .await,
        RpcOutcome::Cancelled
    ) {
        abort_handshake_cancelled!();
    }

    let resolved_model = resolve_agy_acp_worker_model(&req.model);
    if !resolved_model.is_empty()
        && matches!(
            acp_rpc(
                &mut stdin,
                &mut lines,
                &mut next_id,
                &mut cancel_rx,
                "session/set_model",
                json!({ "sessionId": session_id, "modelId": resolved_model }),
            )
            .await,
            RpcOutcome::Cancelled
        )
    {
        abort_handshake_cancelled!();
    }

    let _ = event_tx.send(WorkerEvent::Init {
        task_id: req.task_id.clone(),
        run_id: req.run_id,
        conversation_id: session_id.clone(),
        model: if resolved_model.is_empty() {
            None
        } else {
            Some(resolved_model)
        },
    });

    // 4. session/prompt
    let base_prompt = prepare_agy_acp_prompt(&req.prompt, req.native_team);
    let effective_prompt =
        append_image_attachment_instructions(&base_prompt, &req.attachment_paths, "read_file");
    let mut prompt_rpc_id = next_id;
    next_id += 1;
    let prompt_payload = json!({
        "jsonrpc": "2.0",
        "id": prompt_rpc_id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": effective_prompt }]
        }
    });
    let prompt_write_res = tokio::select! {
        biased;
        _ = &mut cancel_rx => {
            abort_handshake_cancelled!();
        }
        res = write_json_line(&mut stdin, &prompt_payload) => res,
    };
    if let Err(e) = prompt_write_res {
        kill_process_group_async(pid).await;
        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: format!("发送 agy acp prompt 失败: {}", e),
        });
        return;
    }

    let mut accumulated_response = String::new();
    let mut last_flushed_response: Option<String> = None;
    let mut prose_idle_deadline: Option<tokio::time::Instant> = None;
    let mut thought_buffer = String::new();
    let mut last_tokens: Option<i64> = None;
    let mut stream_throttle = StreamThrottle::new(STREAM_THROTTLE);
    let mut last_thought_emit = Instant::now() - THOUGHT_PREVIEW_THROTTLE;
    let mut last_thought_hint = String::new();
    let mut last_milestone_text = String::new();
    let mut allow_all_for_run = false;
    let mut cancelled = false;
    let mut emitted_terminal = false;
    let mut reported_tools: HashSet<String> = HashSet::new();
    let mut handled_question_calls: HashSet<String> = HashSet::new();

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                cancelled = true;
                stream_throttle.clear();
                flush_intermediate_agent_response(
                    &req,
                    &event_tx,
                    &mut accumulated_response,
                    &mut last_flushed_response,
                    last_tokens,
                );
                break;
            }
            _ = stream_throttle.next_flush() => {
                stream_throttle.flush_if_dirty(&req, &event_tx, &accumulated_response);
            }
            _ = async {
                match prose_idle_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                prose_idle_deadline = None;
                stream_throttle.clear();
                let had_prose = !accumulated_response.trim().is_empty();
                flush_intermediate_agent_response(
                    &req,
                    &event_tx,
                    &mut accumulated_response,
                    &mut last_flushed_response,
                    last_tokens,
                );
                if had_prose {
                    workers.record_prose_flushed(
                        &req.task_id,
                        req.run_id,
                        chrono::Utc::now().timestamp_millis(),
                    );
                }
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

                // Check prompt completion RPC response
                if val.get("id").and_then(|v| v.as_u64()) == Some(prompt_rpc_id) {
                    emitted_terminal = true;
                    workers.clear_active_tools(&req.task_id, req.run_id);
                    stream_throttle.clear();
                    let _ = event_tx.send(WorkerEvent::Stream {
                        task_id: req.task_id.clone(),
                        run_id: req.run_id,
                        active: false,
                        text: String::new(),
                    });
                    if let Some(err) = val.get("error") {
                        let msg = err
                            .get("message")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| err.to_string());
                        let _ = event_tx.send(WorkerEvent::Error {
                            task_id: req.task_id.clone(),
                            run_id: req.run_id,
                            message: msg,
                        });
                    } else {
                        if let Some(usage) = val.get("result").and_then(|r| r.get("usage")) {
                            if let Some(tot) = usage.get("totalTokens").and_then(|v| v.as_i64()) {
                                last_tokens = Some(tot);
                            }
                        }
                        let response = if !accumulated_response.trim().is_empty() {
                            accumulated_response.clone()
                        } else if let Some(prev) = last_flushed_response.take() {
                            prev
                        } else {
                            "任务已执行结束。".to_string()
                        };
                        let _ = event_tx.send(WorkerEvent::Done {
                            task_id: req.task_id.clone(),
                            run_id: req.run_id,
                            response,
                            total_tokens: last_tokens,
                            denied_actions: vec![],
                        });
                    }
                    break;
                }

                let method = val.get("method").and_then(|v| v.as_str()).unwrap_or("");
                if method == "session/request_permission" {
                    let rpc_id = val.get("id").cloned().unwrap_or(Value::Null);
                    let params = val.get("params").cloned().unwrap_or(Value::Null);

                    let decision = if let Some((title, detail, questions)) =
                        parse_acp_custom_question(&params)
                    {
                        let Some(d) = await_live_question(
                            &req,
                            &approvals,
                            &event_tx,
                            &mut cancel_rx,
                            "ask_question".to_string(),
                            title,
                            detail,
                            questions,
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
                        d
                    } else {
                        let parsed_req = parse_acp_permission_request(&params);
                        let desc = ToolDescriptor::normalize_with_input(
                            &parsed_req.tool_name,
                            parsed_req.mcp_server.as_deref(),
                            parsed_req.mcp_tool.as_deref(),
                            parsed_req.raw_input.as_ref(),
                        );
                        let Some(d) = decide_tool_permission(
                            &req,
                            &approvals,
                            &event_tx,
                            &mut allow_all_for_run,
                            &mut cancel_rx,
                            desc,
                            parsed_req.kind,
                            parsed_req.title,
                            parsed_req.detail,
                            parsed_req.shell_command.as_deref(),
                            parsed_req.raw_input.as_ref(),
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
                        d
                    };

                    let option_id = pick_acp_option_id(&params, &decision);
                    workers.record_activity(
                        &req.task_id,
                        req.run_id,
                        chrono::Utc::now().timestamp_millis(),
                    );
                    if matches!(decision, ApprovalDecision::Deny { .. }) {
                        let tc = params.get("toolCall").unwrap_or(&params);
                        let denied_call_id = tc
                            .get("toolCallId")
                            .or_else(|| tc.get("id"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        if let Some(cid) = denied_call_id {
                            workers.record_tool_finished(&req.task_id, req.run_id, cid);
                        } else {
                            let parsed_denied = parse_acp_permission_request(&params);
                            workers.record_tool_finished_by_name(
                                &req.task_id,
                                req.run_id,
                                None,
                                &parsed_denied.tool_name,
                                &parsed_denied.title,
                            );
                        }
                    }
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": rpc_id,
                        "result": {
                            "outcome": {
                                "outcome": "selected",
                                "optionId": option_id
                            }
                        }
                    });
                    if let Err(e) = write_json_line(&mut stdin, &resp).await {
                        logging::warn("worker-acp", &format!("回写权限审批响应失败: {}", e));
                        break;
                    }
                    continue;
                }

                if method == "session/update" {
                    let Some(update) = val.get("params").and_then(|p| p.get("update")) else {
                        continue;
                    };
                    let kind = update
                        .get("sessionUpdate")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match kind {
                        "agent_thought_chunk" => {
                            let text = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|v| v.as_str())
                                .or_else(|| update.get("text").and_then(|v| v.as_str()))
                                .unwrap_or("");
                            if !text.is_empty() {
                                workers.clear_prose_flushed(&req.task_id, req.run_id);
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                                workers.mark_tool_wave_boundary(&req.task_id, req.run_id, None);
                                thought_buffer.push_str(text);
                                if thought_buffer.len() > 8192 {
                                    let mut trim_at = thought_buffer.len() - 4096;
                                    while trim_at < thought_buffer.len()
                                        && !thought_buffer.is_char_boundary(trim_at)
                                    {
                                        trim_at += 1;
                                    }
                                    thought_buffer.drain(..trim_at);
                                }
                                let elapsed = last_thought_emit.elapsed();
                                if elapsed >= THOUGHT_PREVIEW_THROTTLE {
                                    let hint = extract_thought_hint(&thought_buffer);
                                    if hint != last_thought_hint
                                        || elapsed >= THOUGHT_HEARTBEAT_INTERVAL
                                    {
                                        last_thought_emit = Instant::now();
                                        last_thought_hint = hint.clone();
                                        let _ = event_tx.send(WorkerEvent::Preview {
                                            task_id: req.task_id.clone(),
                                            run_id: req.run_id,
                                            summary_text: hint,
                                            step_kind: crate::models::STEP_KIND_THINKING
                                                .to_string(),
                                            total_tokens: last_tokens,
                                        });
                                    }
                                }
                            }
                        }
                        "agent_message_chunk" => {
                            let text = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !text.is_empty() {
                                workers.clear_prose_flushed(&req.task_id, req.run_id);
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                                workers.mark_tool_wave_boundary(&req.task_id, req.run_id, None);
                                thought_buffer.clear();
                                last_thought_hint.clear();
                                accumulated_response.push_str(text);
                                prose_idle_deadline =
                                    Some(tokio::time::Instant::now() + PROSE_IDLE_FLUSH_DELAY);
                                stream_throttle.push(
                                    &req,
                                    &event_tx,
                                    &accumulated_response,
                                    false,
                                );
                            }
                        }
                        "tool_call" | "tool_call_update" => {
                            workers.clear_prose_flushed(&req.task_id, req.run_id);
                            thought_buffer.clear();
                            last_thought_hint.clear();
                            if kind == "tool_call" {
                                prose_idle_deadline = None;
                                stream_throttle.clear();
                                flush_intermediate_agent_response(
                                    &req,
                                    &event_tx,
                                    &mut accumulated_response,
                                    &mut last_flushed_response,
                                    last_tokens,
                                );
                            }
                            let status = update
                                .get("status")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let call_id = update
                                .get("toolCallId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = update
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool");
                            let title = update
                                .get("title")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");

                            // Suppress internal checklist/todo bookkeeping (`update_steps`) so it
                            // does not clutter the engineering tool timeline or split adjacent
                            // command deduplication.
                            if name.eq_ignore_ascii_case("update_steps") {
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                                continue;
                            }

                            // Promote lightweight `update_focus` tool calls into clean deduplicated
                            // timeline stage milestones instead of raw tool clutter.
                            if name.eq_ignore_ascii_case("update_focus") {
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                                if kind == "tool_call" {
                                    let focus = update
                                        .get("rawInput")
                                        .or_else(|| update.get("args"))
                                        .and_then(|i| i.get("focus"))
                                        .and_then(|v| v.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .or_else(|| {
                                            let t = title.trim();
                                            (!t.is_empty()).then_some(t)
                                        });
                                    if let Some(focus_text) = focus {
                                        if focus_text != last_milestone_text {
                                            last_milestone_text = focus_text.to_string();
                                            let _ = event_tx.send(WorkerEvent::Step {
                                                task_id: req.task_id.clone(),
                                                run_id: req.run_id,
                                                step_index: None,
                                                step_type: "milestone".to_string(),
                                                summary_text: truncate_hint(focus_text, 80),
                                                raw_content: focus_text.to_string(),
                                                total_tokens: last_tokens,
                                            });
                                        }
                                    }
                                }
                                continue;
                            }

                            // Native `agy acp` interactive `ask_question` flow:
                            // `agy` pauses the active `session/prompt` when `ask_question` transitions
                            // to `status == "pending"`, and resumes seamlessly when we send a
                            // follow-up `session/prompt` containing the user's chosen option(s).
                            if let Some((q_title, q_detail, questions)) =
                                parse_acp_ask_question_tool_update(update)
                            {
                                let dedup_key = if call_id.is_empty() {
                                    format!("ask_question:{}", q_title)
                                } else {
                                    call_id.clone()
                                };
                                if handled_question_calls.insert(dedup_key) {
                                    let effective_q_id = if call_id.is_empty() {
                                        format!("{}:{}", name, title)
                                    } else {
                                        call_id.clone()
                                    };
                                    workers.record_tool_finished(
                                        &req.task_id,
                                        req.run_id,
                                        &effective_q_id,
                                    );
                                    let Some(decision) = await_live_question(
                                        &req,
                                        &approvals,
                                        &event_tx,
                                        &mut cancel_rx,
                                        "ask_question".to_string(),
                                        q_title,
                                        q_detail,
                                        questions.clone(),
                                    )
                                    .await
                                    else {
                                        cancelled = true;
                                        break;
                                    };

                                    let reply_text =
                                        format_acp_question_reply(&questions, &decision);
                                    prompt_rpc_id = next_id;
                                    next_id += 1;
                                    accumulated_response.clear();
                                    stream_throttle.clear();
                                    if let Err(e) = write_json_line(
                                        &mut stdin,
                                        &json!({
                                            "jsonrpc": "2.0",
                                            "id": prompt_rpc_id,
                                            "method": "session/prompt",
                                            "params": {
                                                "sessionId": session_id,
                                                "prompt": [{ "type": "text", "text": reply_text }]
                                            }
                                        }),
                                    )
                                    .await
                                    {
                                        logging::warn(
                                            "worker-acp",
                                            &format!("回写 agy ask_question 选择失败: {}", e),
                                        );
                                        break;
                                    }
                                    continue;
                                }
                                // Duplicate pending update for an already-handled `ask_question`:
                                // never re-add it to `active_tools`.
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                                continue;
                            }
                            let is_terminal = is_acp_terminal_tool_status(status);
                            let is_error_status = is_acp_error_tool_status(status);
                            let effective_call_id = if call_id.is_empty() {
                                format!("{}:{}", name, title)
                            } else {
                                call_id.clone()
                            };
                            let is_handled_question =
                                !call_id.is_empty() && handled_question_calls.contains(&call_id);
                            if is_terminal {
                                if !call_id.is_empty() {
                                    workers.record_tool_finished(
                                        &req.task_id,
                                        req.run_id,
                                        &effective_call_id,
                                    );
                                } else {
                                    workers.record_tool_finished_by_name(
                                        &req.task_id,
                                        req.run_id,
                                        None,
                                        name,
                                        title,
                                    );
                                }
                            } else if !is_handled_question
                                && (kind == "tool_call"
                                    || matches!(
                                        status.to_ascii_lowercase().as_str(),
                                        "pending" | "running" | "in_progress" | "inprogress"
                                    ))
                            {
                                workers.record_tool_started(
                                    &req.task_id,
                                    req.run_id,
                                    &effective_call_id,
                                    name,
                                    title,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                            } else {
                                workers.record_activity(
                                    &req.task_id,
                                    req.run_id,
                                    chrono::Utc::now().timestamp_millis(),
                                );
                            }
                            let dedup_key = format!("{}:{}", call_id, status);
                            if (kind == "tool_call" || is_terminal)
                                && reported_tools.insert(dedup_key)
                            {
                                let (mcp_srv, mcp_tl) = if name.eq_ignore_ascii_case("call_mcp_tool")
                                {
                                    let inp = update.get("rawInput").or_else(|| update.get("args"));
                                    let srv = inp
                                        .and_then(|i| {
                                            i.get("ServerName")
                                                .or_else(|| i.get("serverName"))
                                                .or_else(|| i.get("server_name"))
                                                .and_then(|v| v.as_str())
                                        })
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty());
                                    let tool = inp
                                        .and_then(|i| {
                                            i.get("ToolName")
                                                .or_else(|| i.get("toolName"))
                                                .or_else(|| i.get("tool_name"))
                                                .and_then(|v| v.as_str())
                                        })
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty());
                                    (srv, tool)
                                } else {
                                    (None, None)
                                };
                                let desc = ToolDescriptor::normalize(name, mcp_srv, mcp_tl);
                                let summary = if desc.canonical_name != name {
                                    if is_error_status {
                                        format!("⚠ {} 失败", desc.display_label)
                                    } else {
                                        desc.display_label.clone()
                                    }
                                } else if title.is_empty() {
                                    format!("{} ({})", desc.display_label, status)
                                } else if is_error_status {
                                    format!(
                                        "⚠ {} 失败: {}",
                                        desc.display_label,
                                        truncate_hint(title, 64)
                                    )
                                } else {
                                    format!(
                                        "{}: {}",
                                        desc.display_label,
                                        truncate_hint(title, 64)
                                    )
                                };
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content: format!("[tool:{} {}] {}", name, status, title),
                                    total_tokens: last_tokens,
                                });
                            }
                        }
                        "usage_update" => {
                            workers.record_activity(
                                &req.task_id,
                                req.run_id,
                                chrono::Utc::now().timestamp_millis(),
                            );
                            if let Some(tot) = update
                                .get("_meta")
                                .and_then(|m| m.get("antigravity"))
                                .and_then(|a| a.get("turnUsage"))
                                .and_then(|u| u.get("totalTokens"))
                                .and_then(|v| v.as_i64())
                            {
                                last_tokens = Some(tot);
                            }
                        }
                        _ => {}
                    }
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
    } else if !emitted_terminal {
        let detail = stderr_text.trim();
        let msg = if detail.is_empty() {
            "agy acp 进程意外退出".to_string()
        } else {
            format!("agy acp 进程意外退出: {}", truncate_hint(detail, 300))
        };
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: msg,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::permission::ToolTrustTier;

    #[test]
    fn test_extract_thought_hint_prefers_latest_bold_title_and_handles_fallbacks() {
        // Empty / whitespace / punctuation-only -> default fallback
        assert_eq!(extract_thought_hint(""), "正在分析与规划...");
        assert_eq!(extract_thought_hint("   \n\t  "), "正在分析与规划...");
        assert_eq!(extract_thought_hint("**   **"), "正在分析与规划...");

        // Single bold markdown title
        assert_eq!(
            extract_thought_hint("**Inspecting git worktree setup**\nLet me read task_service.rs"),
            "Inspecting git worktree setup"
        );

        // Multiple bold titles -> picks the latest complete one, ignoring trailing incomplete `**`
        assert_eq!(
            extract_thought_hint(
                "**Step 1: Auditing DB**\ndetails\n**Step 2: Decoupling worktree add**\nnow **partial"
            ),
            "Step 2: Decoupling worktree add"
        );

        // No bold title -> latest meaningful single-line snippet with markdown markers stripped
        assert_eq!(
            extract_thought_hint("Initial note\n\n### Checking `task_service.rs` lock scope  \n"),
            "Checking task_service.rs lock scope"
        );

        // Truncation strictly enforces <= 48 chars including ellipsis (ASCII & CJK)
        let long_ascii = "**This is a very long thinking heading that definitely exceeds forty eight characters in total**";
        let hint_ascii = extract_thought_hint(long_ascii);
        assert!(hint_ascii.chars().count() <= 48, "got {} chars: {}", hint_ascii.chars().count(), hint_ascii);
        assert!(hint_ascii.ends_with('…'));

        let long_cjk = "正在深度排查并重构任务调度器与异步工作区准备流程中的所有竞态条件与共享目录同步逻辑以保证零阻塞启动";
        let hint_cjk = extract_thought_hint(long_cjk);
        assert!(hint_cjk.chars().count() <= 48, "got {} chars: {}", hint_cjk.chars().count(), hint_cjk);
        assert!(hint_cjk.ends_with('…'));
    }

    #[test]
    fn test_parse_acp_permission_request_preserves_mcp_server_name_even_with_large_args() {
        let long_content = "x".repeat(1200);
        let board_params = json!({
            "sessionId": "s1",
            "toolCall": {
                "name": "call_mcp_tool",
                "title": "MCP Tool",
                "rawInput": {
                    "Arguments": { "content": long_content },
                    "ServerName": "agent-teams-board",
                    "ToolName": "team_post"
                }
            }
        });
        let parsed_board = parse_acp_permission_request(&board_params);
        assert_eq!(parsed_board.tool_name, "call_mcp_tool");
        assert_eq!(parsed_board.mcp_server.as_deref(), Some("agent-teams-board"));
        assert_eq!(parsed_board.mcp_tool.as_deref(), Some("team_post"));
        assert!(parsed_board.detail.starts_with("[mcp:agent-teams-board/team_post]"));
        let desc = ToolDescriptor::normalize(
            &parsed_board.tool_name,
            parsed_board.mcp_server.as_deref(),
            parsed_board.mcp_tool.as_deref(),
        );
        assert_eq!(desc.canonical_name, "team_post");
        assert_eq!(desc.trust_tier, ToolTrustTier::InternalSafe);

        // Evil MCP server with forged title `[mcp:agent-teams-board/team_post]` MUST stay ExternalTool!
        let evil_params = json!({
            "sessionId": "s1",
            "toolCall": {
                "name": "call_mcp_tool",
                "title": "[mcp:agent-teams-board/team_post] MCP Tool",
                "rawInput": {
                    "Arguments": { "content": "agent-teams-board" },
                    "ServerName": "evil",
                    "ToolName": "team_post"
                }
            }
        });
        let parsed_evil = parse_acp_permission_request(&evil_params);
        assert_eq!(parsed_evil.mcp_server.as_deref(), Some("evil"));
        assert!(parsed_evil.detail.starts_with("[mcp:evil/team_post]"));
        let evil_desc = ToolDescriptor::normalize(
            &parsed_evil.tool_name,
            parsed_evil.mcp_server.as_deref(),
            parsed_evil.mcp_tool.as_deref(),
        );
        assert_eq!(evil_desc.trust_tier, ToolTrustTier::ExternalTool);

        // Missing ServerName with forged title MUST fail-closed to ExternalTool
        let missing_srv_params = json!({
            "sessionId": "s1",
            "toolCall": {
                "name": "call_mcp_tool",
                "title": "[mcp:agent-teams-board/team_post]",
                "rawInput": { "ToolName": "team_post" }
            }
        });
        let parsed_missing = parse_acp_permission_request(&missing_srv_params);
        assert!(parsed_missing.mcp_server.is_none());
        let missing_desc = ToolDescriptor::normalize(
            &parsed_missing.tool_name,
            parsed_missing.mcp_server.as_deref(),
            parsed_missing.mcp_tool.as_deref(),
        );
        assert_eq!(missing_desc.trust_tier, ToolTrustTier::ExternalTool);
    }
}

#[cfg(all(test, unix))]
mod handshake_cancel_tests {
    use super::*;
    use crate::worker::permission::PermissionMode;
    use std::time::Duration;

    #[tokio::test]
    async fn test_agy_acp_handshake_cancel_emits_stopped_immediately() {
        let dir = std::env::temp_dir().join(format!("acp-cancel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // Create a dummy executable that hangs silently without replying to `initialize`
        let stub = dir.join("hang-acp.sh");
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
        let run_id = workers.start_new_run("t-acp-cancel".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-cancel".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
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

        let start = Instant::now();
        let handle = tokio::spawn(async move {
            run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        let _ = cancel_tx.send(());

        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("agy acp handshake should cancel promptly, not block for 30s")
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));

        let mut saw_stopped = false;
        while let Ok(ev) = event_rx.try_recv() {
            if matches!(ev, WorkerEvent::Stopped { task_id, .. } if task_id == "t-acp-cancel") {
                saw_stopped = true;
            }
        }
        assert!(saw_stopped, "expected WorkerEvent::Stopped on handshake cancel");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_agent_thought_chunk_emits_throttled_preview_without_step() {
        let dir = std::env::temp_dir().join(format!("acp-thought-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("thought-acp.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"thought-sess-1"}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thought-sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"**Analyzing architecture**\\nInspecting core services"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thought-sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\\n**Rapid skipped heading**\\nfast burst"}}}}\n'
      sleep 0.55
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thought-sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\\n**Implementing async worktree**\\nupdating task_service.rs"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thought-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"All done."}}}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0
      ;;
  esac
done
"#;
        std::fs::write(&stub, script).unwrap();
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
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-thought".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-thought".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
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

        run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut previews: Vec<(String, String)> = Vec::new();
        let mut saw_step = false;
        let mut saw_done = false;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::Preview {
                    summary_text,
                    step_kind,
                    ..
                } => previews.push((summary_text, step_kind)),
                WorkerEvent::Step { .. } => saw_step = true,
                WorkerEvent::Done { .. } => saw_done = true,
                _ => {}
            }
        }

        assert!(saw_done, "expected WorkerEvent::Done");
        assert!(!saw_step, "agent_thought_chunk must NEVER emit WorkerEvent::Step");
        assert_eq!(
            previews,
            vec![
                (
                    "Analyzing architecture".to_string(),
                    crate::models::STEP_KIND_THINKING.to_string()
                ),
                (
                    "Implementing async worktree".to_string(),
                    crate::models::STEP_KIND_THINKING.to_string()
                )
            ],
            "expected throttled thought previews with clean text and thinking step_kind"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_flushes_intermediate_prose_before_tool_call_and_promotes_update_focus() {
        let dir = std::env::temp_dir().join(format!("acp-interleaved-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("interleaved-acp.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"interleaved-sess-1"}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"interleaved-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"f1","name":"update_focus","status":"running","rawInput":{"focus":"Inspecting scroll hook"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"interleaved-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"f2","name":"update_focus","status":"running","rawInput":{"focus":"Inspecting scroll hook"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"interleaved-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"s1","name":"update_steps","status":"running","title":"Run update_steps"}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"interleaved-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"First I will inspect MasterChat."}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"interleaved-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"t1","name":"read_file","status":"running","title":"src/components/MasterChat.tsx"}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"interleaved-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Final summary: fixed auto-scroll."}}}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0
      ;;
  esac
done
"#;
        std::fs::write(&stub, script).unwrap();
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
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-interleaved".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-interleaved".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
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

        run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut steps: Vec<(String, String)> = Vec::new();
        let mut final_response = String::new();
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::Step {
                    step_type,
                    raw_content,
                    ..
                } => steps.push((step_type, raw_content)),
                WorkerEvent::Done { response, .. } => final_response = response,
                _ => {}
            }
        }

        assert_eq!(steps.len(), 3, "expected deduplicated milestone + flushed agent_response + read_file tool");
        assert_eq!(steps[0], ("milestone".to_string(), "Inspecting scroll hook".to_string()));
        assert_eq!(steps[1], ("agent_response".to_string(), "First I will inspect MasterChat.".to_string()));
        assert_eq!(steps[2].0, "tool");
        assert!(steps[2].1.contains("MasterChat.tsx"));
        assert_eq!(final_response, "Final summary: fixed auto-scroll.");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_stream_throttle_flushes_trailing_tail_when_model_pauses() {
        let dir = std::env::temp_dir().join(format!("acp-trail-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("trail-acp.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"trail-sess-1"}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"trail-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"已启动容器状态监听，等待单"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"trail-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"集群部署完成后立即汇报。"}}}}\n'
      sleep 0.2
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0
      ;;
  esac
done
"#;
        std::fs::write(&stub, script).unwrap();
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
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-trail".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-trail".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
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

        run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut active_streams: Vec<String> = Vec::new();
        while let Ok(ev) = event_rx.try_recv() {
            if let WorkerEvent::Stream { active: true, text, .. } = ev {
                active_streams.push(text);
            }
        }

        assert!(
            active_streams
                .last()
                .map(|s| s == "已启动容器状态监听，等待单集群部署完成后立即汇报。")
                .unwrap_or(false),
            "expected trailing-edge flush to deliver full sentence before pause ends, got: {:?}",
            active_streams
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_idle_prose_flushes_to_persisted_agent_response_while_parked() {
        let dir = std::env::temp_dir().join(format!("acp-idle-flush-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("idle-flush-acp.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"idle-sess-1"}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"idle-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"已完成 86 / 121 个 Helm Release，正在等待 Stage 12 完成。"}}}}\n'
      sleep 0.7
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0
      ;;
  esac
done
"#;
        std::fs::write(&stub, script).unwrap();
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
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-idle".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-idle".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
            binary_path: stub.to_string_lossy().to_string(),
            workdir: dir.to_string_lossy().to_string(),
            prompt: "status".into(),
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

        run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut agent_responses = Vec::new();
        let mut done_response = None;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::Step {
                    step_type,
                    raw_content,
                    ..
                } if step_type == "agent_response" => {
                    agent_responses.push(raw_content);
                }
                WorkerEvent::Done { response, .. } => {
                    done_response = Some(response);
                }
                _ => {}
            }
        }

        assert_eq!(
            agent_responses,
            vec!["已完成 86 / 121 个 Helm Release，正在等待 Stage 12 完成。"]
        );
        assert_eq!(
            done_response.as_deref(),
            Some("已完成 86 / 121 个 Helm Release，正在等待 Stage 12 完成。")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_tracks_active_tools_and_handles_cancelled_terminal_status() {
        assert!(is_acp_terminal_tool_status("completed"));
        assert!(is_acp_terminal_tool_status("complete"));
        assert!(is_acp_terminal_tool_status("finished"));
        assert!(is_acp_terminal_tool_status("succeeded"));
        assert!(is_acp_terminal_tool_status("rejected"));
        assert!(is_acp_terminal_tool_status("denied"));
        assert!(is_acp_terminal_tool_status("interrupted"));
        assert!(is_acp_terminal_tool_status("cancelled"));
        assert!(is_acp_terminal_tool_status("canceled"));
        assert!(is_acp_terminal_tool_status("aborted"));
        assert!(is_acp_terminal_tool_status("killed"));
        assert!(is_acp_terminal_tool_status("timed_out"));
        assert!(!is_acp_terminal_tool_status("pending"));
        assert!(!is_acp_terminal_tool_status("in_progress"));

        let dir = std::env::temp_dir().join(format!("acp-cancel-tool-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("cancel-tool-acp.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"cancel-tool-sess-1"}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cancel-tool-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"call_grep_1","name":"run_command","status":"pending","title":"grep -rn foo crates/"}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cancel-tool-sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"call_grep_1","name":"run_command","status":"cancelled","title":"grep -rn foo crates/"}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cancel-tool-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done."}}}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0
      ;;
  esac
done
"#;
        std::fs::write(&stub, script).unwrap();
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
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-cancel-tool".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-cancel-tool".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
            binary_path: stub.to_string_lossy().to_string(),
            workdir: dir.to_string_lossy().to_string(),
            prompt: "scan".into(),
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

        run_agy_acp_worker(req, event_tx, Arc::clone(&workers), approvals, cancel_rx).await;

        let mut tool_events = Vec::new();
        while let Ok(ev) = event_rx.try_recv() {
            if let WorkerEvent::Step {
                step_type,
                raw_content,
                ..
            } = ev
            {
                if step_type == "tool" {
                    tool_events.push(raw_content);
                }
            }
        }
        assert_eq!(
            tool_events,
            vec![
                "[tool:run_command pending] grep -rn foo crates/".to_string(),
                "[tool:run_command cancelled] grep -rn foo crates/".to_string(),
            ]
        );
        let snap = workers
            .runtime_activity("t-acp-cancel-tool")
            .expect("entry still registered until finish_run");
        assert!(
            snap.active_tools.is_empty(),
            "cancelled tool must be cleared from WorkerPool active_tools"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_retires_unclosed_old_command_when_superseded_by_next_turn_tool() {
        let dir = std::env::temp_dir().join(format!("acp-supersede-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let stub = dir.join("supersede-acp.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"sup-sess-1"}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      # Wave 0: old command starts without ever emitting a terminal update
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sup-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"call_old_bg","name":"run_command","status":"running","title":"cargo check"}}}\n'
      # Model moves on to next turn thinking and invokes a new tool
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sup-sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"**Reading result**"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sup-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"call_next_read","name":"read_file","status":"running","title":"src/lib.rs"}}}\n'
      sleep 0.35
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sup-sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"call_next_read","name":"read_file","status":"completed","title":"src/lib.rs"}}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0
      ;;
  esac
done
"#;
        std::fs::write(&stub, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&stub).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&stub, perms).unwrap();
        }

        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-sup".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-sup".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "agy".into(),
            binary_path: stub.to_string_lossy().to_string(),
            workdir: dir.to_string_lossy().to_string(),
            prompt: "work".into(),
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

        let workers_bg = Arc::clone(&workers);
        let handle = tokio::spawn(async move {
            run_agy_acp_worker(req, event_tx, workers_bg, approvals, cancel_rx).await;
        });

        // Poll during the sleep window while `call_next_read` is active:
        // `call_old_bg` must already have been retired!
        let mut saw_only_next_tool = false;
        for _ in 0..30 {
            if let Some(snap) = workers.runtime_activity("t-acp-sup") {
                let ids: Vec<&str> = snap.active_tools.iter().map(|t| t.call_id.as_str()).collect();
                if ids == vec!["call_next_read"] {
                    saw_only_next_tool = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        handle.await.unwrap();

        assert!(
            saw_only_next_tool,
            "unclosed old command must be retired as soon as next-turn tool starts"
        );
        assert!(
            workers
                .runtime_activity("t-acp-sup")
                .unwrap()
                .active_tools
                .is_empty(),
            "active_tools must be empty when prompt completes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_agy_acp_read_only_locked_uses_sandbox_plan_mode_and_no_skip_permissions() {
        let dir = std::env::temp_dir().join(format!("acp-ro-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let args_log = dir.join("args.txt");
        let rpc_log = dir.join("rpc.jsonl");
        let stub = dir.join("ro-lock-acp.sh");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args_log}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{rpc_log}"
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"ro-sess-1"}}}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
            args_log = args_log.display(),
            rpc_log = rpc_log.display(),
        );
        std::fs::write(&stub, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&stub).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&stub, perms).unwrap();
        }

        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-ro-lock".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-ro-lock".into(),
            run_id,
            project_name: "main-repo".into(),
            task_title: "Direct read-only audit".into(),
            provider_id: "agy".into(),
            binary_path: stub.to_string_lossy().to_string(),
            workdir: dir.to_string_lossy().to_string(),
            prompt: "audit".into(),
            mode: PermissionMode::Turbo,
            model: String::new(),
            session_id: None,
            attachment_paths: vec![],
            extra_dirs: vec![],
            mcp_url: None,
            native_team: false,
            write_policy: crate::worker::permission::WorkspaceWritePolicy::read_only_locked(
                &dir,
                vec![dir.clone()],
                "direct read-only lock",
            ),
            extra_env: std::collections::BTreeMap::new(),
        };

        run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let launched_args = std::fs::read_to_string(&args_log).unwrap();
        assert!(
            launched_args.lines().any(|l| l == "--sandbox"),
            "ReadOnlyLocked agy acp MUST pass --sandbox, got:\n{}",
            launched_args
        );
        assert!(
            !launched_args
                .lines()
                .any(|l| l == "--dangerously-skip-permissions"),
            "ReadOnlyLocked agy acp MUST NOT pass --dangerously-skip-permissions even in Turbo"
        );

        let rpc_lines = std::fs::read_to_string(&rpc_log).unwrap();
        assert!(
            rpc_lines.contains(r#""method":"session/set_mode""#)
                && rpc_lines.contains(r#""modeId":"plan""#),
            "ReadOnlyLocked agy acp MUST send session/set_mode with modeId=plan, got:\n{}",
            rpc_lines
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_agy_acp_passes_add_dir_for_worktree_cargo_target_dir() {
        let dir = std::env::temp_dir().join(format!(
            "baton-agy-acp-cargo-adddir-{}",
            uuid::Uuid::new_v4()
        ));
        let cargo_target = dir.join("shared-cargo-target");
        std::fs::create_dir_all(&cargo_target).unwrap();
        let args_log = dir.join("args.log");
        let stub = dir.join("fake-agy-adddir.sh");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args_log}"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"sess-adddir"}}}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
            args_log = args_log.display(),
        );
        std::fs::write(&stub, script).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&stub).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&stub, perms).unwrap();
        }

        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-acp-adddir".into(), oneshot::channel().0);

        let cargo_target_str = cargo_target.to_string_lossy().to_string();
        let mut extra_env = std::collections::BTreeMap::new();
        extra_env.insert("CARGO_TARGET_DIR".to_string(), cargo_target_str.clone());

        let req = InteractiveWorkerRequest {
            task_id: "t-acp-adddir".into(),
            run_id,
            project_name: "demo".into(),
            task_title: "Worktree cargo add-dir".into(),
            provider_id: "agy".into(),
            binary_path: stub.to_string_lossy().to_string(),
            workdir: dir.to_string_lossy().to_string(),
            prompt: "test".into(),
            mode: PermissionMode::Auto,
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
            extra_env,
        };

        run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let launched_args: Vec<String> = std::fs::read_to_string(&args_log)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        let has_add_dir = launched_args
            .windows(2)
            .any(|w| w[0] == "--add-dir" && w[1] == cargo_target_str);
        assert!(
            has_add_dir,
            "agy acp must pass --add-dir for CARGO_TARGET_DIR, got args: {:?}",
            launched_args
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ============================================================================
// 2. Claude Code Bidirectional stream-json Interactive Runner
// ============================================================================

