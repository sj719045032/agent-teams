//! Interactive bidirectional CLI runners with real-time permission approval.
//!
//! Used whenever a worker runs in a non-Turbo permission mode (`accept-edits`,
//! `auto`, `plan`) so tool/command/file-edit permission prompts pause in real time,
//! surface to the UI via `ApprovalBroker`, and resume immediately upon user decision.
//!
//! Supported native protocols:
//! - `agy`: `agy acp` JSON-RPC 2.0 (`session/request_permission`)
//! - `claude`: `claude -p --input-format stream-json --output-format stream-json --permission-prompt-tool stdio` (`control_request` / `control_response`)
//! - `codex`: `codex app-server --stdio` JSON-RPC 2.0 (`item/*/requestApproval`)

use crate::attachments;
use crate::logging;
use crate::worker::approval::{
    ApprovalBroker, ApprovalDecision, InteractionQuestion, QuestionOption,
};
use crate::worker::claude_provider::ClaudeProvider;
use crate::worker::permission::{PermissionMode, PermissionPolicy};
use crate::worker::provider::{
    append_image_attachment_instructions, default_provider_env, localize_tool_label,
    split_model_and_effort, truncate_hint, AgentCliKind, AgentCliProvider, NormalizedStreamEvent,
};
use crate::worker::{enriched_path_env, kill_process_group, WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

const STREAM_THROTTLE: Duration = Duration::from_millis(90);
const RPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct InteractiveWorkerRequest {
    pub task_id: String,
    pub run_id: u64,
    pub project_name: String,
    pub task_title: String,
    pub provider_id: String,
    pub binary_path: String,
    pub workdir: String,
    pub prompt: String,
    pub mode: PermissionMode,
    pub model: String,
    pub session_id: Option<String>,
    pub attachment_paths: Vec<String>,
    pub extra_dirs: Vec<String>,
    /// Optional isolated HTTP MCP endpoint for team board collaboration (`/mcp/team/...`).
    pub mcp_url: Option<String>,
    /// Enable the target CLI's native multi-agent / swarm orchestration.
    pub native_team: bool,
}

/// Returns true for our own strictly-scoped internal team collaboration MCP tools
/// (`agent-teams-board`: `team_roster`, `team_read`, `team_post`). These tools are
/// read/board-only and have zero filesystem or shell access, so they should always
/// auto-approve even in `plan` / `accept-edits` modes to keep team handoffs seamless.
pub(crate) fn is_internal_team_board_tool(tool_name: &str, title_or_detail: &str) -> bool {
    let tn = tool_name.to_ascii_lowercase();
    if tn.contains("agent-teams-board")
        || tn.contains("agent_teams_board")
        || matches!(tn.as_str(), "team_roster" | "team_read" | "team_post")
    {
        return true;
    }
    if tn == "call_mcp_tool" {
        let d = title_or_detail.to_ascii_lowercase();
        if d.contains("agent-teams-board")
            || d.contains("team_roster")
            || d.contains("team_read")
            || d.contains("team_post")
        {
            return true;
        }
    }
    false
}

/// Detects whether a prompt explicitly invokes a native slash orchestration command.
pub(crate) fn prompt_starts_with_native_team_slash(prompt: &str) -> bool {
    let trimmed = prompt.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("/swarm ")
        || lower == "/swarm"
        || lower.starts_with("/dev-swarm ")
        || lower == "/dev-swarm"
        || lower.starts_with("/teamwork ")
        || lower == "/teamwork"
        || lower.starts_with("/boost ")
        || lower == "/boost"
        || lower.starts_with("/batch ")
        || lower == "/batch"
        || lower.starts_with("/feature-dev")
}

/// Prepares the prompt for `agy acp`: if `native_team` is enabled and no explicit `/`
/// command is already at position 0, prepends `/swarm ` so `agy acp` engages its native Swarm.
pub(crate) fn prepare_agy_acp_prompt(prompt: &str, native_team: bool) -> String {
    let trimmed = prompt.trim_start();
    if native_team && !trimmed.starts_with('/') {
        format!("/swarm {}", trimmed)
    } else {
        prompt.to_string()
    }
}

/// Dispatches an interactive worker run to the appropriate CLI protocol adapter.
pub async fn run_interactive_worker(
    req: InteractiveWorkerRequest,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    cancel_rx: oneshot::Receiver<()>,
) {
    let kind = AgentCliKind::from_id(&req.provider_id);
    match kind {
        AgentCliKind::Agy => {
            run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;
        }
        AgentCliKind::ClaudeCode => {
            run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx).await;
        }
        AgentCliKind::Codex => {
            run_codex_app_server_worker(req, event_tx, workers, approvals, cancel_rx).await;
        }
        AgentCliKind::Custom(_) => {
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: req.task_id,
                run_id: req.run_id,
                message: format!("引擎 {} 暂不支持实时双向权限审批协议", req.provider_id),
            });
        }
    }
}

async fn write_json_line(stdin: &mut ChildStdin, payload: &Value) -> Result<()> {
    let mut line = serde_json::to_string(payload)?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

/// Coordinates a live approval request through `ApprovalBroker` while listening for task cancellation.
/// Returns `None` if the task was cancelled while waiting for approval.
async fn await_live_approval(
    req: &InteractiveWorkerRequest,
    approvals: &Arc<ApprovalBroker>,
    event_tx: &mpsc::UnboundedSender<WorkerEvent>,
    allow_all_for_run: &mut bool,
    cancel_rx: &mut oneshot::Receiver<()>,
    tool_name: String,
    kind: String,
    title: String,
    detail: String,
) -> Option<ApprovalDecision> {
    if *allow_all_for_run {
        return Some(ApprovalDecision::AllowTask);
    }

    let (pending, decision_rx) = approvals.register(
        req.task_id.clone(),
        req.project_name.clone(),
        req.task_title.clone(),
        req.provider_id.clone(),
        tool_name,
        kind,
        title.clone(),
        detail,
    );
    let approval_id = pending.approval_id.clone();

    let _ = event_tx.send(WorkerEvent::ApprovalRequested {
        run_id: req.run_id,
        approval: pending,
    });

    tokio::select! {
        _ = &mut *cancel_rx => {
            approvals.cancel_for_task(&req.task_id);
            None
        }
        res = decision_rx => {
            let decision = res.unwrap_or(ApprovalDecision::Deny {
                reason: Some("审批通道已关闭".to_string()),
            });
            if decision.is_allow_task() {
                *allow_all_for_run = true;
            }
            let _ = event_tx.send(WorkerEvent::ApprovalResolved {
                task_id: req.task_id.clone(),
                run_id: req.run_id,
                approval_id,
                allowed: decision.is_allowed(),
                allow_task: decision.is_allow_task(),
                title,
            });
            Some(decision)
        }
    }
}

/// Coordinates a live structured user question through `ApprovalBroker`.
/// Unlike permission approvals, questions are NEVER auto-skipped by `AllowTask` or `Turbo` mode.
async fn await_live_question(
    req: &InteractiveWorkerRequest,
    approvals: &Arc<ApprovalBroker>,
    event_tx: &mpsc::UnboundedSender<WorkerEvent>,
    cancel_rx: &mut oneshot::Receiver<()>,
    tool_name: String,
    title: String,
    detail: String,
    questions: Vec<InteractionQuestion>,
) -> Option<ApprovalDecision> {
    let (pending, decision_rx) = approvals.register_question(
        req.task_id.clone(),
        req.project_name.clone(),
        req.task_title.clone(),
        req.provider_id.clone(),
        tool_name,
        title.clone(),
        detail,
        questions,
    );
    let approval_id = pending.approval_id.clone();

    let _ = event_tx.send(WorkerEvent::ApprovalRequested {
        run_id: req.run_id,
        approval: pending,
    });

    tokio::select! {
        _ = &mut *cancel_rx => {
            approvals.cancel_for_task(&req.task_id);
            None
        }
        res = decision_rx => {
            let decision = res.unwrap_or(ApprovalDecision::Deny {
                reason: Some("交互通道已关闭".to_string()),
            });
            let _ = event_tx.send(WorkerEvent::ApprovalResolved {
                task_id: req.task_id.clone(),
                run_id: req.run_id,
                approval_id,
                allowed: decision.is_allowed(),
                allow_task: false,
                title,
            });
            Some(decision)
        }
    }
}

/// Extracts `(kind, title, detail)` from an ACP `session/request_permission` `toolCall` object.
pub(crate) fn parse_acp_permission_request(params: &Value) -> (String, String, String, String) {
    let tc = params.get("toolCall").unwrap_or(params);
    let tool_name = tc
        .get("name")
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
    let cmd_str = input
        .and_then(|i| {
            i.get("CommandLine")
                .or_else(|| i.get("command"))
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
    } else if !cmd_str.is_empty() {
        truncate_hint(cmd_str, 96)
    } else if !path_str.is_empty() {
        truncate_hint(path_str, 96)
    } else {
        localize_tool_label(&tool_name).to_string()
    };

    let detail = if !cmd_str.is_empty() {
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

    (tool_name, kind, title, detail)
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

    let (_, _, title, detail) = parse_acp_permission_request(params);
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

/// Parses Claude Code `AskUserQuestion` inside a `can_use_tool` `control_request`.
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

/// Parses Codex `app-server` `item/tool/requestUserInput` (`ToolRequestUserInputParams`).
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

/// Extracts `(tool_name, kind, title, detail)` from Codex `app-server` approval server requests.
pub(crate) fn parse_codex_approval_request(
    method: &str,
    params: &Value,
) -> (String, String, String, String) {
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
            let mut detail = cmd;
            if !cwd.is_empty() {
                detail = format!("{} (cwd: {})", detail, cwd);
            }
            if !reason.is_empty() {
                detail = format!("{}\n{}", detail, reason);
            }
            (
                "command_execution".to_string(),
                "command".to_string(),
                title,
                detail,
            )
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
            (
                "file_change".to_string(),
                "file_edit".to_string(),
                title,
                detail,
            )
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
            (
                method.to_string(),
                "permissions".to_string(),
                title,
                detail,
            )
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

async fn run_agy_acp_worker(
    req: InteractiveWorkerRequest,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let mut cmd = Command::new(&req.binary_path);
    cmd.current_dir(&req.workdir)
        .env("PATH", enriched_path_env())
        .arg("acp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if req.mode == PermissionMode::Turbo {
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
            kill_process_group(pid);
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
            kill_process_group(pid);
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

    // Helper closure for simple handshake RPCs
    async fn acp_rpc(
        stdin: &mut ChildStdin,
        lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        next_id: &mut u64,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let id = *next_id;
        *next_id += 1;
        write_json_line(
            stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )
        .await?;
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
        tokio::time::timeout(RPC_HANDSHAKE_TIMEOUT, fut)
            .await
            .map_err(|_| anyhow!("ACP {} 响应超时", method))?
    }

    // 1. initialize
    if let Err(e) = acp_rpc(
        &mut stdin,
        &mut lines,
        &mut next_id,
        "initialize",
        json!({ "protocolVersion": 1, "clientCapabilities": {} }),
    )
    .await
    {
        kill_process_group(pid);
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: e.to_string(),
        });
        return;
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
        if acp_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            "session/load",
            json!({ "sessionId": saved_sid, "cwd": req.workdir, "mcpServers": acp_mcp_servers }),
        )
        .await
        .is_ok()
        {
            session_id = (*saved_sid).to_string();
        }
    }
    if session_id.is_empty() {
        match acp_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            "session/new",
            json!({ "cwd": req.workdir, "mcpServers": acp_mcp_servers }),
        )
        .await
        {
            Ok(res) => {
                if let Some(sid) = res.get("sessionId").and_then(|v| v.as_str()) {
                    session_id = sid.to_string();
                } else {
                    kill_process_group(pid);
                    let _ = event_tx.send(WorkerEvent::Error {
                        task_id: req.task_id,
                        run_id: req.run_id,
                        message: "agy acp session/new 未返回 sessionId".into(),
                    });
                    return;
                }
            }
            Err(e) => {
                kill_process_group(pid);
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
    let mode_id = PermissionPolicy::agy_acp_mode_id(req.mode);
    let _ = acp_rpc(
        &mut stdin,
        &mut lines,
        &mut next_id,
        "session/set_mode",
        json!({ "sessionId": session_id, "modeId": mode_id }),
    )
    .await;

    let resolved_model = resolve_agy_acp_worker_model(&req.model);
    if !resolved_model.is_empty() {
        let _ = acp_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            "session/set_model",
            json!({ "sessionId": session_id, "modelId": resolved_model }),
        )
        .await;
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
    if let Err(e) = write_json_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": prompt_rpc_id,
            "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": [{ "type": "text", "text": effective_prompt }]
            }
        }),
    )
    .await
    {
        kill_process_group(pid);
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: format!("发送 agy acp prompt 失败: {}", e),
        });
        return;
    }

    let mut accumulated_response = String::new();
    let mut last_tokens: Option<i64> = None;
    let mut last_stream_emit = Instant::now() - STREAM_THROTTLE;
    let mut allow_all_for_run = false;
    let mut cancelled = false;
    let mut emitted_terminal = false;
    let mut reported_tools: HashSet<String> = HashSet::new();
    let mut handled_question_calls: HashSet<String> = HashSet::new();

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                cancelled = true;
                break;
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
                        let response = if accumulated_response.trim().is_empty() {
                            "任务已执行结束。".to_string()
                        } else {
                            accumulated_response.clone()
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
                    } else if !req.mode.uses_interactive_approval(false) {
                        ApprovalDecision::AllowOnce
                    } else {
                        let (tool_name, kind, title, detail) =
                            parse_acp_permission_request(&params);
                        if is_internal_team_board_tool(&tool_name, &format!("{} {}", title, detail))
                        {
                            ApprovalDecision::AllowOnce
                        } else {
                            let Some(d) = await_live_approval(
                                &req,
                                &approvals,
                                &event_tx,
                                &mut allow_all_for_run,
                                &mut cancel_rx,
                                tool_name,
                                kind,
                                title,
                                detail,
                            )
                            .await
                            else {
                                cancelled = true;
                                break;
                            };
                            d
                        }
                    };

                    let option_id = pick_acp_option_id(&params, &decision);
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
                        "agent_message_chunk" => {
                            let text = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !text.is_empty() {
                                accumulated_response.push_str(text);
                                if last_stream_emit.elapsed() >= STREAM_THROTTLE {
                                    last_stream_emit = Instant::now();
                                    let _ = event_tx.send(WorkerEvent::Stream {
                                        task_id: req.task_id.clone(),
                                        run_id: req.run_id,
                                        active: true,
                                        text: accumulated_response.clone(),
                                    });
                                }
                            }
                        }
                        "tool_call" | "tool_call_update" => {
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
                            }
                            let is_terminal = matches!(
                                status,
                                "completed" | "done" | "success" | "failed" | "error"
                            );
                            let dedup_key = format!("{}:{}", call_id, status);
                            if (kind == "tool_call" || is_terminal)
                                && reported_tools.insert(dedup_key)
                            {
                                let effective_tool = if name == "call_mcp_tool" {
                                    if title.contains("team_post") {
                                        "team_post"
                                    } else if title.contains("team_read") {
                                        "team_read"
                                    } else if title.contains("team_roster") {
                                        "team_roster"
                                    } else {
                                        name
                                    }
                                } else {
                                    name
                                };
                                let label = localize_tool_label(effective_tool);
                                let summary = if effective_tool != name {
                                    if matches!(status, "failed" | "error") {
                                        format!("⚠ {} 失败", label)
                                    } else {
                                        label.to_string()
                                    }
                                } else if title.is_empty() {
                                    format!("{} ({})", label, status)
                                } else if matches!(status, "failed" | "error") {
                                    format!("⚠ {} 失败: {}", label, truncate_hint(title, 64))
                                } else {
                                    format!("{}: {}", label, truncate_hint(title, 64))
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
    kill_process_group(pid);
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

// ============================================================================
// 2. Claude Code Bidirectional stream-json Interactive Runner
// ============================================================================

async fn run_claude_interactive_worker(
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
    if let Some(url) = req
        .mcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let cfg = json!({
            "mcpServers": {
                "agent-teams-board": {
                    "type": "http",
                    "url": url
                }
            }
        });
        if let Ok(cfg_str) = serde_json::to_string(&cfg) {
            args.push("--mcp-config".to_string());
            args.push(cfg_str);
        }
    }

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
            kill_process_group(pid);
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
            kill_process_group(pid);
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
        kill_process_group(pid);
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: format!("发送 claude user 消息失败: {}", e),
        });
        return;
    }

    let parser = ClaudeProvider::new();
    let mut lines = BufReader::new(stdout).lines();
    let mut accumulated_response = String::new();
    let mut last_tokens: Option<i64> = None;
    let mut last_stream_emit = Instant::now() - STREAM_THROTTLE;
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
            line_res = lines.next_line() => {
                let Ok(Some(line)) = line_res else {
                    break;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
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
                                let decision = if !req.mode.uses_interactive_approval(false) {
                                    ApprovalDecision::AllowOnce
                                } else {
                                    let (tool_name, kind, title, detail) =
                                        parse_claude_control_request(&req_obj);
                                    if is_internal_team_board_tool(
                                        &tool_name,
                                        &format!("{} {}", title, detail),
                                    ) {
                                        ApprovalDecision::AllowOnce
                                    } else {
                                        let Some(d) = await_live_approval(
                                            &req,
                                            &approvals,
                                            &event_tx,
                                            &mut allow_all_for_run,
                                            &mut cancel_rx,
                                            tool_name,
                                            kind,
                                            title,
                                            detail,
                                        )
                                        .await
                                        else {
                                            cancelled = true;
                                            break;
                                        };
                                        d
                                    }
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
                            if !delta.is_empty() {
                                accumulated_response.push_str(&delta);
                                if is_final || last_stream_emit.elapsed() >= STREAM_THROTTLE {
                                    last_stream_emit = Instant::now();
                                    let _ = event_tx.send(WorkerEvent::Stream {
                                        task_id: req.task_id.clone(),
                                        run_id: req.run_id,
                                        active: true,
                                        text: accumulated_response.clone(),
                                    });
                                }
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
                            let _ = event_tx.send(WorkerEvent::Step {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                step_index,
                                step_type: "tool".to_string(),
                                summary_text,
                                raw_content,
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
                            let _ = event_tx.send(WorkerEvent::Stream {
                                task_id: req.task_id.clone(),
                                run_id: req.run_id,
                                active: false,
                                text: String::new(),
                            });
                            let final_resp = if response.trim().is_empty() {
                                if accumulated_response.trim().is_empty() {
                                    "任务已执行结束。".to_string()
                                } else {
                                    accumulated_response.clone()
                                }
                            } else {
                                response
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
        kill_process_group(pid);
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

async fn run_codex_app_server_worker(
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
    if let Some(url) = req
        .mcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(toml_str) = serde_json::to_string(url) {
            cmd.arg("-c")
                .arg(format!("mcp_servers.agent_teams_board.url={}", toml_str));
        }
    }
    cmd.args(["app-server", "--stdio"])
        .envs(default_provider_env())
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
            kill_process_group(pid);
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
            kill_process_group(pid);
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

    async fn codex_rpc(
        stdin: &mut ChildStdin,
        lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        next_id: &mut u64,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let id = *next_id;
        *next_id += 1;
        write_json_line(
            stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )
        .await?;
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
        tokio::time::timeout(RPC_HANDSHAKE_TIMEOUT, fut)
            .await
            .map_err(|_| anyhow!("codex {} 响应超时", method))?
    }

    // 1. initialize
    if let Err(e) = codex_rpc(
        &mut stdin,
        &mut lines,
        &mut next_id,
        "initialize",
        json!({ "clientInfo": { "name": "agent-teams", "version": "0.2.0" } }),
    )
    .await
    {
        kill_process_group(pid);
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: e.to_string(),
        });
        return;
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
        if let Ok(res) = codex_rpc(
            &mut stdin,
            &mut lines,
            &mut next_id,
            "thread/resume",
            resume_params,
        )
        .await
        {
            thread_id = res
                .get("thread")
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or(saved_tid)
                .to_string();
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
            "thread/start",
            start_params,
        )
        .await
        {
            Ok(res) => {
                if let Some(tid) = res
                    .get("thread")
                    .and_then(|t| t.get("id"))
                    .or_else(|| res.get("threadId"))
                    .and_then(|v| v.as_str())
                {
                    thread_id = tid.to_string();
                } else {
                    kill_process_group(pid);
                    let _ = event_tx.send(WorkerEvent::Error {
                        task_id: req.task_id,
                        run_id: req.run_id,
                        message: "codex thread/start 未返回 threadId".into(),
                    });
                    return;
                }
            }
            Err(e) => {
                kill_process_group(pid);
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
    if let Err(e) = codex_rpc(&mut stdin, &mut lines, &mut next_id, "turn/start", turn_params).await {
        kill_process_group(pid);
        let _ = event_tx.send(WorkerEvent::Error {
            task_id: req.task_id,
            run_id: req.run_id,
            message: e.to_string(),
        });
        return;
    }

    let mut accumulated_response = String::new();
    let mut last_tokens: Option<i64> = None;
    let mut last_stream_emit = Instant::now() - STREAM_THROTTLE;
    let mut allow_all_for_run = false;
    let mut cancelled = false;
    let mut saw_terminal = false;

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                cancelled = true;
                break;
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

                    let is_approval = matches!(
                        method,
                        "item/commandExecution/requestApproval"
                            | "item/fileChange/requestApproval"
                            | "item/permissions/requestApproval"
                            | "applyPatchApproval"
                            | "execCommandApproval"
                    );
                    if is_approval {
                        let decision = if !req.mode.uses_interactive_approval(false) {
                            ApprovalDecision::AllowOnce
                        } else {
                            let (tool_name, kind, title, detail) =
                                parse_codex_approval_request(method, &params);
                            if is_internal_team_board_tool(
                                &tool_name,
                                &format!("{} {}", title, detail),
                            ) {
                                ApprovalDecision::AllowOnce
                            } else {
                                let Some(d) = await_live_approval(
                                    &req,
                                    &approvals,
                                    &event_tx,
                                    &mut allow_all_for_run,
                                    &mut cancel_rx,
                                    tool_name,
                                    kind,
                                    title,
                                    detail,
                                )
                                .await
                                else {
                                    cancelled = true;
                                    break;
                                };
                                d
                            }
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
                match method {
                    "item/agentMessage/delta" => {
                        let delta = params.get("delta").and_then(|v| v.as_str()).unwrap_or("");
                        if !delta.is_empty() {
                            accumulated_response.push_str(delta);
                            if last_stream_emit.elapsed() >= STREAM_THROTTLE {
                                last_stream_emit = Instant::now();
                                let _ = event_tx.send(WorkerEvent::Stream {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    active: true,
                                    text: accumulated_response.clone(),
                                });
                            }
                        }
                    }
                    "item/started" | "item/completed" => {
                        let Some(item) = params.get("item") else {
                            continue;
                        };
                        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        match item_type {
                            "agentMessage" | "agent_message" => {
                                if method == "item/completed" {
                                    if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
                                        if accumulated_response.trim().is_empty() {
                                            accumulated_response = txt.to_string();
                                        }
                                    }
                                }
                            }
                            "commandExecution" | "command_execution" => {
                                let cmd_str = item
                                    .get("command")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let status = item
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(if method == "item/completed" { "completed" } else { "running" });
                                let is_err = status == "failed" || status == "declined";
                                let summary = if cmd_str.is_empty() {
                                    format!("执行命令 ({})", status)
                                } else if is_err {
                                    format!("⚠ 执行命令 失败: {}", truncate_hint(cmd_str, 64))
                                } else {
                                    format!("执行命令: {}", truncate_hint(cmd_str, 64))
                                };
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content: format!("[tool:command_execution {}] {}", status, cmd_str),
                                    total_tokens: last_tokens,
                                });
                            }
                            "fileChange" | "file_change" => {
                                let status = item
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(if method == "item/completed" { "completed" } else { "running" });
                                let summary = format!("修改代码 ({})", status);
                                let _ = event_tx.send(WorkerEvent::Step {
                                    task_id: req.task_id.clone(),
                                    run_id: req.run_id,
                                    step_index: None,
                                    step_type: "tool".to_string(),
                                    summary_text: summary,
                                    raw_content: format!("[tool:file_change {}]", status),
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
                        saw_terminal = true;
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
                            let final_resp = if accumulated_response.trim().is_empty() {
                                "任务已执行结束。".to_string()
                            } else {
                                accumulated_response.clone()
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
    kill_process_group(pid);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_acp_permission_parsing_and_option_selection() {
        let params = json!({
            "sessionId": "s1",
            "toolCall": {
                "name": "run_command",
                "kind": "execute",
                "title": "echo hello_acp_probe",
                "rawInput": { "CommandLine": "echo hello_acp_probe" }
            },
            "options": [
                { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
                { "optionId": "deny", "name": "Deny", "kind": "reject_once" }
            ]
        });

        let (tool, kind, title, detail) = parse_acp_permission_request(&params);
        assert_eq!(tool, "run_command");
        assert_eq!(kind, "command");
        assert_eq!(title, "echo hello_acp_probe");
        assert_eq!(detail, "echo hello_acp_probe");
        assert_eq!(pick_acp_option_id(&params, &ApprovalDecision::AllowOnce), "allow");
        assert_eq!(pick_acp_option_id(&params, &ApprovalDecision::AllowTask), "allow");
        assert_eq!(
            pick_acp_option_id(&params, &ApprovalDecision::Deny { reason: None }),
            "deny"
        );
    }

    #[test]
    fn test_claude_control_request_and_response() {
        let req_obj = json!({
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "input": { "command": "rm -rf build/", "description": "清理构建目录" },
            "description": "清理构建目录"
        });
        let (tool, kind, title, detail) = parse_claude_control_request(&req_obj);
        assert_eq!(tool, "Bash");
        assert_eq!(kind, "command");
        assert_eq!(title, "rm -rf build/");
        assert!(detail.contains("rm -rf build/"));

        let allow_resp = build_claude_control_response(
            "req-1",
            &req_obj["input"],
            &ApprovalDecision::AllowOnce,
        );
        assert_eq!(allow_resp["type"], "control_response");
        assert_eq!(allow_resp["response"]["request_id"], "req-1");
        assert_eq!(allow_resp["response"]["response"]["behavior"], "allow");
        assert_eq!(
            allow_resp["response"]["response"]["updatedInput"]["command"],
            "rm -rf build/"
        );

        let deny_resp = build_claude_control_response(
            "req-1",
            &req_obj["input"],
            &ApprovalDecision::Deny {
                reason: Some("不要删".into()),
            },
        );
        assert_eq!(deny_resp["response"]["response"]["behavior"], "deny");
        assert_eq!(deny_resp["response"]["response"]["message"], "不要删");
    }

    #[test]
    fn test_codex_approval_request_and_response() {
        let params = json!({
            "command": "/bin/zsh -lc 'git push origin main'",
            "cwd": "/tmp/repo"
        });
        let (tool, kind, title, detail) =
            parse_codex_approval_request("item/commandExecution/requestApproval", &params);
        assert_eq!(tool, "command_execution");
        assert_eq!(kind, "command");
        assert!(title.contains("git push"));
        assert!(detail.contains("/tmp/repo"));

        let r1 = build_codex_approval_response(
            &json!(0),
            "item/commandExecution/requestApproval",
            &params,
            &ApprovalDecision::AllowOnce,
        );
        assert_eq!(r1["id"], 0);
        assert_eq!(r1["result"]["decision"], "accept");

        let r2 = build_codex_approval_response(
            &json!(1),
            "item/commandExecution/requestApproval",
            &params,
            &ApprovalDecision::AllowTask,
        );
        assert_eq!(r2["result"]["decision"], "acceptForSession");

        let r3 = build_codex_approval_response(
            &json!(2),
            "item/fileChange/requestApproval",
            &json!({"reason": "edit README"}),
            &ApprovalDecision::Deny { reason: None },
        );
        assert_eq!(r3["result"]["decision"], "decline");
    }

    #[test]
    fn test_claude_ask_user_question_parse_and_response() {
        let req_obj = json!({
            "subtype": "can_use_tool",
            "tool_name": "AskUserQuestion",
            "input": {
                "questions": [
                    {
                        "header": "Auth",
                        "question": "Which auth provider should we use?",
                        "multiSelect": false,
                        "options": [
                            { "label": "OAuth", "description": "Standard OAuth2 flow" },
                            { "label": "API Key", "description": "Simple header token" }
                        ]
                    }
                ]
            }
        });
        let (title, _detail, questions) = parse_claude_ask_user_question(&req_obj).unwrap();
        assert!(title.contains("auth provider"));
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].id, "q0");
        assert_eq!(questions[0].options.len(), 2);

        let mut ans = std::collections::HashMap::new();
        ans.insert("q0".to_string(), vec!["OAuth".to_string()]);
        let resp = build_claude_question_response(
            "req-q1",
            &req_obj["input"],
            &questions,
            &ApprovalDecision::Answer { answers: ans },
        );
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["answers"]
                ["Which auth provider should we use?"],
            "OAuth"
        );
    }

    #[test]
    fn test_codex_request_user_input_parse_and_response() {
        let params = json!({
            "isBlocking": true,
            "itemId": "item-1",
            "threadId": "th-1",
            "turnId": "tu-1",
            "questions": [
                {
                    "id": "db_choice",
                    "header": "Database",
                    "question": "Choose database engine",
                    "isOther": true,
                    "isSecret": false,
                    "options": [
                        { "label": "SQLite", "description": "Embedded" },
                        { "label": "Postgres", "description": "Client/server" }
                    ]
                }
            ]
        });
        let (title, _detail, questions) = parse_codex_user_input_request(&params).unwrap();
        assert_eq!(title, "Choose database engine");
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].id, "db_choice");
        assert!(questions[0].allow_other);

        let mut ans = std::collections::HashMap::new();
        ans.insert("db_choice".to_string(), vec!["SQLite".to_string()]);
        let resp = build_codex_user_input_response(
            &json!(7),
            &questions,
            &ApprovalDecision::Answer { answers: ans },
        );
        assert_eq!(resp["id"], 7);
        assert_eq!(resp["result"]["answers"]["db_choice"]["answers"][0], "SQLite");
    }

    #[test]
    fn test_acp_custom_options_question_parse_and_pick() {
        let params = json!({
            "toolCall": {
                "name": "ask_question",
                "title": "Select deployment target"
            },
            "options": [
                { "optionId": "staging", "name": "Staging", "kind": "custom", "description": "Pre-prod" },
                { "optionId": "prod", "name": "Production", "kind": "custom", "description": "Live" }
            ]
        });
        let (title, _detail, questions) = parse_acp_custom_question(&params).unwrap();
        assert_eq!(title, "Select deployment target");
        assert_eq!(questions[0].options.len(), 2);

        let mut ans = std::collections::HashMap::new();
        ans.insert("acp_option".to_string(), vec!["staging".to_string()]);
        assert_eq!(
            pick_acp_option_id(&params, &ApprovalDecision::Answer { answers: ans }),
            "staging"
        );
    }

    #[test]
    fn test_acp_ask_question_tool_update_parse_and_reply() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_123",
            "name": "ask_question",
            "status": "pending",
            "args": {
                "questions": [
                    {
                        "is_multi_select": false,
                        "options": ["Apple", "Banana"],
                        "question": "Pick between Apple and Banana:"
                    }
                ]
            }
        });
        let (title, _detail, questions) = parse_acp_ask_question_tool_update(&update).unwrap();
        assert!(title.contains("Apple"));
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].options.len(), 2);
        assert_eq!(questions[0].options[1].label, "Banana");

        let mut ans = std::collections::HashMap::new();
        ans.insert("q0".to_string(), vec!["Banana".to_string()]);
        assert_eq!(
            format_acp_question_reply(&questions, &ApprovalDecision::Answer { answers: ans }),
            "Banana"
        );
    }

    #[test]
    fn test_native_team_prompt_helpers() {
        assert_eq!(
            prepare_agy_acp_prompt("重构认证模块", true),
            "/swarm 重构认证模块"
        );
        assert_eq!(
            prepare_agy_acp_prompt("/dev-swarm 重构认证模块", true),
            "/dev-swarm 重构认证模块"
        );
        assert_eq!(
            prepare_agy_acp_prompt("重构认证模块", false),
            "重构认证模块"
        );
        assert!(prompt_starts_with_native_team_slash("/swarm fix bugs"));
        assert!(prompt_starts_with_native_team_slash("/batch migrate files"));
        assert!(!prompt_starts_with_native_team_slash("normal task"));
    }
}
