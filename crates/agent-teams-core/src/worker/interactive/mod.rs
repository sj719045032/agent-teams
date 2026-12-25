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

use crate::worker::approval::{ApprovalBroker, ApprovalDecision, InteractionQuestion};
use crate::worker::permission::PermissionMode;
use crate::worker::provider::AgentCliKind;
use crate::worker::{WorkerEvent, WorkerPool};
use anyhow::Result;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot};

mod agy_acp;
mod claude_stdio;
mod codex_app_server;

#[cfg(test)]
use agy_acp::*;
#[cfg(test)]
use claude_stdio::*;
#[cfg(test)]
use codex_app_server::*;

pub(super) const STREAM_THROTTLE: Duration = Duration::from_millis(90);
pub(super) const RPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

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
            agy_acp::run_agy_acp_worker(req, event_tx, workers, approvals, cancel_rx).await;
        }
        AgentCliKind::ClaudeCode => {
            claude_stdio::run_claude_interactive_worker(req, event_tx, workers, approvals, cancel_rx).await;
        }
        AgentCliKind::Codex => {
            codex_app_server::run_codex_app_server_worker(req, event_tx, workers, approvals, cancel_rx).await;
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

pub(super) async fn write_json_line(stdin: &mut ChildStdin, payload: &Value) -> Result<()> {
    let mut line = serde_json::to_string(payload)?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

/// Coordinates a live approval request through `ApprovalBroker` while listening for task cancellation.
/// Returns `None` if the task was cancelled while waiting for approval.
pub(super) async fn await_live_approval(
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
        req.mode.as_str().to_string(),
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
pub(super) async fn await_live_question(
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
        req.mode.as_str().to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

    #[test]
    fn test_codex_mcp_elicitation_routing_and_responses() {
        use crate::worker::permission::{PermissionMode, PermissionPolicy, ToolDescriptor, ToolTrustTier};

        // Built-in team board MCP must normalize to InternalSafe and auto-approve in every mode
        let board_params = json!({
            "serverName": "agent_teams_board",
            "threadId": "thr_1",
            "mode": "form",
            "message": "Allow agent_teams_board tool team_post?",
            "_meta": { "tool_name": "team_post" },
            "requestedSchema": { "type": "object", "properties": {} }
        });
        let (raw_name, kind, title, detail) = parse_codex_mcp_elicitation_request(&board_params);
        assert_eq!(raw_name, "mcp__agent_teams_board__team_post");
        assert_eq!(kind, "tool");
        let desc = ToolDescriptor::normalize(&raw_name, &format!("{} {}", title, detail));
        assert_eq!(desc.trust_tier, ToolTrustTier::InternalSafe);
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &desc));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &desc));

        // Third-party MCP must normalize to ExternalTool and require approval in Plan / AcceptEdits
        let ext_params = json!({
            "serverName": "github",
            "threadId": "thr_1",
            "mode": "form",
            "message": "Allow github tool create_issue?",
            "_meta": { "tool_name": "create_issue" },
            "requestedSchema": { "type": "object", "properties": {} }
        });
        let (ext_name, _kind, ext_title, ext_detail) =
            parse_codex_mcp_elicitation_request(&ext_params);
        let ext_desc = ToolDescriptor::normalize(&ext_name, &format!("{} {}", ext_title, ext_detail));
        assert_eq!(ext_desc.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &ext_desc));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &ext_desc));

        let accept = build_codex_mcp_elicitation_response(&json!(9), &ApprovalDecision::AllowOnce);
        assert_eq!(accept["id"], 9);
        assert_eq!(accept["result"]["action"], "accept");
        assert_eq!(accept["result"]["content"], json!({}));

        let decline = build_codex_mcp_elicitation_response(
            &json!(10),
            &ApprovalDecision::Deny { reason: None },
        );
        assert_eq!(decline["id"], 10);
        assert_eq!(decline["result"]["action"], "decline");
        assert!(decline["result"]["content"].is_null());
    }

    #[test]
    fn test_codex_root_thread_filtering() {
        assert!(is_root_codex_thread(&json!({ "threadId": "root-1" }), "root-1"));
        assert!(!is_root_codex_thread(&json!({ "threadId": "child-2" }), "root-1"));
        assert!(is_root_codex_thread(&json!({}), "root-1"));
    }

    #[test]
    fn test_claude_subagent_tracker_attribution_and_reports() {
        let mut tracker = ClaudeSubagentTracker::default();

        // Top-level assistant spawns two subagents (Agent + Task)
        let spawn = json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "message": {
                "content": [
                    { "type": "tool_use", "id": "tu_a1", "name": "Agent", "input": { "description": "Audit UI" } },
                    { "type": "tool_use", "id": "tu_a2", "name": "Task", "input": { "description": "Audit DB" } }
                ]
            }
        });
        let (parent, reports) = tracker.observe_stream_value(&spawn);
        assert!(parent.is_none());
        assert!(reports.is_empty());

        // Child tool call under tu_a1 resolves to subagent-1
        let child_call = json!({
            "type": "assistant",
            "parent_tool_use_id": "tu_a1",
            "message": {
                "content": [
                    { "type": "tool_use", "id": "tu_bash", "name": "Bash", "input": { "command": "pnpm test" } }
                ]
            }
        });
        let (parent, reports) = tracker.observe_stream_value(&child_call);
        assert_eq!(parent.as_deref(), Some("subagent-1"));
        assert!(reports.is_empty());

        // Subagent 1 returns structured array tool_result; subagent 2 returns plain string tool_result
        let res1 = json!({
            "type": "user",
            "parent_tool_use_id": null,
            "message": {
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "tu_a1",
                        "content": [
                            { "type": "text", "text": "UI audit complete." },
                            { "type": "text", "text": "Zero regressions." }
                        ]
                    },
                    {
                        "type": "tool_result",
                        "tool_use_id": "tu_a2",
                        "content": "DB schema verified."
                    }
                ]
            }
        });
        let (parent, reports) = tracker.observe_stream_value(&res1);
        assert!(parent.is_none());
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0], ("subagent-1".to_string(), "UI audit complete.\n\nZero regressions.".to_string()));
        assert_eq!(reports[1], ("subagent-2".to_string(), "DB schema verified.".to_string()));
    }

    #[test]
    fn test_codex_subagent_name_tracking_and_resolution() {
        assert_eq!(normalize_codex_subagent_name("/root/db_audit").as_deref(), Some("db_audit"));
        assert_eq!(normalize_codex_subagent_name("/root"), None);
        assert_eq!(normalize_codex_subagent_name("root"), None);

        let mut names = std::collections::HashMap::new();
        record_codex_subagent_names_from_item(
            "subAgentActivity",
            &json!({
                "type": "subAgentActivity",
                "agentThreadId": "thr_child_abc123",
                "agentPath": "/root/db_audit",
                "kind": "started"
            }),
            &mut names,
        );
        record_codex_subagent_names_from_item(
            "collabAgentToolCall",
            &json!({
                "type": "collabAgentToolCall",
                "receiverThreadIds": ["thr_child_xyz789"],
                "agentsStates": {
                    "thr_child_xyz789": { "agentPath": "/root/ui_review", "status": "running" }
                }
            }),
            &mut names,
        );

        assert_eq!(
            resolve_codex_subagent_name(&json!({ "threadId": "thr_child_abc123" }), &names),
            "db_audit"
        );
        assert_eq!(
            resolve_codex_subagent_name(&json!({ "threadId": "thr_child_xyz789" }), &names),
            "ui_review"
        );
        assert_eq!(
            resolve_codex_subagent_name(&json!({ "threadId": "thr_unknown_999999" }), &names),
            "subagent-999999"
        );
    }
}
