//! Irreversible 90/10 workflow gate registration, waiter channels, and three-state resolution.

use super::runbook_discovery::interpolate_command_template;
use super::{step_requires_irreversible_gate, GateWaiterKey, WorkflowService};
use crate::db::Database;
use crate::guardrails::GuardrailDecision;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::models::{
    Project, WorkflowGateDecision, WorkflowRun, WorkflowRunStatus, WorkflowStep, WorkflowStepKind,
    WorkflowStepStatus,
};
use crate::worker::approval::{ApprovalBroker, PendingApproval, WorkflowGateRequest};
use chrono::Utc;
use serde_json::{json, Value};
use std::path::Path;
use tokio::sync::oneshot;

/// Shared helper that registers a `workflow_gate` checkpoint card in `ApprovalBroker`,
/// emits `"approval-requested"`, and sends a native notification when enabled.
/// Used by both live workflow transitions and startup crash-recovery gate re-hydration.
pub(crate) fn register_workflow_gate_card(
    db: &Database,
    approvals: &ApprovalBroker,
    host: &dyn HostBridge,
    run: &WorkflowRun,
    step: &WorkflowStep,
    summary: &str,
    metadata: Value,
) -> PendingApproval {
    let project_name = db
        .get_project(&run.project_id)
        .ok()
        .flatten()
        .map(|p| p.name)
        .unwrap_or_else(|| run.project_id.clone());
    let settings = db.load_settings().unwrap_or_default();
    let locale = i18n::normalize_locale(&settings.language);
    let title = match locale {
        i18n::Locale::EnUs => format!("Workflow Gate · {}", step.name),
        i18n::Locale::ZhCn => format!("工作流确认闸门 · {}", step.name),
    };
    let detail = if summary.trim().is_empty() {
        step.command
            .as_deref()
            .map(|c| format!("即将执行不可逆操作：{}", c))
            .unwrap_or_else(|| format!("等待确认执行步骤《{}》", step.name))
    } else {
        summary.trim().to_string()
    };

    let request = WorkflowGateRequest {
        workflow_run_id: run.id.clone(),
        workflow_step_id: step.id.clone(),
        project_id: run.project_id.clone(),
        command: step.command.clone(),
        irreversible: step_requires_irreversible_gate(step),
        metadata,
    };

    let (pending, replaced) = approvals.register_workflow_gate(
        step.linked_task_id
            .clone()
            .unwrap_or_else(|| format!("workflow:{}", run.id)),
        project_name.clone(),
        run.goal.clone(),
        settings.master_provider.clone(),
        title,
        detail,
        request,
    );

    for old in replaced {
        emit_serialized(
            host,
            "approval-resolved",
            &json!({
                "approvalId": old.approval_id,
                "taskId": old.task_id,
                "workflowRunId": old.workflow_run_id,
                "workflowStepId": old.workflow_step_id,
                "allowed": false,
                "allowTask": false,
            }),
        );
    }

    emit_serialized(host, "approval-requested", &pending);
    if settings.notifications_enabled {
        let (notif_title, notif_body) = match locale {
            i18n::Locale::EnUs => (
                format!("Confirmation Required · {}", project_name),
                format!("\"{}\" paused at gate: {}", run.goal, step.name),
            ),
            i18n::Locale::ZhCn => (
                format!("需要确认放行 · {}", project_name),
                format!("《{}》已停在闸门「{}」，等待你确认", run.goal, step.name),
            ),
        };
        host.notify(&notif_title, &notif_body);
    }
    pending
}

impl WorkflowService {
    pub(super) fn register_gate_waiter(
        &self,
        run_id: &str,
        step_id: &str,
    ) -> oneshot::Receiver<WorkflowGateDecision> {
        let (tx, rx) = oneshot::channel();
        let mut map = self.gate_waiters.lock().unwrap_or_else(|e| e.into_inner());
        map.entry((run_id.to_string(), step_id.to_string()))
            .or_default()
            .push(tx);
        rx
    }

    pub(super) fn notify_gate_waiters(
        &self,
        run_id: &str,
        step_id: &str,
        decision: &WorkflowGateDecision,
    ) {
        let senders = {
            let mut map = self.gate_waiters.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&(run_id.to_string(), step_id.to_string()))
                .unwrap_or_default()
        };
        for tx in senders {
            let _ = tx.send(decision.clone());
        }
    }

    pub(super) fn cancel_all_gate_waiters_for_run(&self, run_id: &str) {
        let senders: Vec<oneshot::Sender<WorkflowGateDecision>> = {
            let mut map = self.gate_waiters.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<GateWaiterKey> = map
                .keys()
                .filter(|(rid, _)| rid == run_id)
                .cloned()
                .collect();
            let mut out = Vec::new();
            for k in keys {
                if let Some(list) = map.remove(&k) {
                    out.extend(list);
                }
            }
            out
        };
        for tx in senders {
            let _ = tx.send(WorkflowGateDecision::Cancel);
        }
    }

    pub(super) fn register_workflow_gate_card_internal(
        &self,
        run: &WorkflowRun,
        step: &WorkflowStep,
        summary: &str,
        metadata: Value,
    ) -> PendingApproval {
        register_workflow_gate_card(
            &self.db,
            &self.approvals,
            self.host.as_ref(),
            run,
            step,
            summary,
            metadata,
        )
    }

    /// Registers a `workflow_gate` checkpoint in `ApprovalBroker`, persists `AwaitingGate`
    /// in SQLite, emits `"approval-requested"` and `"workflow-run-updated"`, and asynchronously
    /// awaits the user's structured `WorkflowGateDecision` (`Approve | EditAndContinue | Cancel`).
    pub async fn request_workflow_gate(
        &self,
        run_id: &str,
        step_id: &str,
        summary: &str,
        metadata: Value,
    ) -> Result<WorkflowGateDecision, String> {
        let mut run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        let step_idx = run
            .steps
            .iter()
            .position(|s| s.id == step_id)
            .ok_or_else(|| format!("工作流 {} 中找不到步骤 {}", run_id, step_id))?;

        let now = Utc::now().timestamp_millis();
        run.current_step_index = step_idx as i64;
        run.status = WorkflowRunStatus::AwaitingGate;
        run.updated_at = now;
        run.steps[step_idx].status = WorkflowStepStatus::AwaitingGate;
        run.steps[step_idx].updated_at = now;

        self.db
            .update_workflow_step(&run.steps[step_idx])
            .map_err(|e| format!("持久化闸门步骤状态失败: {}", e))?;
        self.db
            .update_workflow_run(&run)
            .map_err(|e| format!("持久化工作流闸门状态失败: {}", e))?;

        self.emit_workflow_run_updated(&run);

        let rx = self.register_gate_waiter(run_id, step_id);
        let step_snapshot = run.steps[step_idx].clone();
        self.register_workflow_gate_card_internal(&run, &step_snapshot, summary, metadata);

        let _ = self.db.record_audit_log(
            step_snapshot.linked_task_id.as_deref(),
            "workflow_gate_requested",
            &run.id,
            "awaiting_gate",
            &format!("step_id={} step_name={}", step_snapshot.id, step_snapshot.name),
        );

        rx.await
            .map_err(|_| format!("等待工作流闸门决策时通道已关闭: {}", run_id))
    }

    /// Applies a user's structured three-state `WorkflowGateDecision` (`Approve`,
    /// `EditAndContinue { overrides }`, or `Cancel`) to a gate step in `AwaitingGate`.
    pub fn apply_workflow_gate_decision(
        &self,
        run_id: &str,
        step_id: &str,
        decision: &WorkflowGateDecision,
    ) -> Result<WorkflowRun, String> {
        let mut run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        let step_idx = run
            .steps
            .iter()
            .position(|s| s.id == step_id)
            .ok_or_else(|| format!("工作流 {} 中找不到步骤 {}", run_id, step_id))?;

        if run.status != WorkflowRunStatus::AwaitingGate
            && run.steps[step_idx].status != WorkflowStepStatus::AwaitingGate
        {
            return Err(format!(
                "工作流 {} 步骤 {} 当前未处于等待闸门状态（run={}, step={}）",
                run_id,
                step_id,
                run.status.as_str(),
                run.steps[step_idx].status.as_str()
            ));
        }

        let project = self.resolve_project_for_workflow(&run.project_id)?;
        let now = Utc::now().timestamp_millis();

        match decision {
            WorkflowGateDecision::Approve => {
                self.apply_gate_approve(&mut run, step_idx, step_id, now)?;
            }
            WorkflowGateDecision::EditAndContinue { overrides } => {
                self.apply_gate_edit_and_continue(
                    &mut run, &project, step_idx, step_id, overrides, now,
                )?;
            }
            WorkflowGateDecision::Cancel => {
                self.apply_gate_cancel(&mut run, step_id, now)?;
            }
        }

        // Clear any leftover pending gate cards for this run in ApprovalBroker
        let cleared = self.approvals.cancel_for_workflow(run_id);
        let allowed = !matches!(decision, WorkflowGateDecision::Cancel);
        for old in cleared {
            self.emit_event(
                "approval-resolved",
                json!({
                    "approvalId": old.approval_id,
                    "taskId": old.task_id,
                    "workflowRunId": old.workflow_run_id,
                    "workflowStepId": old.workflow_step_id,
                    "allowed": allowed,
                    "allowTask": false,
                }),
            );
        }

        self.notify_gate_waiters(run_id, step_id, decision);
        self.emit_workflow_run_updated(&run);
        Ok(run)
    }

    fn apply_gate_approve(
        &self,
        run: &mut WorkflowRun,
        step_idx: usize,
        step_id: &str,
        now: i64,
    ) -> Result<(), String> {
        let next_status = next_status_after_gate_approval(&run.steps[step_idx].kind);
        run.steps[step_idx].status = WorkflowStepStatus::Running;
        run.steps[step_idx].updated_at = now;
        run.status = next_status;
        run.updated_at = now;

        self.db
            .update_workflow_step(&run.steps[step_idx])
            .map_err(|e| format!("更新闸门步骤状态失败: {}", e))?;
        self.db
            .update_workflow_run(run)
            .map_err(|e| format!("更新工作流状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            run.steps[step_idx].linked_task_id.as_deref(),
            "workflow_gate_approved",
            &run.id,
            run.status.as_str(),
            &format!("step_id={}", step_id),
        );
        Ok(())
    }

    fn apply_gate_edit_and_continue(
        &self,
        run: &mut WorkflowRun,
        project: &Project,
        step_idx: usize,
        step_id: &str,
        overrides: &Value,
        now: i64,
    ) -> Result<(), String> {
        // Apply safe overrides (explicit command override or template parameter interpolation)
        let updated_command = if let Some(raw_cmd) = overrides
            .get("command")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw_cmd.to_string())
        } else if let Some(ref existing_cmd) = run.steps[step_idx].command {
            Some(interpolate_command_template(existing_cmd, Some(overrides))?)
        } else {
            None
        };

        if let Some(ref cmd) = updated_command {
            let guard = self.diagnostics_service.evaluate_command_guardrail(
                run.steps[step_idx].linked_task_id.as_deref(),
                Some(&project.id),
                "workflow_gate_override",
                cmd,
                Path::new(&project.path),
            );
            if let GuardrailDecision::Block {
                rule_id, reason, ..
            } = guard
            {
                return Err(format!(
                    "安全护栏已拦截闸门修改后的命令 [{}]: {}",
                    rule_id, reason
                ));
            }
        }

        let next_status = next_status_after_gate_approval(&run.steps[step_idx].kind);
        if let Some(cmd) = updated_command {
            run.steps[step_idx].command = Some(cmd);
        }
        let override_keys: Vec<String> = overrides
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        run.steps[step_idx].summary = Some(format!(
            "已应用用户参数修改并放行（字段：{}）",
            if override_keys.is_empty() {
                "无".to_string()
            } else {
                override_keys.join(", ")
            }
        ));
        run.steps[step_idx].status = WorkflowStepStatus::Running;
        run.steps[step_idx].updated_at = now;
        run.status = next_status;
        run.updated_at = now;

        self.db
            .update_workflow_step(&run.steps[step_idx])
            .map_err(|e| format!("更新闸门修改步骤失败: {}", e))?;
        self.db
            .update_workflow_run(run)
            .map_err(|e| format!("更新工作流状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            run.steps[step_idx].linked_task_id.as_deref(),
            "workflow_gate_edit_and_continue",
            &run.id,
            run.status.as_str(),
            &format!("step_id={} override_keys={:?}", step_id, override_keys),
        );
        Ok(())
    }

    fn apply_gate_cancel(
        &self,
        run: &mut WorkflowRun,
        step_id: &str,
        now: i64,
    ) -> Result<(), String> {
        for step in &mut run.steps {
            if step.id == step_id
                || matches!(
                    step.status,
                    WorkflowStepStatus::Pending
                        | WorkflowStepStatus::Running
                        | WorkflowStepStatus::AwaitingGate
                )
            {
                step.status = WorkflowStepStatus::Cancelled;
                step.updated_at = now;
                self.db
                    .update_workflow_step(step)
                    .map_err(|e| format!("更新步骤取消状态失败: {}", e))?;
            }
        }
        run.status = WorkflowRunStatus::Cancelled;
        run.updated_at = now;
        self.db
            .update_workflow_run(run)
            .map_err(|e| format!("更新工作流取消状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            None,
            "workflow_gate_cancelled",
            &run.id,
            "cancelled",
            &format!("step_id={}", step_id),
        );
        Ok(())
    }
}

fn next_status_after_gate_approval(kind: &WorkflowStepKind) -> WorkflowRunStatus {
    match kind {
        WorkflowStepKind::ReleaseCheckpoint | WorkflowStepKind::Deliver => {
            WorkflowRunStatus::Delivering
        }
        WorkflowStepKind::VerifyGate => WorkflowRunStatus::Verifying,
        _ => WorkflowRunStatus::Running,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::setup_test_env;
    use super::super::WorkflowStepSpec;
    use super::*;
    use crate::models::{AutonomyLevel, WorkflowFailurePolicy};
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test]
    async fn test_request_workflow_gate_awaits_approve_and_cancel_cleanly() {
        let (dir, _db, _host, orch, proj) = setup_test_env(AutonomyLevel::HandsFree, "turbo");

        let run = orch
            .start_workflow_run(
                &proj.id,
                None,
                "Release v2.0",
                vec![WorkflowStepSpec {
                    name: "Tag & publish".into(),
                    kind: WorkflowStepKind::ReleaseCheckpoint,
                    linked_task_id: None,
                    linked_team_id: None,
                    on_failure: WorkflowFailurePolicy::Pause,
                    max_retries: Some(0),
                    command: Some("echo release-v2".into()),
                    irreversible: true,
                    summary: None,
                }],
                None,
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::AwaitingGate);
        let step_id = run.steps[0].id.clone();

        // Spawn async gate request waiter and resolve with Approve
        let orch_bg = Arc::clone(&orch);
        let run_id_bg = run.id.clone();
        let step_id_bg = step_id.clone();
        let waiter = tokio::spawn(async move {
            orch_bg
                .request_workflow_gate(&run_id_bg, &step_id_bg, "Confirm v2.0", json!({"v": "2.0"}))
                .await
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        let updated = orch
            .apply_workflow_gate_decision(&run.id, &step_id, &WorkflowGateDecision::Approve)
            .unwrap();
        assert_eq!(updated.status, WorkflowRunStatus::Delivering);

        let decision = waiter.await.unwrap().unwrap();
        assert_eq!(decision, WorkflowGateDecision::Approve);

        // Now test Cancel path on a second workflow
        let run2 = orch
            .start_workflow_run(
                &proj.id,
                None,
                "Release v2.1",
                vec![WorkflowStepSpec {
                    name: "Publish".into(),
                    kind: WorkflowStepKind::ReleaseCheckpoint,
                    linked_task_id: None,
                    linked_team_id: None,
                    on_failure: WorkflowFailurePolicy::Pause,
                    max_retries: Some(0),
                    command: Some("echo release-v2.1".into()),
                    irreversible: true,
                    summary: None,
                }],
                None,
            )
            .unwrap();
        let step2_id = run2.steps[0].id.clone();
        let cancelled = orch
            .apply_workflow_gate_decision(&run2.id, &step2_id, &WorkflowGateDecision::Cancel)
            .unwrap();
        assert_eq!(cancelled.status, WorkflowRunStatus::Cancelled);
        assert_eq!(cancelled.steps[0].status, WorkflowStepStatus::Cancelled);
        assert!(orch.approvals.list_pending().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
