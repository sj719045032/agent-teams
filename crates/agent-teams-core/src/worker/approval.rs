//! Real-time human-in-the-loop interaction broker for live Worker prompts.
//!
//! Bridges blocked bidirectional CLI sessions (`agy acp`, `claude stream-json`,
//! `codex app-server`) with the Tauri frontend via one-shot response channels
//! keyed by `approval_id`. Supports both:
//! - Permission approvals (`interaction_type == "approval"`): AllowOnce / AllowTask / Deny
//! - Structured user questions (`interaction_type == "question"`): single/multi-select options & custom text

use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::oneshot;
use uuid::Uuid;

fn default_interaction_type() -> String {
    "approval".to_string()
}

/// One selectable option inside a structured user question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// One structured question awaiting user selection or free-text reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionQuestion {
    pub id: String,
    #[serde(default)]
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub allow_other: bool,
    #[serde(default)]
    pub is_secret: bool,
}

/// A live permission approval or structured option question currently awaiting user decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub approval_id: String,
    pub task_id: String,
    pub project_name: String,
    pub task_title: String,
    pub provider: String,
    /// Effective permission mode of the task (`plan` | `accept-edits` | `auto` | `turbo`).
    #[serde(default)]
    pub task_mode: String,
    /// Raw CLI tool name (e.g. `run_command`, `Bash`, `AskUserQuestion`, `requestUserInput`).
    pub tool_name: String,
    /// Action category: `command` | `file_edit` | `permissions` | `tool` | `question` | `elevation` | `workflow_gate`.
    pub kind: String,
    /// Interaction mode: `"approval"`, `"question"`, `"elevation"`, or `"workflow_gate"`.
    #[serde(default = "default_interaction_type")]
    pub interaction_type: String,
    /// Target writable mode when `interaction_type == "elevation"` (`accept-edits` | `auto` | `turbo`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_mode: Option<String>,
    /// Workflow run ID when `interaction_type == "workflow_gate"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_run_id: Option<String>,
    /// Workflow step ID when `interaction_type == "workflow_gate"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_step_id: Option<String>,
    /// Structured checkpoint payload (receipts, dry-run outputs, command preview)
    /// when `interaction_type == "workflow_gate"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_metadata: Option<serde_json::Value>,
    /// Short human-readable headline (e.g. command, file target, or question summary).
    pub title: String,
    /// Detailed preview (command line, file path, or question context).
    pub detail: String,
    /// Structured questions when `interaction_type == "question"`.
    #[serde(default)]
    pub questions: Vec<InteractionQuestion>,
    pub created_at: i64,
}

/// User decision returned to a waiting worker session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Approve only this single action.
    AllowOnce,
    /// Approve this action and auto-approve subsequent approval prompts in the same task run.
    AllowTask,
    /// Submit structured answers for a `"question"` interaction (`question_id -> selected values`).
    Answer {
        answers: HashMap<String, Vec<String>>,
    },
    /// Approve upgrading a read-only `plan` task in place (reusing the hot CLI session).
    UpgradeInPlace,
    /// Approve promoting a read-only `plan` task to a new isolated Git Worktree with handoff context.
    UpgradeWorktree,
    /// Reject/cancel this prompt and let the agent adjust or stop.
    Deny { reason: Option<String> },
}

impl ApprovalDecision {
    pub fn from_action(
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
    ) -> Result<Self> {
        match action.trim().to_ascii_lowercase().as_str() {
            "allow" | "allow_once" | "accept" | "once" => Ok(Self::AllowOnce),
            "allow_task" | "allow_session" | "allow_all" | "accept_for_session" => {
                Ok(Self::AllowTask)
            }
            "answer" | "submit" | "select" => Ok(Self::Answer {
                answers: answers.unwrap_or_default(),
            }),
            "upgrade_in_place" | "allow_in_place" => Ok(Self::UpgradeInPlace),
            "upgrade_worktree" | "allow_worktree" => Ok(Self::UpgradeWorktree),
            "deny" | "decline" | "reject" | "cancel" => Ok(Self::Deny {
                reason: reason.filter(|s| !s.trim().is_empty()),
            }),
            other => Err(anyhow!("未知的交互决策: {}", other)),
        }
    }

    pub fn is_allowed(&self) -> bool {
        matches!(
            self,
            Self::AllowOnce
                | Self::AllowTask
                | Self::Answer { .. }
                | Self::UpgradeInPlace
                | Self::UpgradeWorktree
        )
    }

    pub fn is_allow_task(&self) -> bool {
        matches!(self, Self::AllowTask)
    }
}

/// Structured payload attached to an `"elevation"` confirmation card (Plan → Writable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationRequest {
    pub task_id: String,
    pub target_mode: String,
    pub instruction: String,
    pub attachment_ids: Vec<String>,
}

/// Structured payload attached to a `"workflow_gate"` checkpoint card (e.g. 90/10 release or delivery gate).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowGateRequest {
    pub workflow_run_id: String,
    pub workflow_step_id: String,
    pub project_id: String,
    pub command: Option<String>,
    pub irreversible: bool,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

enum ApprovalChannel {
    Worker(oneshot::Sender<ApprovalDecision>),
    Elevation(ElevationRequest),
    WorkflowGate(WorkflowGateRequest),
}

struct ApprovalEntry {
    info: PendingApproval,
    channel: ApprovalChannel,
}

/// Thread-safe registry of in-flight live approval & question prompts across all running workers.
#[derive(Default)]
pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, ApprovalEntry>>,
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new pending permission approval and returns `(PendingApproval, oneshot::Receiver)`.
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        task_mode: String,
        tool_name: String,
        kind: String,
        title: String,
        detail: String,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        self.register_inner(
            task_id,
            project_name,
            task_title,
            provider,
            task_mode,
            tool_name,
            kind,
            "approval".to_string(),
            title,
            detail,
            Vec::new(),
        )
    }

    /// Registers a new pending structured user question and returns `(PendingApproval, oneshot::Receiver)`.
    #[allow(clippy::too_many_arguments)]
    pub fn register_question(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        task_mode: String,
        tool_name: String,
        title: String,
        detail: String,
        questions: Vec<InteractionQuestion>,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        self.register_inner(
            task_id,
            project_name,
            task_title,
            provider,
            task_mode,
            tool_name,
            "question".to_string(),
            "question".to_string(),
            title,
            detail,
            questions,
        )
    }

    /// Registers a non-blocking Plan → Writable elevation confirmation card.
    /// Replaces any existing pending elevation card for the same `task_id` to prevent duplicates.
    #[allow(clippy::too_many_arguments)]
    pub fn register_elevation(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        title: String,
        request: ElevationRequest,
    ) -> (PendingApproval, Vec<PendingApproval>) {
        let approval_id = Uuid::new_v4().to_string();
        let info = PendingApproval {
            approval_id: approval_id.clone(),
            task_id: task_id.clone(),
            project_name,
            task_title,
            provider,
            task_mode: "plan".to_string(),
            tool_name: "plan_to_writable".to_string(),
            kind: "elevation".to_string(),
            interaction_type: "elevation".to_string(),
            target_mode: Some(request.target_mode.clone()),
            workflow_run_id: None,
            workflow_step_id: None,
            gate_metadata: None,
            title,
            detail: request.instruction.clone(),
            questions: Vec::new(),
            created_at: Utc::now().timestamp_millis(),
        };

        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let stale_ids: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| {
                entry.info.task_id == task_id && entry.info.interaction_type == "elevation"
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut replaced = Vec::with_capacity(stale_ids.len());
        for stale_id in stale_ids {
            if let Some(old) = guard.remove(&stale_id) {
                replaced.push(old.info);
            }
        }
        guard.insert(
            approval_id,
            ApprovalEntry {
                info: info.clone(),
                channel: ApprovalChannel::Elevation(request),
            },
        );
        (info, replaced)
    }

    /// Registers a non-blocking `workflow_gate` checkpoint confirmation card (e.g. 90/10 release gate).
    /// Replaces any existing pending gate for the same `(workflow_run_id, workflow_step_id)` to prevent duplicates.
    #[allow(clippy::too_many_arguments)]
    pub fn register_workflow_gate(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        title: String,
        detail: String,
        request: WorkflowGateRequest,
    ) -> (PendingApproval, Vec<PendingApproval>) {
        let approval_id = Uuid::new_v4().to_string();
        let info = PendingApproval {
            approval_id: approval_id.clone(),
            task_id,
            project_name,
            task_title,
            provider,
            task_mode: String::new(),
            tool_name: "workflow_gate".to_string(),
            kind: "workflow_gate".to_string(),
            interaction_type: "workflow_gate".to_string(),
            target_mode: None,
            workflow_run_id: Some(request.workflow_run_id.clone()),
            workflow_step_id: Some(request.workflow_step_id.clone()),
            gate_metadata: Some(request.metadata.clone()),
            title,
            detail,
            questions: Vec::new(),
            created_at: Utc::now().timestamp_millis(),
        };

        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let stale_ids: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| {
                entry.info.interaction_type == "workflow_gate"
                    && entry.info.workflow_run_id.as_deref()
                        == Some(request.workflow_run_id.as_str())
                    && entry.info.workflow_step_id.as_deref()
                        == Some(request.workflow_step_id.as_str())
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut replaced = Vec::with_capacity(stale_ids.len());
        for stale_id in stale_ids {
            if let Some(old) = guard.remove(&stale_id) {
                replaced.push(old.info);
            }
        }
        guard.insert(
            approval_id,
            ApprovalEntry {
                info: info.clone(),
                channel: ApprovalChannel::WorkflowGate(request),
            },
        );
        (info, replaced)
    }

    #[allow(clippy::too_many_arguments)]
    fn register_inner(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        task_mode: String,
        tool_name: String,
        kind: String,
        interaction_type: String,
        title: String,
        detail: String,
        questions: Vec<InteractionQuestion>,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        let approval_id = Uuid::new_v4().to_string();
        let info = PendingApproval {
            approval_id: approval_id.clone(),
            task_id,
            project_name,
            task_title,
            provider,
            task_mode,
            tool_name,
            kind,
            interaction_type,
            target_mode: None,
            workflow_run_id: None,
            workflow_step_id: None,
            gate_metadata: None,
            title,
            detail,
            questions,
            created_at: Utc::now().timestamp_millis(),
        };
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                approval_id,
                ApprovalEntry {
                    info: info.clone(),
                    channel: ApprovalChannel::Worker(tx),
                },
            );
        (info, rx)
    }

    /// Resolves a pending interaction by ID and delivers the decision to the waiting worker.
    pub fn resolve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<PendingApproval> {
        let (info, _) = self.resolve_with_elevation(approval_id, decision)?;
        Ok(info)
    }

    /// Resolves a pending interaction by ID, returning any attached `ElevationRequest`
    /// for control-plane execution in `Orchestrator::resolve_approval`.
    pub fn resolve_with_elevation(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<(PendingApproval, Option<ElevationRequest>)> {
        let entry = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(approval_id)
            .ok_or_else(|| anyhow!("交互请求不存在或已处理: {}", approval_id))?;
        let info = entry.info;
        match entry.channel {
            ApprovalChannel::Worker(tx) => {
                let _ = tx.send(decision);
                Ok((info, None))
            }
            ApprovalChannel::Elevation(req) => Ok((info, Some(req))),
            ApprovalChannel::WorkflowGate(_) => Ok((info, None)),
        }
    }

    /// Non-destructively peeks a pending `workflow_gate` checkpoint by ID so callers can
    /// validate and apply decisions before removing the card from the broker.
    pub fn peek_workflow_gate(
        &self,
        approval_id: &str,
    ) -> Option<(PendingApproval, WorkflowGateRequest)> {
        let guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.get(approval_id)?;
        match &entry.channel {
            ApprovalChannel::WorkflowGate(req) => Some((entry.info.clone(), req.clone())),
            _ => None,
        }
    }

    /// Resolves a pending `workflow_gate` checkpoint by ID, returning its `WorkflowGateRequest`.
    pub fn resolve_workflow_gate(
        &self,
        approval_id: &str,
    ) -> Result<(PendingApproval, WorkflowGateRequest)> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let is_gate = guard
            .get(approval_id)
            .map(|e| matches!(e.channel, ApprovalChannel::WorkflowGate(_)))
            .ok_or_else(|| anyhow!("工作流闸门请求不存在或已处理: {}", approval_id))?;
        if !is_gate {
            return Err(anyhow!("交互请求不是工作流闸门类型: {}", approval_id));
        }
        let entry = guard
            .remove(approval_id)
            .ok_or_else(|| anyhow!("工作流闸门请求不存在或已处理: {}", approval_id))?;
        match entry.channel {
            ApprovalChannel::WorkflowGate(req) => Ok((entry.info, req)),
            _ => unreachable!(),
        }
    }

    /// Removes any pending workflow gate entries belonging to `workflow_run_id`.
    pub fn cancel_for_workflow(&self, workflow_run_id: &str) -> Vec<PendingApproval> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| entry.info.workflow_run_id.as_deref() == Some(workflow_run_id))
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = guard.remove(&id) {
                removed.push(entry.info);
            }
        }
        removed
    }

    /// Removes and rejects any pending interactions belonging to `task_id` (e.g. on stop/crash/finish).
    pub fn cancel_for_task(&self, task_id: &str) -> Vec<PendingApproval> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| entry.info.task_id == task_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = guard.remove(&id) {
                if let ApprovalChannel::Worker(tx) = entry.channel {
                    let _ = tx.send(ApprovalDecision::Deny {
                        reason: Some("任务已终止或取消".to_string()),
                    });
                }
                removed.push(entry.info);
            }
        }
        removed
    }

    /// Lists all currently pending interactions ordered oldest-first.
    pub fn list_pending(&self) -> Vec<PendingApproval> {
        let mut items: Vec<PendingApproval> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|entry| entry.info.clone())
            .collect();
        items.sort_by_key(|a| a.created_at);
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_approval_broker_register_resolve_and_cancel() {
        let broker = ApprovalBroker::new();
        let (p1, rx1) = broker.register(
            "task-1".into(),
            "demo".into(),
            "Fix tests".into(),
            "agy".into(),
            "plan".into(),
            "run_command".into(),
            "command".into(),
            "cargo test".into(),
            "cargo test --workspace".into(),
        );
        let (p2, rx2) = broker.register(
            "task-2".into(),
            "demo".into(),
            "Update README".into(),
            "claude".into(),
            "accept-edits".into(),
            "Bash".into(),
            "command".into(),
            "git status".into(),
            "git status".into(),
        );

        assert_eq!(broker.list_pending().len(), 2);
        assert_eq!(p1.interaction_type, "approval");
        assert_eq!(p1.task_mode, "plan");

        let resolved = broker
            .resolve(&p1.approval_id, ApprovalDecision::AllowOnce)
            .unwrap();
        assert_eq!(resolved.task_id, "task-1");
        assert_eq!(rx1.await.unwrap(), ApprovalDecision::AllowOnce);
        assert_eq!(broker.list_pending().len(), 1);

        let cancelled = broker.cancel_for_task("task-2");
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].approval_id, p2.approval_id);
        assert!(matches!(rx2.await.unwrap(), ApprovalDecision::Deny { .. }));
        assert!(broker.list_pending().is_empty());
    }

    #[tokio::test]
    async fn test_approval_broker_structured_question_roundtrip() {
        let broker = ApprovalBroker::new();
        let (q, rx) = broker.register_question(
            "task-q".into(),
            "demo".into(),
            "Choose DB".into(),
            "claude".into(),
            "auto".into(),
            "AskUserQuestion".into(),
            "Select database engine".into(),
            "Which database should we configure?".into(),
            vec![InteractionQuestion {
                id: "q0".into(),
                header: "Database".into(),
                question: "Which database?".into(),
                options: vec![
                    QuestionOption {
                        id: "SQLite".into(),
                        label: "SQLite".into(),
                        description: "Zero-config local DB".into(),
                    },
                    QuestionOption {
                        id: "Postgres".into(),
                        label: "Postgres".into(),
                        description: "Production server DB".into(),
                    },
                ],
                multi_select: false,
                allow_other: true,
                is_secret: false,
            }],
        );
        assert_eq!(q.interaction_type, "question");
        assert_eq!(q.kind, "question");
        assert_eq!(q.questions.len(), 1);

        let mut ans = HashMap::new();
        ans.insert("q0".into(), vec!["SQLite".into()]);
        let decision = ApprovalDecision::from_action("answer", None, Some(ans.clone())).unwrap();
        assert!(decision.is_allowed());
        assert!(!decision.is_allow_task());

        broker.resolve(&q.approval_id, decision.clone()).unwrap();
        assert_eq!(rx.await.unwrap(), ApprovalDecision::Answer { answers: ans });
    }

    #[test]
    fn test_approval_decision_parsing() {
        assert_eq!(
            ApprovalDecision::from_action("allow_once", None, None).unwrap(),
            ApprovalDecision::AllowOnce
        );
        assert_eq!(
            ApprovalDecision::from_action("allow_task", None, None).unwrap(),
            ApprovalDecision::AllowTask
        );
        assert_eq!(
            ApprovalDecision::from_action("deny", Some("不安全".into()), None).unwrap(),
            ApprovalDecision::Deny {
                reason: Some("不安全".into())
            }
        );
        assert_eq!(
            ApprovalDecision::from_action("upgrade_in_place", None, None).unwrap(),
            ApprovalDecision::UpgradeInPlace
        );
        assert_eq!(
            ApprovalDecision::from_action("upgrade_worktree", None, None).unwrap(),
            ApprovalDecision::UpgradeWorktree
        );
        assert!(ApprovalDecision::UpgradeInPlace.is_allowed());
        assert!(ApprovalDecision::UpgradeWorktree.is_allowed());
        assert!(ApprovalDecision::from_action("bogus", None, None).is_err());
    }

    #[test]
    fn test_approval_broker_elevation_register_dedup_and_resolve() {
        let broker = ApprovalBroker::new();
        let (first, replaced1) = broker.register_elevation(
            "task-plan-1".into(),
            "demo".into(),
            "Investigate bug".into(),
            "agy".into(),
            "Upgrade to auto".into(),
            ElevationRequest {
                task_id: "task-plan-1".into(),
                target_mode: "auto".into(),
                instruction: "Fix bug v1".into(),
                attachment_ids: vec![],
            },
        );
        assert!(replaced1.is_empty());
        assert_eq!(first.interaction_type, "elevation");
        assert_eq!(first.kind, "elevation");
        assert_eq!(first.target_mode.as_deref(), Some("auto"));

        // Registering another elevation on the same task replaces the stale one
        let (second, replaced2) = broker.register_elevation(
            "task-plan-1".into(),
            "demo".into(),
            "Investigate bug".into(),
            "agy".into(),
            "Upgrade to auto".into(),
            ElevationRequest {
                task_id: "task-plan-1".into(),
                target_mode: "auto".into(),
                instruction: "Fix bug v2".into(),
                attachment_ids: vec!["att-1".into()],
            },
        );
        assert_eq!(replaced2.len(), 1);
        assert_eq!(replaced2[0].approval_id, first.approval_id);
        assert_eq!(broker.list_pending().len(), 1);

        let (resolved_info, elev_opt) = broker
            .resolve_with_elevation(&second.approval_id, ApprovalDecision::UpgradeWorktree)
            .unwrap();
        assert_eq!(resolved_info.approval_id, second.approval_id);
        let elev = elev_opt.expect("elevation payload should be returned");
        assert_eq!(elev.instruction, "Fix bug v2");
        assert_eq!(elev.attachment_ids, vec!["att-1".to_string()]);
        assert!(broker.list_pending().is_empty());
    }

    #[test]
    fn test_approval_broker_workflow_gate_register_dedup_resolve_and_cancel() {
        let broker = ApprovalBroker::new();
        let req1 = WorkflowGateRequest {
            workflow_run_id: "wf-1".into(),
            workflow_step_id: "step-release".into(),
            project_id: "proj-1".into(),
            command: Some("pnpm run release:local -- --create-tag".into()),
            irreversible: true,
            metadata: serde_json::json!({ "version": "0.2.0" }),
        };
        let (first, replaced1) = broker.register_workflow_gate(
            "task-1".into(),
            "baton".into(),
            "Release v0.2.0".into(),
            "agy".into(),
            "Confirm release v0.2.0".into(),
            "All 5 verification gates passed".into(),
            req1,
        );
        assert!(replaced1.is_empty());
        assert_eq!(first.interaction_type, "workflow_gate");
        assert_eq!(first.kind, "workflow_gate");
        assert_eq!(first.workflow_run_id.as_deref(), Some("wf-1"));
        assert_eq!(first.workflow_step_id.as_deref(), Some("step-release"));
        assert_eq!(
            first.gate_metadata.as_ref().unwrap()["version"],
            serde_json::json!("0.2.0")
        );

        // Re-registering same (wf-1, step-release) replaces stale gate
        let req2 = WorkflowGateRequest {
            workflow_run_id: "wf-1".into(),
            workflow_step_id: "step-release".into(),
            project_id: "proj-1".into(),
            command: Some("pnpm run release:local -- --create-tag".into()),
            irreversible: true,
            metadata: serde_json::json!({ "version": "0.2.1" }),
        };
        let (second, replaced2) = broker.register_workflow_gate(
            "task-1".into(),
            "baton".into(),
            "Release v0.2.1".into(),
            "agy".into(),
            "Confirm release v0.2.1".into(),
            "Dry run passed".into(),
            req2,
        );
        assert_eq!(replaced2.len(), 1);
        assert_eq!(replaced2[0].approval_id, first.approval_id);
        assert_eq!(broker.list_pending().len(), 1);

        let (info, resolved_req) = broker.resolve_workflow_gate(&second.approval_id).unwrap();
        assert_eq!(info.approval_id, second.approval_id);
        assert!(resolved_req.irreversible);
        assert_eq!(resolved_req.metadata["version"], serde_json::json!("0.2.1"));
        assert!(broker.list_pending().is_empty());

        // cancel_for_workflow removes gates matching run id
        let (third, _) = broker.register_workflow_gate(
            "task-2".into(),
            "baton".into(),
            "Release".into(),
            "agy".into(),
            "Confirm".into(),
            "Detail".into(),
            WorkflowGateRequest {
                workflow_run_id: "wf-cancel".into(),
                workflow_step_id: "step-1".into(),
                project_id: "proj-1".into(),
                command: None,
                irreversible: true,
                metadata: serde_json::json!({}),
            },
        );
        let cancelled = broker.cancel_for_workflow("wf-cancel");
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].approval_id, third.approval_id);
        assert!(broker.list_pending().is_empty());
    }
}
