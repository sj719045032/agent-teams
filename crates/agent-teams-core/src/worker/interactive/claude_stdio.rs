//! Claude Code (`claude -p --input-format stream-json --output-format stream-json`)
//! interactive bidirectional worker runner.

use super::{
    await_live_question, decide_tool_permission, flush_intermediate_agent_response,
    prompt_starts_with_native_team_slash, write_json_line, InteractiveWorkerRequest,
    StreamThrottle, STREAM_THROTTLE,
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
        ApprovalDecision::AllowOnce
        | ApprovalDecision::AllowTask
        | ApprovalDecision::UpgradeInPlace
        | ApprovalDecision::UpgradeWorktree => json!({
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

/// Parses Codex `app-server` `item/tool/requestUserInput` (`ToolRequestUserInputParams`).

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
        | ApprovalDecision::UpgradeInPlace
        | ApprovalDecision::UpgradeWorktree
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

/// Extracts `(tool_name, kind, title, detail)` from Codex `app-server` approval server requests.

fn track_claude_active_tools(
    val: &Value,
    workers: &WorkerPool,
    task_id: &str,
    run_id: u64,
) {
    let Some(blocks) = val
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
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
                workers.record_tool_started(task_id, run_id, id, name, title, now_ms);
            }
            Some("tool_result") => {
                if let Some(id) = block.get("tool_use_id").and_then(|v| v.as_str()) {
                    workers.record_tool_finished(task_id, run_id, id);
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
    let claude_perm_mode = PermissionPolicy::claude_interactive_permission_mode(req.mode);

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
    if let Some(ref sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--resume".to_string());
        args.push((*sid).to_string());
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

    let mut cmd = Command::new(&req.binary_path);
    cmd.current_dir(&req.workdir)
        .args(&args)
        .envs(default_provider_env())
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
                                )
                                .await
                                else {
                                    cancelled = true;
                                    break;
                                };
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

// ============================================================================
// 3. Codex app-server Bidirectional Interactive Runner
// ============================================================================

