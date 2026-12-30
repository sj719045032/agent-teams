//! Control-plane approval & interactive-question coordinator (`ApprovalService`).
//!
//! Encapsulates pending approval queries, user approval resolution (both worker
//! interactive approvals and three-state `workflow_gate` checkpoints), waiting-state
//! persistence (`waiting_reason`, never polluting `error_message`), cancellation,
//! and host event/notification dispatch.

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{TaskStatus, WorkflowGateDecision, WorkflowRun};
use crate::services::watchdog::StallAlertTracker;
use crate::worker::approval::{ApprovalBroker, ApprovalDecision, PendingApproval};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::sync::Arc;

pub struct ApprovalService {
    db: Arc<Database>,
    approvals: Arc<ApprovalBroker>,
    host: Arc<dyn HostBridge>,
    stall_alerts: Arc<StallAlertTracker>,
}

impl ApprovalService {
    pub fn new(
        db: Arc<Database>,
        approvals: Arc<ApprovalBroker>,
        host: Arc<dyn HostBridge>,
        stall_alerts: Arc<StallAlertTracker>,
    ) -> Self {
        Self {
            db,
            approvals,
            host,
            stall_alerts,
        }
    }

    pub fn list_pending(&self) -> Vec<PendingApproval> {
        self.approvals.list_pending()
    }

    pub fn resolve(
        &self,
        approval_id: &str,
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
    ) -> Result<PendingApproval> {
        let decision = ApprovalDecision::from_action(action, reason, answers)?;
        let allowed = decision.is_allowed();
        let allow_task = decision.is_allow_task();
        let info = self.approvals.resolve(approval_id, decision)?;
        emit_serialized(
            self.host.as_ref(),
            "approval-resolved",
            &serde_json::json!({
                "approvalId": info.approval_id,
                "taskId": info.task_id,
                "allowed": allowed,
                "allowTask": allow_task,
            }),
        );
        Ok(info)
    }

    /// Control-plane approval resolver supporting both worker interactions and structured
    /// three-state `workflow_gate` checkpoints (with optional JSON parameter `overrides`).
    pub fn resolve_with_overrides<FApply, FCommit>(
        &self,
        approval_id: &str,
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
        overrides: Option<serde_json::Value>,
        apply_workflow_gate: FApply,
        on_runbook_approved: FCommit,
    ) -> Result<PendingApproval>
    where
        FApply: FnOnce(&str, &str, &WorkflowGateDecision) -> std::result::Result<WorkflowRun, String>,
        FCommit: FnOnce(String),
    {
        if let Some((info, gate_req)) = self.approvals.peek_workflow_gate(approval_id) {
            let gate_decision = WorkflowGateDecision::from_action(action, overrides)?;
            let updated_run = apply_workflow_gate(
                &gate_req.workflow_run_id,
                &gate_req.workflow_step_id,
                &gate_decision,
            )
            .map_err(|e| anyhow!(e))?;

            if updated_run.runbook_id.is_some()
                && matches!(
                    gate_decision,
                    WorkflowGateDecision::Approve | WorkflowGateDecision::EditAndContinue { .. }
                )
            {
                on_runbook_approved(updated_run.id);
            }

            return Ok(info);
        }

        self.resolve(approval_id, action, reason, answers)
    }

    /// Persists a live approval/question pause into `waiting_reason` (never polluting
    /// `error_message`), records the clean timeline step event, and notifies the UI host.
    pub fn apply_approval_requested(&self, approval: &PendingApproval) {
        self.stall_alerts.clear(&approval.task_id);
        let is_question = approval.interaction_type == "question";
        let step_summary = if is_question {
            format!("等待确认选项: {}", approval.title)
        } else {
            format!("等待权限审批: {}", approval.title)
        };
        let waiting_detail = if approval.detail.trim().is_empty() {
            approval.title.trim()
        } else {
            approval.detail.trim()
        };
        let _ = self.db.update_task_status_if(
            &approval.task_id,
            &[
                TaskStatus::Running.as_str(),
                TaskStatus::WaitingInput.as_str(),
            ],
            TaskStatus::WaitingInput.as_str(),
            Some(&step_summary),
            None,
            None,
            Some(waiting_detail),
        );
        if let Ok(ev) = self.db.append_task_event(
            &approval.task_id,
            "step",
            None,
            Some(if is_question { "question" } else { "approval" }),
            &format!(
                "[{}:{}] {}",
                if is_question { "question" } else { "approval" },
                approval.tool_name,
                waiting_detail
            ),
        ) {
            emit_serialized(self.host.as_ref(), "task-event", &ev);
        }
        emit_serialized(self.host.as_ref(), "approval-requested", approval);
        if let Ok(Some(task)) = self.db.get_task(&approval.task_id) {
            emit_serialized(self.host.as_ref(), "task-updated", &task);
        }

        let notifications_enabled = self
            .db
            .load_settings()
            .map(|s| s.notifications_enabled)
            .unwrap_or(true);
        if !notifications_enabled {
            return;
        }
        if is_question {
            self.host.notify(
                &format!("需要确认选项 · {}", approval.project_name),
                &format!("《{}》询问: {}", approval.task_title, approval.title),
            );
        } else {
            self.host.notify(
                &format!("需要权限审批 · {}", approval.project_name),
                &format!("《{}》请求执行: {}", approval.task_title, approval.title),
            );
        }
    }

    pub fn cancel_for_task(&self, task_id: &str) {
        for removed in self.approvals.cancel_for_task(task_id) {
            emit_serialized(
                self.host.as_ref(),
                "approval-resolved",
                &serde_json::json!({
                    "approvalId": removed.approval_id,
                    "taskId": removed.task_id,
                    "allowed": false,
                    "allowTask": false,
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AutonomyLevel, DeliveryPolicy, Project, Task, WorkflowRunStatus};
    use crate::services::watchdog::{StallFinding, StallReason};
    use crate::worker::approval::WorkflowGateRequest;
    use chrono::Utc;
    use std::sync::Mutex;
    use uuid::Uuid;

    #[derive(Default)]
    struct RecordingHost {
        events: Mutex<Vec<(String, serde_json::Value)>>,
        notifications: Mutex<Vec<(String, String)>>,
    }

    impl HostBridge for RecordingHost {
        fn emit_event(&self, event: &str, payload: serde_json::Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }

        fn notify(&self, title: &str, body: &str) {
            self.notifications
                .lock()
                .unwrap()
                .push((title.to_string(), body.to_string()));
        }
    }

    fn seed_running_task(db: &Database, task_id: &str) {
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-appr-unit".into(),
            name: "unit-repo".into(),
            path: std::env::temp_dir().to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        db.insert_task(&Task {
            id: task_id.into(),
            project_id: "proj-appr-unit".into(),
            project_name: "unit-repo".into(),
            title: "Run unit approval".into(),
            prompt: "test".into(),
            status: TaskStatus::Running.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "claude".into(),
            isolation_type: "direct".into(),
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "running".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: Some("old error".into()),
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    }

    #[test]
    fn test_approval_service_apply_resolve_and_cancel_standalone() {
        let db_path = std::env::temp_dir().join(format!(
            "baton-approval-svc-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let approvals = Arc::new(ApprovalBroker::new());
        let host = Arc::new(RecordingHost::default());
        let stalled = Arc::new(StallAlertTracker::new());
        stalled.record_if_should_notify(
            "task-1",
            &StallFinding {
                reason: StallReason::SilentInactivity {
                    silent_ms: 8 * 60_000,
                    last_activity_at: 1000,
                },
                effective_threshold_ms: 8 * 60_000,
            },
            1000 + 8 * 60_000,
        );
        let svc = ApprovalService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            Arc::clone(&stalled),
        );

        seed_running_task(&db, "task-1");

        let (pending, mut rx) = approvals.register(
            "task-1".to_string(),
            "unit-repo".to_string(),
            "Run unit approval".to_string(),
            "claude".to_string(),
            "auto".to_string(),
            "Bash".to_string(),
            "command".to_string(),
            "Execute tests".to_string(),
            "cargo test".to_string(),
        );

        svc.apply_approval_requested(&pending);

        // Stalled flag cleared, waiting_reason persisted, error_message cleared
        assert!(!stalled.is_tracked("task-1"));
        let task = db.get_task("task-1").unwrap().unwrap();
        assert_eq!(task.status_enum(), Some(TaskStatus::WaitingInput));
        assert_eq!(task.waiting_reason.as_deref(), Some("cargo test"));
        assert_eq!(task.error_message, None);
        assert_eq!(svc.list_pending().len(), 1);
        assert_eq!(host.notifications.lock().unwrap().len(), 1);

        // Resolve via ApprovalService
        let resolved = svc
            .resolve(&pending.approval_id, "allow_once", None, None)
            .expect("resolve approval");
        assert_eq!(resolved.approval_id, pending.approval_id);
        assert!(svc.list_pending().is_empty());
        assert!(rx.try_recv().unwrap().is_allowed());

        // Cancel remaining approvals for task
        let (pending2, _rx2) = approvals.register(
            "task-1".to_string(),
            "unit-repo".to_string(),
            "Run unit approval".to_string(),
            "claude".to_string(),
            "auto".to_string(),
            "Bash".to_string(),
            "command".to_string(),
            "Another command".to_string(),
            "ls".to_string(),
        );
        assert_eq!(svc.list_pending().len(), 1);
        svc.cancel_for_task("task-1");
        assert!(svc.list_pending().is_empty());
        let events = host.events.lock().unwrap();
        assert!(events
            .iter()
            .any(|(name, p)| name == "approval-resolved" && p["approvalId"] == pending2.approval_id));

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_approval_service_workflow_gate_triggers_runbook_hook_only_on_approval() {
        let db_path = std::env::temp_dir().join(format!(
            "baton-approval-gate-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let approvals = Arc::new(ApprovalBroker::new());
        let host = Arc::new(RecordingHost::default());
        let svc = ApprovalService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            Arc::new(StallAlertTracker::new()),
        );

        let (pending, _) = approvals.register_workflow_gate(
            "task-gate-1".to_string(),
            "demo".to_string(),
            "Release workflow".to_string(),
            "master".to_string(),
            "Release gate".to_string(),
            "Publish tag".to_string(),
            WorkflowGateRequest {
                workflow_run_id: "wf-1".into(),
                workflow_step_id: "step-1".into(),
                project_id: "proj-1".into(),
                command: Some("git tag v1.0.0".into()),
                irreversible: true,
                metadata: serde_json::json!({}),
            },
        );

        let mut committed_run_id = None;
        let info = svc
            .resolve_with_overrides(
                &pending.approval_id,
                "approve",
                None,
                None,
                None,
                |run_id, step_id, decision| {
                    assert_eq!(run_id, "wf-1");
                    assert_eq!(step_id, "step-1");
                    assert_eq!(*decision, WorkflowGateDecision::Approve);
                    Ok(WorkflowRun {
                        id: run_id.to_string(),
                        project_id: "proj-1".into(),
                        session_id: None,
                        goal: "Release".into(),
                        autonomy_level: AutonomyLevel::Milestone,
                        status: WorkflowRunStatus::Running,
                        current_step_index: 0,
                        max_hops: 5,
                        hops_used: 0,
                        checkpoint_policy: "milestone".into(),
                        runbook_id: Some("rb-1".into()),
                        created_at: 1,
                        updated_at: 1,
                        steps: vec![],
                    })
                },
                |run_id| committed_run_id = Some(run_id),
            )
            .expect("workflow gate approve should succeed");

        assert_eq!(info.approval_id, pending.approval_id);
        assert_eq!(committed_run_id.as_deref(), Some("wf-1"));

        let _ = std::fs::remove_file(&db_path);
    }
}
