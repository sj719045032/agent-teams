//! Claude Code (`claude -p --input-format stream-json --output-format stream-json`)
//! interactive bidirectional worker runner.

use super::{
    await_live_question, decide_tool_permission, flush_intermediate_agent_response,
    prompt_starts_with_native_team_slash, worktree_writable_cargo_target_dir, write_json_line,
    InteractiveWorkerRequest, StreamThrottle, STREAM_THROTTLE,
};
use crate::attachments;
use crate::logging;
use crate::worker::approval::{
    ApprovalBroker, ApprovalDecision, InteractionQuestion, QuestionOption,
};
use crate::worker::claude_provider::ClaudeProvider;
use crate::worker::permission::{PermissionPolicy, ToolDescriptor};
use crate::worker::provider::{
    append_image_attachment_instructions, default_provider_env, localize_tool_label,
    split_model_and_effort, truncate_hint, AgentCliProvider, NormalizedStreamEvent,
};
use crate::worker::{kill_process_group_async, WorkerEvent, WorkerPool};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

pub(crate) fn parse_claude_ask_user_question(
    req_obj: &Value,
) -> Option<(String, String, Vec<InteractionQuestion>)> {
    let tool_name = req_obj.get("tool_name").and_then(|v| v.as_str())?;
    if !tool_name.eq_ignore_ascii_case("AskUserQuestion") {
        return None;
    }
    let raw_questions = req_obj
        .get("input")
        .and_then(|i| i.get("questions"))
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
            .get("multiSelect")
            .or_else(|| item.get("multi_select"))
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

/// Builds a Claude Code `control_response` for `AskUserQuestion`.
pub(crate) fn build_claude_question_response(
    request_id: &str,
    original_input: &Value,
    questions: &[InteractionQuestion],
    decision: &ApprovalDecision,
) -> Value {
    match decision {
        ApprovalDecision::Answer { answers } => {
            let mut updated = original_input.clone();
            if !updated.is_object() {
                updated = json!({});
            }
            let mut ans_map = serde_json::Map::new();
            for q in questions {
                if let Some(vals) = answers.get(&q.id) {
                    let joined = vals
                        .iter()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !joined.is_empty() {
                        ans_map.insert(q.question.clone(), Value::String(joined));
                    }
                }
            }
            if let Some(obj) = updated.as_object_mut() {
                obj.insert("answers".to_string(), Value::Object(ans_map));
            }
            json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": request_id,
                    "response": {
                        "behavior": "allow",
                        "updatedInput": updated
                    }
                }
            })
        }
        ApprovalDecision::AllowOnce | ApprovalDecision::AllowTask => json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {
                    "behavior": "allow",
                    "updatedInput": original_input
                }
            }
        }),
        ApprovalDecision::Deny { reason } => json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {
                    "behavior": "deny",
                    "message": reason.as_deref().unwrap_or("用户取消了选项确认")
                }
            }
        }),
    }
}

pub(crate) fn parse_claude_control_request(req_obj: &Value) -> (String, String, String, String) {
    let tool_name = req_obj
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("Tool")
        .to_string();
    let input = req_obj.get("input");
    let kind = match tool_name.as_str() {
        "Bash" | "PowerShell" => "command",
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "file_edit",
        _ => "tool",
    }
    .to_string();

    let cmd = input
        .and_then(|i| i.get("command").and_then(|v| v.as_str()))
        .unwrap_or("");
    let file_path = input
        .and_then(|i| {
            i.get("file_path")
                .or_else(|| i.get("path"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");
    let desc = req_obj
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();

    let title = if !cmd.is_empty() {
        truncate_hint(cmd, 96)
    } else if !file_path.is_empty() {
        truncate_hint(file_path, 96)
    } else if !desc.is_empty() {
        truncate_hint(desc, 96)
    } else {
        localize_tool_label(&tool_name).to_string()
    };

    let detail = if !cmd.is_empty() {
        if !desc.is_empty() && desc != cmd {
            format!("{}\n# {}", cmd, desc)
        } else {
            cmd.to_string()
        }
    } else if !file_path.is_empty() {
        file_path.to_string()
    } else if let Some(inp) = input {
        serde_json::to_string_pretty(inp)
            .unwrap_or_default()
            .chars()
            .take(600)
            .collect()
    } else {
        title.clone()
    };

    (tool_name, kind, title, detail)
}

/// Builds a Claude Code `control_response` JSON payload for `can_use_tool`.
pub(crate) fn build_claude_control_response(
    request_id: &str,
    original_input: &Value,
    decision: &ApprovalDecision,
) -> Value {
    match decision {
        ApprovalDecision::AllowOnce
        | ApprovalDecision::AllowTask
        | ApprovalDecision::Answer { .. } => json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {
                    "behavior": "allow",
                    "updatedInput": original_input
                }
            }
        }),
        ApprovalDecision::Deny { reason } => json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {
                    "behavior": "deny",
                    "message": reason.as_deref().unwrap_or("用户拒绝了该操作权限")
                }
            }
        }),
    }
}

/// Tracks top-level Claude Code `Agent` / `Task` subagent spawns so child
/// `tool_use` / `tool_result` lines (linked via `parent_tool_use_id`) can be
/// attributed to `subagent-1`, `subagent-2`, ... and completed subagent
/// `tool_result` blocks emit structured `subagent_report` events.
#[derive(Debug, Default)]
pub(crate) struct ClaudeSubagentTracker {
    tool_id_to_key: HashMap<String, String>,
    next_index: usize,
}

fn extract_claude_tool_result_text(block: &Value, line_val: &Value) -> String {
    if let Some(content) = block.get("content") {
        if let Some(s) = content.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        } else if let Some(arr) = content.as_array() {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(s) = item.as_str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        parts.push(t.to_string());
                    }
                } else if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
            if !parts.is_empty() {
                return parts.join("\n\n");
            }
        }
    }
    if let Some(tur) = line_val.get("tool_use_result") {
        if let Some(s) = tur.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        } else if let Some(arr) = tur.get("content").and_then(|v| v.as_array()) {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
            if !parts.is_empty() {
                return parts.join("\n\n");
            }
        } else if let Some(t) = tur.get("text").and_then(|v| v.as_str()) {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

impl ClaudeSubagentTracker {
    /// Inspects a parsed Claude Code `stream-json` object and returns:
    /// - `parent_subagent_key`: `Some("subagent-N")` if this line belongs to a tracked subagent via `parent_tool_use_id`.
    /// - `completed_reports`: any `(subagent_key, truncated_report)` pairs extracted from `tool_result` blocks matching a tracked `Agent`/`Task` spawn.
    pub(crate) fn observe_stream_value(
        &mut self,
        val: &Value,
    ) -> (Option<String>, Vec<(String, String)>) {
        let raw_parent = val
            .get("parent_tool_use_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let parent_key = raw_parent.and_then(|pid| self.tool_id_to_key.get(pid).cloned());
        let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let mut completed_reports = Vec::new();

        if msg_type == "assistant" && raw_parent.is_none() {
            if let Some(blocks) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for block in blocks {
                    if block.get("type").and_then(|v| v.as_str()) != Some("tool_use") {
                        continue;
                    }
                    let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if name != "Agent" && name != "Task" {
                        continue;
                    }
                    let Some(id) = block
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if !self.tool_id_to_key.contains_key(id) {
                        self.next_index += 1;
                        self.tool_id_to_key
                            .insert(id.to_string(), format!("subagent-{}", self.next_index));
                    }
                }
            }
        } else if msg_type == "user" {
            if let Some(blocks) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for block in blocks {
                    if block.get("type").and_then(|v| v.as_str()) != Some("tool_result") {
                        continue;
                    }
                    let Some(tid) = block
                        .get("tool_use_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if let Some(subagent_key) = self.tool_id_to_key.get(tid) {
                        let text = extract_claude_tool_result_text(block, val);
                        if !text.is_empty() {
                            completed_reports
                                .push((subagent_key.clone(), truncate_hint(&text, 4000)));
                        }
                    }
                }
            }
        }

        (parent_key, completed_reports)
    }
}

fn track_claude_active_tools(
    val: &Value,
    workers: &WorkerPool,
    task_id: &str,
    run_id: u64,
) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let scope = val
        .get("parent_tool_use_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match msg_type {
        "result" => {
            workers.record_activity(task_id, run_id, now_ms);
            workers.clear_active_tools(task_id, run_id);
            return;
        }
        "stream_event" => {
            workers.record_activity(task_id, run_id, now_ms);
            let event_type = val
                .get("event")
                .and_then(|e| e.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let delta_type = val
                .get("event")
                .and_then(|e| e.get("delta"))
                .and_then(|d| d.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if event_type == "message_start"
                || matches!(delta_type, "text_delta" | "thinking_delta")
            {
                workers.mark_tool_wave_boundary(task_id, run_id, scope);
            }
            return;
        }
        _ => {}
    }

    let Some(blocks) = val
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    else {
        return;
    };

    let has_text_or_thinking = blocks.iter().any(|b| {
        matches!(
            b.get("type").and_then(|v| v.as_str()),
            Some("text") | Some("thinking")
        )
    });
    if has_text_or_thinking {
        workers.record_activity(task_id, run_id, now_ms);
        workers.mark_tool_wave_boundary(task_id, run_id, scope);
    }

    for block in blocks {
        match block.get("type").and_then(|v| v.as_str()) {
            Some("tool_use") => {
                let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                let title = block
                    .get("input")
                    .and_then(|inp| {
                        inp.get("command")
                            .or_else(|| inp.get("file_path"))
                            .or_else(|| inp.get("path"))
                            .or_else(|| inp.get("pattern"))
                            .or_else(|| inp.get("description"))
                            .and_then(|v| v.as_str())
                    })
                    .unwrap_or("");
                workers.record_tool_started_in_scope(
                    task_id, run_id, scope, id, name, title, now_ms,
                );
            }
            Some("tool_result") => {
                if let Some(id) = block.get("tool_use_id").and_then(|v| v.as_str()) {
                    workers.record_tool_finished_at(task_id, run_id, id, now_ms);
                    // If this `tool_result` closed a parent `Agent`/`Task` subagent,
                    // flush any residual child-scope active tools too.
                    workers.finish_tools_for_scope(task_id, run_id, id);
                }
            }
            _ => {}
        }
    }
}

pub(super) async fn run_claude_interactive_worker(
    req: InteractiveWorkerRequest,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let native_team_active = req.native_team || prompt_starts_with_native_team_slash(&req.prompt);
    let base_prompt = if req.native_team && !req.prompt.trim_start().starts_with('/') {
        format!(
            "{}\n\n[原生多 Agent 协同模式已启用：请对可并行的独立子模块合理使用原生 Task/子 Agent 并行拆分执行与复核，最后统一汇总结果]",
            req.prompt
        )
    } else {
        req.prompt.clone()
    };
    let effective_prompt =
        append_image_attachment_instructions(&base_prompt, &req.attachment_paths, "Read");
    let claude_perm_mode =
        PermissionPolicy::claude_interactive_permission_mode_for_policy(req.mode, &req.write_policy);

    let mut args = vec![
        "-p".to_string(),
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--permission-mode".to_string(),
        claude_perm_mode.to_string(),
        "--permission-prompt-tool".to_string(),
        "stdio".to_string(),
    ];

    let (base_model, reasoning_effort) = split_model_and_effort(&req.model);
    if !base_model.is_empty() {
        args.push("--model".to_string());
        args.push(base_model.to_string());
    }
    if let Some(eff) = reasoning_effort {
        args.push("--effort".to_string());
        args.push(eff.to_string());
    }
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--resume".to_string());
        args.push(sid.to_string());
    }
    let _mcp_config_guard = if let Some(url) = req
        .mcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match crate::mcp::write_secure_mcp_config_file("agent-teams-board", url) {
            Ok(guard) => {
                args.push("--mcp-config".to_string());
                args.push(guard.path().to_string_lossy().to_string());
                Some(guard)
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::Error {
                    task_id: req.task_id,
                    run_id: req.run_id,
                    message: format!("无法创建临时 MCP 配置文件: {}", e),
                });
                return;
            }
        }
    } else {
        None
    };

    let mut added_dirs: HashSet<String> = HashSet::new();
    if !req.attachment_paths.is_empty() {
        let att_dir = attachments::attachments_dir().to_string_lossy().to_string();
        if added_dirs.insert(att_dir.clone()) {
            args.push("--add-dir".to_string());
            args.push(att_dir);
        }
        for att in &req.attachment_paths {
            if let Some(parent) = Path::new(att).parent() {
                let p_str = parent.to_string_lossy().to_string();
                if !p_str.is_empty() && added_dirs.insert(p_str.clone()) {
                    args.push("--add-dir".to_string());
                    args.push(p_str);
                }
            }
        }
    }
    for dir in &req.extra_dirs {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && added_dirs.insert(trimmed.to_string()) {
            args.push("--add-dir".to_string());
            args.push(trimmed.to_string());
        }
    }
    if let Some(cargo_target) = worktree_writable_cargo_target_dir(&req) {
        if added_dirs.insert(cargo_target.to_string()) {
            args.push("--add-dir".to_string());
            args.push(cargo_target.to_string());
        }
    }

    let mut cmd = Command::new(&req.binary_path);
    cmd.current_dir(&req.workdir)
        .args(&args)
        .envs(default_provider_env())
        .envs(&req.extra_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if native_team_active {
        cmd.env("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", "1");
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
                message: format!("无法启动 claude 交互进程 ({}): {}", req.binary_path, e),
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
                message: "无法获取 claude stdin 管道".into(),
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
                message: "无法获取 claude stdout 管道".into(),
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
                    logging::warn("worker-claude-stderr", &line);
                    if buf.len() < 4000 {
                        buf.push_str(&line);
                        buf.push('\n');
                    }
                }
            }
        }
        buf
    });

    // Send the initial user turn via stream-json stdin (keep stdin open for control_response!)
    if let Err(e) = write_json_line(
        &mut stdin,
        &json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": effective_prompt
            }
        }),
    )
    .await
    {
        kill_process_group_async(pid).await;
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: format!("发送 claude user 消息失败: {}", e),
        });
        return;
    }

    let parser = ClaudeProvider::new();
    let mut subagent_tracker = ClaudeSubagentTracker::default();
    let mut lines = BufReader::new(stdout).lines();
    let mut accumulated_response = String::new();
    let mut last_flushed_response: Option<String> = None;
    let mut last_tokens: Option<i64> = None;
    let mut stream_throttle = StreamThrottle::new(STREAM_THROTTLE);
    let mut allow_all_for_run = false;
    let mut cancelled = false;
    let mut saw_terminal = false;
    let mut emitted_init = false;
    let mut pending_error: Option<String> = None;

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
                let parsed_val = serde_json::from_str::<Value>(trimmed).ok();
                if let Some(ref val) = parsed_val {
                    if val.get("type").and_then(|v| v.as_str()) == Some("control_request") {
                        let request_id = val
                            .get("request_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let req_obj = val.get("request").cloned().unwrap_or(Value::Null);
                        let subtype = req_obj
                            .get("subtype")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if subtype == "can_use_tool" && !request_id.is_empty() {
                            let original_input = req_obj
                                .get("input")
                                .cloned()
                                .unwrap_or_else(|| json!({}));

                            let resp = if let Some((title, detail, questions)) =
                                parse_claude_ask_user_question(&req_obj)
                            {
                                let Some(decision) = await_live_question(
                                    &req,
                                    &approvals,
                                    &event_tx,
                                    &mut cancel_rx,
                                    "AskUserQuestion".to_string(),
                                    title,
                                    detail,
                                    questions.clone(),
                                )
                                .await
                                else {
                                    cancelled = true;
                                    break;
                                };
                                build_claude_question_response(
                                    &request_id,
                                    &original_input,
                                    &questions,
                                    &decision,
                                )
                            } else {
                                let (tool_name, kind, title, detail) =
                                    parse_claude_control_request(&req_obj);
                                let raw_cmd = original_input
                                    .get("command")
                                    .and_then(|v| v.as_str());
                                let desc = ToolDescriptor::normalize_with_input(
                                    &tool_name,
                                    None,
                                    None,
                                    Some(&original_input),
                                );
                                let Some(decision) = decide_tool_permission(
                                    &req,
                                    &approvals,
                                    &event_tx,
                                    &mut allow_all_for_run,
                                    &mut cancel_rx,
                                    desc,
                                    kind,
                                    title,
                                    detail,
                                    raw_cmd,
                                    Some(&original_input),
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
                                    if let Some(tid) = req_obj
                                        .get("tool_use_id")
                                        .and_then(|v| v.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        workers.record_tool_finished(&req.task_id, req.run_id, tid);
                                    }
                                }
                                build_claude_control_response(
                                    &request_id,
                                    &original_input,
                                    &decision,
                                )
                            };
                            if let Err(e) = write_json_line(&mut stdin, &resp).await {
                                logging::warn(
                                    "worker-claude",
                                    &format!("回写 control_response 失败: {}", e),
                                );
                                break;
                            }
                            continue;
                        }
                    }
                }

                if let Some(ref val) = parsed_val {
                    track_claude_active_tools(val, &workers, &req.task_id, req.run_id);
                }

                let (parent_subagent_key, subagent_reports) = parsed_val
                    .as_ref()
                    .map(|val| subagent_tracker.observe_stream_value(val))
                    .unwrap_or_else(|| (None, Vec::new()));

                for (subagent_key, report) in subagent_reports {
                    let _ = event_tx.send(WorkerEvent::Step {
                        task_id: req.task_id.clone(),
                        run_id: req.run_id,
                        step_index: None,
                        step_type: "subagent_report".to_string(),
                        summary_text: format!("子 Agent @{} 已回报结果", subagent_key),
                        raw_content: format!("[subagent_report:{}] {}", subagent_key, report),
                        total_tokens: last_tokens,
                    });
                }

                for evt in parser.parse_stream_line(trimmed) {
                    match evt {
                        NormalizedStreamEvent::Init { session_id, model } => {
                            if !emitted_init && !session_id.trim().is_empty() {
                                emitted_init = true;
                                let _ = event_tx.send(WorkerEvent::Init {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    conversation_id: session_id,
                                    model,
                                });
                            }
                        }
                        NormalizedStreamEvent::TextDelta { delta, is_final, .. } => {
                            if parent_subagent_key.is_some() {
                                continue;
                            }
                            if !delta.is_empty() {
                                accumulated_response.push_str(&delta);
                                stream_throttle.push(
                                    &req,
                                    &event_tx,
                                    &accumulated_response,
                                    is_final,
                                );
                            }
                        }
                        NormalizedStreamEvent::ToolUse {
                            step_index,
                            summary_text,
                            raw_content,
                            total_tokens,
                            ..
                        } => {
                            if total_tokens.is_some() {
                                last_tokens = total_tokens;
                            }
                            if parent_subagent_key.is_none() {
                                stream_throttle.clear();
                                flush_intermediate_agent_response(
                                    &req,
                                    &event_tx,
                                    &mut accumulated_response,
                                    &mut last_flushed_response,
                                    last_tokens,
                                );
                            }
                            let (attributed_summary, attributed_raw) =
                                if let Some(ref agent_key) = parent_subagent_key {
                                    (
                                        format!("@{} · {}", agent_key, summary_text),
                                        format!("[@{}] {}", agent_key, raw_content),
                                    )
                                } else {
                                    (summary_text, raw_content)
                                };
                            let _ = event_tx.send(WorkerEvent::Step {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                step_index,
                                step_type: "tool".to_string(),
                                summary_text: attributed_summary,
                                raw_content: attributed_raw,
                                total_tokens: last_tokens,
                            });
                        }
                        NormalizedStreamEvent::Step {
                            step_index,
                            step_type,
                            summary_text,
                            raw_content,
                            total_tokens,
                        } => {
                            if total_tokens.is_some() {
                                last_tokens = total_tokens;
                            }
                            let _ = event_tx.send(WorkerEvent::Step {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                step_index,
                                step_type,
                                summary_text,
                                raw_content,
                                total_tokens: last_tokens,
                            });
                        }
                        NormalizedStreamEvent::Result {
                            response,
                            total_tokens,
                            denied_actions,
                            session_id,
                        } => {
                            saw_terminal = true;
                            pending_error = None;
                            if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
                                if !emitted_init {
                                    emitted_init = true;
                                    let _ = event_tx.send(WorkerEvent::Init {
                                        task_id: req.task_id.clone(),
                                        run_id: req.run_id,
                                        conversation_id: sid,
                                        model: None,
                                    });
                                }
                            }
                            stream_throttle.clear();
                            let _ = event_tx.send(WorkerEvent::Stream {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                active: false,
                                text: String::new(),
                            });
                            let final_resp = if !response.trim().is_empty() {
                                response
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
                                total_tokens: total_tokens.or(last_tokens),
                                denied_actions,
                            });
                            break;
                        }
                        NormalizedStreamEvent::Error { message } => {
                            pending_error = Some(message);
                        }
                        NormalizedStreamEvent::Thinking { .. } => {}
                    }
                }
                if saw_terminal {
                    break;
                }
            }
        }
    }

    approvals.cancel_for_task(&req.task_id);
    drop(stdin);
    if cancelled {
        kill_process_group_async(pid).await;
        let _ = child.kill().await;
    }
    let status = child.wait().await;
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
        let msg = if let Some(err) = pending_error {
            err
        } else if !stderr_text.trim().is_empty() {
            format!("claude 异常退出: {}", truncate_hint(stderr_text.trim(), 300))
        } else {
            format!(
                "claude 异常退出 (code: {:?})",
                status.ok().and_then(|s| s.code())
            )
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
    use crate::worker::permission::PermissionMode;

    #[test]
    fn test_parse_claude_ask_user_question_edge_cases() {
        // Non-AskUserQuestion tool returns None
        let bash_req = json!({
            "tool_name": "Bash",
            "input": { "questions": [{ "question": "Proceed?" }] }
        });
        assert!(parse_claude_ask_user_question(&bash_req).is_none());

        // All blank questions return None
        let empty_q = json!({
            "tool_name": "AskUserQuestion",
            "input": { "questions": [{ "question": "   " }] }
        });
        assert!(parse_claude_ask_user_question(&empty_q).is_none());

        // Case-insensitive tool name, multi_select snake_case, blank option filtering, multiple questions
        let multi_req = json!({
            "tool_name": "askuserquestion",
            "input": {
                "questions": [
                    {
                        "header": "Runtime",
                        "question": "Select target runtimes",
                        "multi_select": true,
                        "options": [
                            { "label": "   ", "description": "skip empty" },
                            { "label": "macOS", "description": "Apple Silicon" },
                            { "label": "Linux", "description": "x86_64" }
                        ]
                    },
                    {
                        "question": "Confirm migration?"
                    }
                ]
            }
        });
        let (title, detail, questions) = parse_claude_ask_user_question(&multi_req).unwrap();
        assert_eq!(title, "Select target runtimes");
        assert_eq!(
            detail,
            "[Runtime] Select target runtimes\nConfirm migration?"
        );
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].id, "q0");
        assert!(questions[0].multi_select);
        assert!(questions[0].allow_other);
        assert_eq!(questions[0].options.len(), 2);
        assert_eq!(questions[0].options[0].label, "macOS");
        assert_eq!(questions[1].id, "q1");
        assert!(!questions[1].multi_select);
        assert!(questions[1].options.is_empty());
    }

    #[test]
    fn test_build_claude_question_response_variants() {
        let questions = vec![
            InteractionQuestion {
                id: "q0".into(),
                header: "Features".into(),
                question: "Which features?".into(),
                options: vec![],
                multi_select: true,
                allow_other: true,
                is_secret: false,
            },
            InteractionQuestion {
                id: "q1".into(),
                header: String::new(),
                question: "Optional note?".into(),
                options: vec![],
                multi_select: false,
                allow_other: true,
                is_secret: false,
            },
        ];

        // Answer with non-object original input falls back to {} and trims/joins values
        let mut ans = HashMap::new();
        ans.insert(
            "q0".to_string(),
            vec![" Auth ".into(), "   ".into(), "Billing".into()],
        );
        ans.insert("q1".to_string(), vec!["   ".into()]);
        let resp = build_claude_question_response(
            "req-ans",
            &Value::Null,
            &questions,
            &ApprovalDecision::Answer { answers: ans },
        );
        assert_eq!(resp["response"]["request_id"], "req-ans");
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["answers"]["Which features?"],
            "Auth, Billing"
        );
        assert!(resp["response"]["response"]["updatedInput"]["answers"]
            .get("Optional note?")
            .is_none());

        // AllowOnce preserves original input
        let orig = json!({ "questions": [{ "question": "Which features?" }] });
        let allow = build_claude_question_response(
            "req-allow",
            &orig,
            &questions,
            &ApprovalDecision::AllowOnce,
        );
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
        assert_eq!(allow["response"]["response"]["updatedInput"], orig);

        // Deny uses default reason when None, custom reason when Some
        let deny_default = build_claude_question_response(
            "req-deny",
            &orig,
            &questions,
            &ApprovalDecision::Deny { reason: None },
        );
        assert_eq!(deny_default["response"]["response"]["behavior"], "deny");
        assert_eq!(
            deny_default["response"]["response"]["message"],
            "用户取消了选项确认"
        );

        let deny_custom = build_claude_question_response(
            "req-deny2",
            &orig,
            &questions,
            &ApprovalDecision::Deny {
                reason: Some("稍后再选".into()),
            },
        );
        assert_eq!(deny_custom["response"]["response"]["message"], "稍后再选");
    }

    #[test]
    fn test_parse_and_build_claude_control_request_variants() {
        // File edit tool using `file_path`
        let edit_req = json!({
            "tool_name": "Edit",
            "input": { "file_path": "src/main.rs" }
        });
        let (tool, kind, title, detail) = parse_claude_control_request(&edit_req);
        assert_eq!(tool, "Edit");
        assert_eq!(kind, "file_edit");
        assert_eq!(title, "src/main.rs");
        assert_eq!(detail, "src/main.rs");

        // Generic MCP tool with description and JSON input
        let mcp_req = json!({
            "tool_name": "mcp__github__create_issue",
            "description": "创建 GitHub Issue",
            "input": { "title": "Bug report", "body": "Details" }
        });
        let (tool, kind, title, detail) = parse_claude_control_request(&mcp_req);
        assert_eq!(tool, "mcp__github__create_issue");
        assert_eq!(kind, "tool");
        assert_eq!(title, "创建 GitHub Issue");
        assert!(detail.contains("Bug report"));

        // Minimal request without input or description
        let minimal = json!({});
        let (tool, kind, title, detail) = parse_claude_control_request(&minimal);
        assert_eq!(tool, "Tool");
        assert_eq!(kind, "tool");
        assert!(!title.is_empty());
        assert_eq!(detail, title);

        // Default deny message
        let deny = build_claude_control_response(
            "req-c1",
            &json!({}),
            &ApprovalDecision::Deny { reason: None },
        );
        assert_eq!(deny["response"]["response"]["behavior"], "deny");
        assert_eq!(
            deny["response"]["response"]["message"],
            "用户拒绝了该操作权限"
        );
    }

    #[test]
    fn test_claude_subagent_tracker_tool_use_result_fallbacks_and_idempotency() {
        let mut tracker = ClaudeSubagentTracker::default();

        // Duplicate Agent id should keep subagent-1 instead of allocating subagent-2
        let spawn = json!({
            "type": "assistant",
            "message": {
                "content": [
                    { "type": "tool_use", "id": "tu_dup", "name": "Agent", "input": {} },
                    { "type": "tool_use", "id": "tu_dup", "name": "Agent", "input": {} },
                    { "type": "tool_use", "id": "tu_bash", "name": "Bash", "input": {} }
                ]
            }
        });
        tracker.observe_stream_value(&spawn);

        // Child assistant spawning nested Agent is ignored as top-level subagent
        let nested = json!({
            "type": "assistant",
            "parent_tool_use_id": "tu_dup",
            "message": {
                "content": [
                    { "type": "tool_use", "id": "tu_nested", "name": "Agent", "input": {} }
                ]
            }
        });
        let (parent, reports) = tracker.observe_stream_value(&nested);
        assert_eq!(parent.as_deref(), Some("subagent-1"));
        assert!(reports.is_empty());

        // Fallback to top-level `tool_use_result` when block.content is empty
        let res_from_tur = json!({
            "type": "user",
            "message": {
                "content": [
                    { "type": "tool_result", "tool_use_id": "tu_dup", "content": "" }
                ]
            },
            "tool_use_result": { "content": [{ "text": "Fallback report text" }] }
        });
        let (_, reports) = tracker.observe_stream_value(&res_from_tur);
        assert_eq!(
            reports,
            vec![("subagent-1".to_string(), "Fallback report text".to_string())]
        );
    }

    #[test]
    fn test_track_claude_active_tools_records_and_clears() {
        let workers = WorkerPool::new();
        let run_id = workers.start_new_run("t-tools".into(), oneshot::channel().0);

        let start_val = json!({
            "type": "assistant",
            "message": {
                "content": [
                    {
                        "type": "tool_use",
                        "id": "call-1",
                        "name": "Bash",
                        "input": { "command": "cargo test" }
                    }
                ]
            }
        });
        track_claude_active_tools(&start_val, &workers, "t-tools", run_id);
        let snap = workers.runtime_activity("t-tools").unwrap();
        assert_eq!(snap.active_tools.len(), 1);
        assert_eq!(snap.active_tools[0].call_id, "call-1");
        assert_eq!(snap.active_tools[0].tool_name, "Bash");
        assert_eq!(snap.active_tools[0].title, "cargo test");

        let end_val = json!({
            "type": "user",
            "message": {
                "content": [
                    { "type": "tool_result", "tool_use_id": "call-1", "content": "ok" }
                ]
            }
        });
        track_claude_active_tools(&end_val, &workers, "t-tools", run_id);
        let snap = workers.runtime_activity("t-tools").unwrap();
        assert!(snap.active_tools.is_empty());

        // Parallel tool_use blocks separated by input_json_delta / ping stream_events
        // must stay in the same wave without prematurely retiring the first tool.
        let p1 = json!({
            "type": "assistant",
            "message": {
                "content": [
                    { "type": "tool_use", "id": "par-1", "name": "Read", "input": { "file_path": "a.rs" } }
                ]
            }
        });
        let input_delta = json!({
            "type": "stream_event",
            "event": {
                "type": "content_block_delta",
                "delta": { "type": "input_json_delta", "partial_json": "{\"file_path\":\"b.rs\"}" }
            }
        });
        let ping_evt = json!({
            "type": "stream_event",
            "event": { "type": "ping" }
        });
        let p2 = json!({
            "type": "assistant",
            "message": {
                "content": [
                    { "type": "tool_use", "id": "par-2", "name": "Read", "input": { "file_path": "b.rs" } }
                ]
            }
        });
        track_claude_active_tools(&p1, &workers, "t-tools", run_id);
        track_claude_active_tools(&input_delta, &workers, "t-tools", run_id);
        track_claude_active_tools(&ping_evt, &workers, "t-tools", run_id);
        track_claude_active_tools(&p2, &workers, "t-tools", run_id);
        let snap_par = workers.runtime_activity("t-tools").unwrap();
        let par_ids: Vec<&str> = snap_par.active_tools.iter().map(|t| t.call_id.as_str()).collect();
        assert_eq!(par_ids, vec!["par-1", "par-2"]);

        // Once a new turn starts (`message_start` or `text_delta`), the next tool_use retires earlier unclosed tools.
        let next_turn = json!({
            "type": "stream_event",
            "event": { "type": "message_start" }
        });
        let p3 = json!({
            "type": "assistant",
            "message": {
                "content": [
                    { "type": "tool_use", "id": "next-3", "name": "Edit", "input": { "file_path": "c.rs" } }
                ]
            }
        });
        track_claude_active_tools(&next_turn, &workers, "t-tools", run_id);
        track_claude_active_tools(&p3, &workers, "t-tools", run_id);
        let snap_next = workers.runtime_activity("t-tools").unwrap();
        let next_ids: Vec<&str> = snap_next.active_tools.iter().map(|t| t.call_id.as_str()).collect();
        assert_eq!(next_ids, vec!["next-3"]);
    }

    #[tokio::test]
    async fn test_claude_worker_spawn_failure_emits_error() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-spawn-err".into(), oneshot::channel().0);

        let req = InteractiveWorkerRequest {
            task_id: "t-spawn-err".into(),
            run_id,
            project_name: "p".into(),
            task_title: "t".into(),
            provider_id: "claude".into(),
            binary_path: "/nonexistent/path/to/claude-missing-bin".into(),
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            prompt: "hello".into(),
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

        run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut error_msg = None;
        while let Ok(ev) = event_rx.try_recv() {
            if let WorkerEvent::Error { message, .. } = ev {
                error_msg = Some(message);
            }
        }
        assert!(
            error_msg
                .as_deref()
                .map(|m| m.contains("无法启动 claude 交互进程"))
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
    use std::path::PathBuf;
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
            task_title: "Claude Protocol Test".into(),
            provider_id: "claude".into(),
            binary_path: binary.to_string_lossy().to_string(),
            workdir: workdir.to_string_lossy().to_string(),
            prompt: "Run protocol checks".into(),
            mode,
            model: "sonnet@high".into(),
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
    async fn test_claude_streaming_subagent_attribution_active_tools_and_done() {
        let dir = TempDirGuard::new("claude-stream");
        let stdin_log = dir.path().join("stdin.jsonl");
        let env_log = dir.path().join("env.txt");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "${{CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS:-unset}}" > "{env_log}"
IFS= read -r first_line
printf '%s\n' "$first_line" >> "{stdin_log}"
printf '{{"type":"system","subtype":"init","session_id":"cc-sess-100","model":"claude-sonnet-4-6"}}\n'
printf '{{"type":"stream_event","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":"Inspecting repo "}}}}}}\n'
printf '{{"type":"stream_event","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":"before tool call."}}}}}}\n'
printf '{{"type":"assistant","message":{{"usage":{{"input_tokens":100,"output_tokens":20}},"content":[{{"type":"tool_use","id":"tu_read_1","name":"Read","input":{{"file_path":"Cargo.toml"}}}}]}}}}\n'
printf '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"tu_read_1","content":"ok"}}]}}}}\n'
printf '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"tu_sub_1","name":"Agent","input":{{"description":"Audit module"}}}}]}}}}\n'
printf '{{"type":"assistant","parent_tool_use_id":"tu_sub_1","message":{{"content":[{{"type":"text","text":"CHILD_TEXT_MUST_NOT_LEAK"}},{{"type":"tool_use","id":"tu_child_cmd","name":"Bash","input":{{"command":"cargo check"}}}}]}}}}\n'
printf '{{"type":"user","parent_tool_use_id":"tu_sub_1","message":{{"content":[{{"type":"tool_result","tool_use_id":"tu_child_cmd","content":"Finished dev profile"}}]}}}}\n'
printf '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"tu_sub_1","content":"Subagent audit clean."}}]}}}}\n'
printf '{{"type":"system","subtype":"api_retry","attempt":1,"max_retries":3,"error_status":529}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"result":"All checks passed.","session_id":"cc-sess-100","usage":{{"total_tokens":345}},"permission_denials":[{{"tool_name":"WebFetch"}}]}}\n'
exit 0
"#,
            env_log = env_log.display(),
            stdin_log = stdin_log.display(),
        );
        let stub = dir.write_executable("claude-stream.sh", &script);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-claude-stream".into(), oneshot::channel().0);

        let mut req = make_req(
            "t-claude-stream",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Turbo,
        );
        req.native_team = true;

        run_claude_interactive_worker(req, event_tx, Arc::clone(&workers), approvals, cancel_rx)
            .await;

        // Verify native_team env & initial user message sent on stdin
        assert_eq!(std::fs::read_to_string(&env_log).unwrap().trim(), "1");
        let sent_user: Value =
            serde_json::from_str(std::fs::read_to_string(&stdin_log).unwrap().trim()).unwrap();
        assert_eq!(sent_user["type"], "user");
        assert!(sent_user["message"]["content"]
            .as_str()
            .unwrap()
            .contains("原生多 Agent 协同模式已启用"));

        let mut init_evt = None;
        let mut steps: Vec<(String, String, String)> = Vec::new();
        let mut done_evt = None;
        let mut stream_texts = Vec::new();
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
                    denied_actions,
                    ..
                } => done_evt = Some((response, total_tokens, denied_actions)),
                other => panic!("unexpected event: {:?}", other),
            }
        }

        assert_eq!(
            init_evt,
            Some(("cc-sess-100".to_string(), Some("claude-sonnet-4-6".to_string())))
        );
        assert!(
            stream_texts
                .iter()
                .all(|(_, txt)| !txt.contains("CHILD_TEXT_MUST_NOT_LEAK")),
            "child subagent text must never leak into root stream"
        );
        assert!(
            matches!(stream_texts.last(), Some((false, t)) if t.is_empty()),
            "expected final Stream(active=false)"
        );

        // Intermediate prose flushed before tool_use
        assert!(steps.iter().any(|(ty, _, raw)| {
            ty == "agent_response" && raw == "Inspecting repo before tool call."
        }));
        // Child tool call attributed to @subagent-1
        assert!(steps.iter().any(|(ty, summary, raw)| {
            ty == "tool"
                && summary.starts_with("@subagent-1 · ")
                && raw.starts_with("[@subagent-1] ")
        }));
        // Subagent report emitted on tool_result
        assert!(steps.iter().any(|(ty, _, raw)| {
            ty == "subagent_report" && raw == "[subagent_report:subagent-1] Subagent audit clean."
        }));
        // System api_retry step forwarded
        assert!(steps.iter().any(|(ty, summary, _)| {
            ty == "api_retry" && summary.contains("HTTP 529")
        }));

        assert_eq!(
            done_evt,
            Some((
                "All checks passed.".to_string(),
                Some(345),
                vec!["WebFetch".to_string()]
            ))
        );
        // Completed tool calls were cleared from active_tools
        let snap = workers.runtime_activity("t-claude-stream").unwrap();
        assert!(snap.active_tools.is_empty());
    }

    #[tokio::test]
    async fn test_claude_result_empty_text_falls_back_to_flushed_response_and_late_init() {
        let dir = TempDirGuard::new("claude-fallback");
        let script = r#"#!/bin/sh
IFS= read -r _
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"Prepared release notes."}]}}\n'
printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Read","input":{"file_path":"README.md"}}]}}\n'
printf '{"type":"result","subtype":"success","is_error":false,"result":"","session_id":"late-sess-9"}\n'
exit 0
"#;
        let stub = dir.write_executable("claude-fallback.sh", script);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-claude-fb".into(), oneshot::channel().0);

        let req = make_req(
            "t-claude-fb",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Turbo,
        );
        run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx).await;

        let mut init_sid = None;
        let mut done_resp = None;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::Init {
                    conversation_id, ..
                } => init_sid = Some(conversation_id),
                WorkerEvent::Done { response, .. } => done_resp = Some(response),
                _ => {}
            }
        }
        assert_eq!(init_sid.as_deref(), Some("late-sess-9"));
        assert_eq!(done_resp.as_deref(), Some("Prepared release notes."));
    }

    #[tokio::test]
    async fn test_claude_permission_and_guardrail_callbacks_in_auto_mode() {
        let dir = TempDirGuard::new("claude-perm");
        let resp_log = dir.path().join("responses.jsonl");
        let script = format!(
            r#"#!/bin/sh
IFS= read -r _
# 1. ReadOnly tool -> auto-approved without prompting
printf '{{"type":"control_request","request_id":"req-ro","request":{{"subtype":"can_use_tool","tool_name":"Read","input":{{"file_path":"Cargo.toml"}}}}}}\n'
IFS= read -r r1
printf '%s\n' "$r1" >> "{resp_log}"
# 2. Safe shell command -> prompts user in Auto mode (AllowOnce)
printf '{{"type":"control_request","request_id":"req-bash","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"echo ok"}},"description":"print ok"}}}}\n'
IFS= read -r r2
printf '%s\n' "$r2" >> "{resp_log}"
# 3. Dangerous shell command -> guardrail blocks immediately without prompting
printf '{{"type":"control_request","request_id":"req-guard","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"rm -rf /"}}}}}}\n'
IFS= read -r r3
printf '%s\n' "$r3" >> "{resp_log}"
# 4. Write tool -> prompts user in Auto mode (Deny with custom reason)
printf '{{"type":"control_request","request_id":"req-write","request":{{"subtype":"can_use_tool","tool_name":"Write","input":{{"file_path":"secret.txt"}}}}}}\n'
IFS= read -r r4
printf '%s\n' "$r4" >> "{resp_log}"
printf '{{"type":"result","subtype":"success","is_error":false,"result":"Permission flow complete."}}\n'
exit 0
"#,
            resp_log = resp_log.display(),
        );
        let stub = dir.write_executable("claude-perm.sh", &script);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-claude-perm".into(), oneshot::channel().0);

        let req = make_req(
            "t-claude-perm",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Auto,
        );

        let approvals_bg = Arc::clone(&approvals);
        let resolver = tokio::spawn(async move {
            let mut handled = Vec::new();
            for _ in 0..200 {
                let pending = approvals_bg.list_pending();
                if let Some(item) = pending.first() {
                    handled.push((item.tool_name.clone(), item.kind.clone()));
                    let decision = if item.kind == "command" {
                        ApprovalDecision::AllowOnce
                    } else {
                        ApprovalDecision::Deny {
                            reason: Some("禁止写入该文件".into()),
                        }
                    };
                    let _ = approvals_bg.resolve(&item.approval_id, decision);
                    if handled.len() == 2 {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            handled
        });

        tokio::time::timeout(
            Duration::from_secs(5),
            run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx),
        )
        .await
        .expect("claude permission test timed out");

        let prompted = resolver.await.unwrap();
        assert_eq!(prompted.len(), 2, "only Bash and Write should prompt user");
        assert_eq!(prompted[0].1, "command");
        assert_eq!(prompted[1].1, "file_edit");

        // Verify all 4 control_response JSON lines written back to claude stdin
        let raw_lines = std::fs::read_to_string(&resp_log).unwrap();
        let responses: Vec<Value> = raw_lines
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(responses.len(), 4);

        assert_eq!(responses[0]["response"]["request_id"], "req-ro");
        assert_eq!(responses[0]["response"]["response"]["behavior"], "allow");

        assert_eq!(responses[1]["response"]["request_id"], "req-bash");
        assert_eq!(responses[1]["response"]["response"]["behavior"], "allow");
        assert_eq!(
            responses[1]["response"]["response"]["updatedInput"]["command"],
            "echo ok"
        );

        assert_eq!(responses[2]["response"]["request_id"], "req-guard");
        assert_eq!(responses[2]["response"]["response"]["behavior"], "deny");
        assert!(responses[2]["response"]["response"]["message"]
            .as_str()
            .unwrap()
            .contains("安全护栏拦截"));

        assert_eq!(responses[3]["response"]["request_id"], "req-write");
        assert_eq!(responses[3]["response"]["response"]["behavior"], "deny");
        assert_eq!(
            responses[3]["response"]["response"]["message"],
            "禁止写入该文件"
        );

        // Verify guardrail AuditLog + guardrail Step + Done were emitted
        let mut saw_guardrail_audit = false;
        let mut saw_guardrail_step = false;
        let mut saw_done = false;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::AuditLog {
                    decision, target, ..
                } if decision == "block" && target == "rm -rf /" => {
                    saw_guardrail_audit = true;
                }
                WorkerEvent::Step { step_type, .. } if step_type == "guardrail" => {
                    saw_guardrail_step = true;
                }
                WorkerEvent::Done { response, .. } if response == "Permission flow complete." => {
                    saw_done = true;
                }
                _ => {}
            }
        }
        assert!(saw_guardrail_audit);
        assert!(saw_guardrail_step);
        assert!(saw_done);
    }

    #[tokio::test]
    async fn test_claude_ask_user_question_prompts_even_in_turbo_mode() {
        let dir = TempDirGuard::new("claude-question");
        let resp_log = dir.path().join("q_resp.jsonl");
        let script = format!(
            r#"#!/bin/sh
IFS= read -r _
printf '{{"type":"control_request","request_id":"req-q1","request":{{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{{"questions":[{{"header":"DB","question":"Which database?","multiSelect":false,"options":[{{"label":"SQLite","description":"Local"}},{{"label":"Postgres","description":"Server"}}]}}]}}}}}}\n'
IFS= read -r qresp
printf '%s\n' "$qresp" >> "{resp_log}"
printf '{{"type":"result","subtype":"success","is_error":false,"result":"Configured SQLite."}}\n'
exit 0
"#,
            resp_log = resp_log.display(),
        );
        let stub = dir.write_executable("claude-question.sh", &script);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-claude-q".into(), oneshot::channel().0);

        // Even in Turbo mode, AskUserQuestion MUST prompt the user
        let req = make_req(
            "t-claude-q",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Turbo,
        );

        let approvals_bg = Arc::clone(&approvals);
        let resolver = tokio::spawn(async move {
            for _ in 0..200 {
                let pending = approvals_bg.list_pending();
                if let Some(item) = pending.first() {
                    assert_eq!(item.tool_name, "AskUserQuestion");
                    assert_eq!(item.questions.len(), 1);
                    let mut answers = HashMap::new();
                    answers.insert("q0".to_string(), vec!["SQLite".to_string()]);
                    let _ = approvals_bg
                        .resolve(&item.approval_id, ApprovalDecision::Answer { answers });
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        });

        tokio::time::timeout(
            Duration::from_secs(5),
            run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx),
        )
        .await
        .expect("claude question test timed out");

        assert!(resolver.await.unwrap(), "expected AskUserQuestion prompt");

        let resp: Value =
            serde_json::from_str(std::fs::read_to_string(&resp_log).unwrap().trim()).unwrap();
        assert_eq!(resp["response"]["request_id"], "req-q1");
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["answers"]["Which database?"],
            "SQLite"
        );

        let mut saw_done = false;
        let mut saw_resolved = false;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::ApprovalResolved { allowed: true, .. } => saw_resolved = true,
                WorkerEvent::Done { response, .. } if response == "Configured SQLite." => {
                    saw_done = true;
                }
                _ => {}
            }
        }
        assert!(saw_resolved);
        assert!(saw_done);
    }

    #[tokio::test]
    async fn test_claude_abnormal_exits_stderr_code_and_error_result() {
        // Case 1: non-zero exit with stderr output
        let dir = TempDirGuard::new("claude-exit");
        let stderr_stub = dir.write_executable(
            "claude-stderr.sh",
            "#!/bin/sh\nIFS= read -r _\necho 'fatal: auth token expired' >&2\nexit 2\n",
        );
        let (tx1, mut rx1) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (_c1, crx1) = oneshot::channel();
        let r1 = workers.start_new_run("t-cc-err1".into(), oneshot::channel().0);
        run_claude_interactive_worker(
            make_req("t-cc-err1", r1, &stderr_stub, dir.path(), PermissionMode::Turbo),
            tx1,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx1,
        )
        .await;
        let mut err1 = None;
        while let Ok(ev) = rx1.try_recv() {
            if let WorkerEvent::Error { message, .. } = ev {
                err1 = Some(message);
            }
        }
        assert!(
            err1.as_deref()
                .map(|m| m.contains("auth token expired"))
                .unwrap_or(false),
            "expected stderr in error, got: {:?}",
            err1
        );

        // Case 2: non-zero exit with empty stderr reports exit code
        let code_stub = dir.write_executable("claude-code.sh", "#!/bin/sh\nIFS= read -r _\nexit 42\n");
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let (_c2, crx2) = oneshot::channel();
        let r2 = workers.start_new_run("t-cc-err2".into(), oneshot::channel().0);
        run_claude_interactive_worker(
            make_req("t-cc-err2", r2, &code_stub, dir.path(), PermissionMode::Turbo),
            tx2,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx2,
        )
        .await;
        let mut err2 = None;
        while let Ok(ev) = rx2.try_recv() {
            if let WorkerEvent::Error { message, .. } = ev {
                err2 = Some(message);
            }
        }
        assert!(
            err2.as_deref()
                .map(|m| m.contains("42"))
                .unwrap_or(false),
            "expected exit code 42 in error, got: {:?}",
            err2
        );

        // Case 3: structured stream error (`result` with `is_error: true`) prioritized over generic exit
        let api_err_stub = dir.write_executable(
            "claude-api-err.sh",
            r#"#!/bin/sh
IFS= read -r _
printf '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"API rate limit exceeded"}\n'
exit 1
"#,
        );
        let (tx3, mut rx3) = mpsc::unbounded_channel();
        let (_c3, crx3) = oneshot::channel();
        let r3 = workers.start_new_run("t-cc-err3".into(), oneshot::channel().0);
        run_claude_interactive_worker(
            make_req("t-cc-err3", r3, &api_err_stub, dir.path(), PermissionMode::Turbo),
            tx3,
            Arc::clone(&workers),
            Arc::clone(&approvals),
            crx3,
        )
        .await;
        let mut err3 = None;
        while let Ok(ev) = rx3.try_recv() {
            if let WorkerEvent::Error { message, .. } = ev {
                err3 = Some(message);
            }
        }
        assert_eq!(err3.as_deref(), Some("API rate limit exceeded"));
    }

    #[tokio::test]
    async fn test_claude_cancel_while_waiting_on_approval_emits_stopped() {
        let dir = TempDirGuard::new("claude-cancel");
        let stub = dir.write_executable(
            "claude-wait-approval.sh",
            r#"#!/bin/sh
IFS= read -r _
printf '{"type":"control_request","request_id":"req-block","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"foo.rs"}}}\n'
sleep 30
"#,
        );

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("t-claude-cancel".into(), oneshot::channel().0);

        let req = make_req(
            "t-claude-cancel",
            run_id,
            &stub,
            dir.path(),
            PermissionMode::Auto,
        );

        let approvals_wait = Arc::clone(&approvals);
        let handle = tokio::spawn(async move {
            run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx).await;
        });

        // Wait until the approval is actually registered, then cancel
        let mut saw_pending = false;
        for _ in 0..200 {
            if !approvals_wait.list_pending().is_empty() {
                saw_pending = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(saw_pending, "expected pending approval before cancelling");
        let _ = cancel_tx.send(());

        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("claude worker should cancel promptly")
            .unwrap();

        let mut saw_resolved_denied = false;
        let mut saw_stopped = false;
        let mut saw_error = false;
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                WorkerEvent::ApprovalResolved { allowed: false, .. } => saw_resolved_denied = true,
                WorkerEvent::Stopped { task_id, .. } if task_id == "t-claude-cancel" => {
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

    #[cfg(unix)]
    #[tokio::test]
    async fn test_claude_passes_add_dir_for_worktree_cargo_target_dir() {
        let dir = std::env::temp_dir().join(format!(
            "baton-claude-cargo-adddir-{}",
            uuid::Uuid::new_v4()
        ));
        let cargo_target = dir.join("shared-cargo-target");
        std::fs::create_dir_all(&cargo_target).unwrap();
        let args_log = dir.join("args.log");
        let stub = dir.join("fake-claude-adddir.sh");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args_log}"
printf '{{"type":"system","subtype":"init","session_id":"claude-adddir-sess"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"claude-adddir-sess"}}\n'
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
        let run_id = workers.start_new_run("t-claude-adddir".into(), oneshot::channel().0);

        let cargo_target_str = cargo_target.to_string_lossy().to_string();
        let mut req = make_req("t-claude-adddir", run_id, &stub, &dir, PermissionMode::Auto);
        req.extra_env
            .insert("CARGO_TARGET_DIR".to_string(), cargo_target_str.clone());

        run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx).await;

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
            "claude worker must pass --add-dir for CARGO_TARGET_DIR, got args: {:?}",
            launched_args
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ============================================================================
// 3. Codex app-server Bidirectional Interactive Runner
// ============================================================================

