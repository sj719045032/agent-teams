//! Persisted `WorkflowRun` state machine lifecycle: start, pause, resume, cancel, step advancement,
//! and startup recovery delegation.

use super::{
    active_run_status_for_step, truncate_tail_utf8, WorkflowService, WorkflowStepOutcome,
    WorkflowStepSpec,
};
use crate::models::{
    WorkflowFailurePolicy, WorkflowRun, WorkflowRunStatus, WorkflowStep, WorkflowStepKind,
    WorkflowStepStatus,
};
use crate::services::send_native_notification_if_enabled;
use chrono::Utc;
use serde_json::{json, Value};
use uuid::Uuid;

impl WorkflowService {
    /// Creates and persists a new multi-stage `WorkflowRun` with its ordered `WorkflowStep`s.
    ///
    /// Snapshots the project's effective `AutonomyLevel` and `max_auto_orchestrator_hops`
    /// at creation time, persists atomically in SQLite, writes an audit log entry, and emits
    /// `"workflow-run-updated"`. If step 0 is itself a `ReleaseCheckpoint` or marked
    /// `irreversible`, immediately enters `AwaitingGate` and registers a `workflow_gate` card.
    pub fn start_workflow_run(
        &self,
        project_id: &str,
        session_id: Option<&str>,
        goal: &str,
        steps: Vec<WorkflowStepSpec>,
        runbook_id: Option<&str>,
    ) -> Result<WorkflowRun, String> {
        let trimmed_goal = goal.trim();
        if trimmed_goal.is_empty() {
            return Err("工作流目标不能为空".to_string());
        }
        if steps.is_empty() {
            return Err("工作流至少需要包含 1 个步骤".to_string());
        }

        let mut wf_context_texts: Vec<&str> = Vec::with_capacity(steps.len() + 1);
        wf_context_texts.push(trimmed_goal);
        for spec in &steps {
            wf_context_texts.push(spec.name.as_str());
        }
        let project =
            self.resolve_project_for_workflow_with_context(project_id, &wf_context_texts)?;
        let settings = self.db.load_settings().unwrap_or_default();
        let autonomy_level = project
            .autonomy_override
            .unwrap_or(settings.default_autonomy_level);
        let max_hops = settings.max_auto_orchestrator_hops as i64;
        let default_retries = settings.max_auto_verify_retries as i64;

        let now = Utc::now().timestamp_millis();
        let run_id = Uuid::new_v4().to_string();

        let mut built_steps = Vec::with_capacity(steps.len());
        for (idx, spec) in steps.into_iter().enumerate() {
            let name = spec.name.trim().to_string();
            if name.is_empty() {
                return Err(format!("第 {} 个工作流步骤名称不能为空", idx + 1));
            }
            let irreversible = spec.irreversible || spec.kind == WorkflowStepKind::ReleaseCheckpoint;
            let status = if idx == 0 {
                if irreversible {
                    WorkflowStepStatus::AwaitingGate
                } else {
                    WorkflowStepStatus::Running
                }
            } else {
                WorkflowStepStatus::Pending
            };
            let max_retries = spec.max_retries.unwrap_or(default_retries).max(0);
            let mut step = WorkflowStep {
                id: Uuid::new_v4().to_string(),
                workflow_run_id: run_id.clone(),
                step_index: idx as i64,
                name,
                kind: spec.kind,
                status,
                linked_task_id: None,
                linked_team_id: None,
                verification_receipt_id: None,
                on_failure: spec.on_failure,
                retries_used: 0,
                max_retries,
                command: spec
                    .command
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty()),
                irreversible,
                summary: spec.summary,
                created_at: now,
                updated_at: now,
            };
            step.apply_link_override(
                spec.linked_task_id.as_deref(),
                spec.linked_team_id.as_deref(),
            );
            built_steps.push(step);
        }

        let initial_status = active_run_status_for_step(&built_steps[0]);
        let run = WorkflowRun {
            id: run_id.clone(),
            project_id: project.id.clone(),
            session_id: session_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            goal: trimmed_goal.to_string(),
            autonomy_level,
            status: initial_status,
            current_step_index: 0,
            max_hops,
            hops_used: 0,
            checkpoint_policy: autonomy_level.as_str().to_string(),
            runbook_id: runbook_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            created_at: now,
            updated_at: now,
            steps: built_steps,
        };

        self.db
            .create_workflow_run(&run)
            .map_err(|e| format!("持久化工作流失败: {}", e))?;

        let _ = self.db.record_audit_log(
            None,
            "workflow_start",
            &run.id,
            run.status.as_str(),
            &format!(
                "project={} autonomy={} steps={} goal={}",
                project.name,
                run.autonomy_level.as_str(),
                run.steps.len(),
                run.goal
            ),
        );

        self.emit_workflow_run_updated(&run);

        if run.status == WorkflowRunStatus::AwaitingGate {
            let step0 = &run.steps[0];
            let meta = json!({
                "workflowRunId": run.id,
                "workflowStepId": step0.id,
                "stepName": step0.name,
                "stepKind": step0.kind,
                "command": step0.command,
                "irreversible": true,
            });
            self.register_workflow_gate_card_internal(&run, step0, &run.goal, meta);
        }

        Ok(run)
    }

    pub fn get_workflow_run(&self, run_id: &str) -> Result<Option<WorkflowRun>, String> {
        self.db
            .get_workflow_run(run_id)
            .map_err(|e| format!("查询工作流失败: {}", e))
    }

    pub fn list_workflow_runs(&self, project_id: Option<&str>) -> Result<Vec<WorkflowRun>, String> {
        self.db
            .list_workflow_runs(project_id)
            .map_err(|e| format!("列出工作流失败: {}", e))
    }

    /// Pauses an active workflow run (cannot pause already Completed/Cancelled runs).
    pub fn pause_workflow_run(&self, run_id: &str) -> Result<WorkflowRun, String> {
        let mut run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        match run.status {
            WorkflowRunStatus::Completed | WorkflowRunStatus::Cancelled => {
                return Err(format!(
                    "工作流已处于终态（{}），无法暂停",
                    run.status.as_str()
                ));
            }
            WorkflowRunStatus::Paused => return Ok(run),
            _ => {}
        }

        run.status = WorkflowRunStatus::Paused;
        run.updated_at = Utc::now().timestamp_millis();
        self.db
            .update_workflow_run(&run)
            .map_err(|e| format!("更新工作流暂停状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            None,
            "workflow_pause",
            &run.id,
            "paused",
            &format!("step_index={}", run.current_step_index),
        );
        self.emit_workflow_run_updated(&run);
        Ok(run)
    }

    /// Resumes a `Paused` workflow run.
    ///
    /// Security invariant: NEVER bypasses `AwaitingGate` — calling `resume_workflow_run`
    /// while a run is waiting at an irreversible gate returns an error, and resuming onto
    /// a `ReleaseCheckpoint` / `irreversible` step re-enters `AwaitingGate`.
    pub fn resume_workflow_run(&self, run_id: &str) -> Result<WorkflowRun, String> {
        let mut run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        match run.status {
            WorkflowRunStatus::Completed | WorkflowRunStatus::Cancelled => {
                return Err(format!(
                    "工作流已处于终态（{}），无法恢复",
                    run.status.as_str()
                ));
            }
            WorkflowRunStatus::AwaitingGate => {
                return Err(
                    "工作流正停在不可逆确认闸门，请先通过闸门卡片明确批准或修改后继续"
                        .to_string(),
                );
            }
            WorkflowRunStatus::Paused => {}
            _ => return Ok(run),
        }

        let idx = run.current_step_index.max(0) as usize;
        if idx >= run.steps.len() {
            run.status = WorkflowRunStatus::Completed;
            run.updated_at = Utc::now().timestamp_millis();
            self.db
                .update_workflow_run(&run)
                .map_err(|e| format!("更新工作流失败: {}", e))?;
            self.emit_workflow_run_updated(&run);
            return Ok(run);
        }

        let now = Utc::now().timestamp_millis();
        let next_run_status = active_run_status_for_step(&run.steps[idx]);
        if next_run_status == WorkflowRunStatus::AwaitingGate {
            run.steps[idx].status = WorkflowStepStatus::AwaitingGate;
        } else {
            run.steps[idx].status = WorkflowStepStatus::Running;
        }
        run.steps[idx].updated_at = now;
        run.status = next_run_status;
        run.updated_at = now;

        self.db
            .update_workflow_step(&run.steps[idx])
            .map_err(|e| format!("更新工作流步骤失败: {}", e))?;
        self.db
            .update_workflow_run(&run)
            .map_err(|e| format!("更新工作流状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            None,
            "workflow_resume",
            &run.id,
            run.status.as_str(),
            &format!("resumed at step_index={}", idx),
        );
        self.emit_workflow_run_updated(&run);

        if run.status == WorkflowRunStatus::AwaitingGate {
            let step = &run.steps[idx];
            let meta = json!({
                "workflowRunId": run.id,
                "workflowStepId": step.id,
                "stepName": step.name,
                "stepKind": step.kind,
                "command": step.command,
                "irreversible": true,
            });
            self.register_workflow_gate_card_internal(&run, step, &run.goal, meta);
        }

        Ok(run)
    }

    /// Cancels a workflow run and clears any pending `workflow_gate` approvals & waiters.
    pub fn cancel_workflow_run(&self, run_id: &str) -> Result<WorkflowRun, String> {
        let mut run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        if run.status == WorkflowRunStatus::Completed {
            return Err("已完成的工作流无法取消".to_string());
        }

        let cancelled_gates = self.approvals.cancel_for_workflow(run_id);
        for old in cancelled_gates {
            self.emit_event(
                "approval-resolved",
                json!({
                    "approvalId": old.approval_id,
                    "taskId": old.task_id,
                    "workflowRunId": old.workflow_run_id,
                    "workflowStepId": old.workflow_step_id,
                    "allowed": false,
                    "allowTask": false,
                }),
            );
        }
        self.cancel_all_gate_waiters_for_run(run_id);

        let now = Utc::now().timestamp_millis();
        for step in &mut run.steps {
            if matches!(
                step.status,
                WorkflowStepStatus::Pending
                    | WorkflowStepStatus::Running
                    | WorkflowStepStatus::AwaitingGate
            ) {
                step.status = WorkflowStepStatus::Cancelled;
                step.updated_at = now;
                self.db
                    .update_workflow_step(step)
                    .map_err(|e| format!("更新工作流步骤取消状态失败: {}", e))?;
            }
        }

        run.status = WorkflowRunStatus::Cancelled;
        run.updated_at = now;
        self.db
            .update_workflow_run(&run)
            .map_err(|e| format!("更新工作流取消状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            None,
            "workflow_cancel",
            &run.id,
            "cancelled",
            &format!("cancelled at step_index={}", run.current_step_index),
        );
        self.emit_workflow_run_updated(&run);
        Ok(run)
    }

    /// Advances a `WorkflowRun` upon completion or failure of `step_index`.
    ///
    /// Enforces:
    /// - Legal state transitions (`Running -> Verifying -> Delivering -> AwaitingGate -> Completed/Paused/Cancelled`)
    /// - Failure policies (`Retry` within `retries_used < max_retries`, `Escalate`, `Pause`)
    /// - **HARD 90/10 INVARIANT**: Whenever the next step has `kind == ReleaseCheckpoint` OR
    ///   `irreversible == true`, unconditionally transitions to `AwaitingGate` and registers a
    ///   `workflow_gate` approval card — NEVER bypassable even in `HandsFree` + `Turbo`!
    pub fn advance_workflow_step(
        &self,
        run_id: &str,
        step_index: usize,
        outcome: WorkflowStepOutcome,
    ) -> Result<WorkflowRun, String> {
        let mut run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        match run.status {
            WorkflowRunStatus::Completed
            | WorkflowRunStatus::Cancelled
            | WorkflowRunStatus::Paused => {
                return Err(format!(
                    "工作流当前状态为 {}，无法推进步骤",
                    run.status.as_str()
                ));
            }
            WorkflowRunStatus::AwaitingGate => {
                return Err(
                    "工作流正等待不可逆闸门确认，必须先通过闸门决策接口放行后才能推进"
                        .to_string(),
                );
            }
            WorkflowRunStatus::Running
            | WorkflowRunStatus::Verifying
            | WorkflowRunStatus::Delivering => {}
        }

        if step_index >= run.steps.len() {
            return Err(format!(
                "步骤索引 {} 超出范围（共 {} 步）",
                step_index,
                run.steps.len()
            ));
        }
        if step_index as i64 != run.current_step_index {
            return Err(format!(
                "非法步骤推进：当前步骤为 {}，不能直接推进步骤 {}",
                run.current_step_index, step_index
            ));
        }

        let now = Utc::now().timestamp_millis();
        let register_gate_for_idx = match outcome {
            WorkflowStepOutcome::Passed {
                summary,
                linked_task_id,
                linked_team_id,
                verification_receipt_id,
            } => self.apply_step_passed(
                &mut run,
                step_index,
                summary,
                linked_task_id,
                linked_team_id,
                verification_receipt_id,
                now,
            )?,
            WorkflowStepOutcome::Skipped { reason } => {
                self.apply_step_skipped(&mut run, step_index, reason, now)?
            }
            WorkflowStepOutcome::Failed {
                error,
                linked_task_id,
                linked_team_id,
                verification_receipt_id,
            } => {
                self.apply_step_failed(
                    &mut run,
                    step_index,
                    error,
                    linked_task_id,
                    linked_team_id,
                    verification_receipt_id,
                    now,
                )?;
                None
            }
        };

        self.emit_workflow_run_updated(&run);

        if let Some(gate_idx) = register_gate_for_idx {
            self.register_gate_card_after_transition(&run, gate_idx);
        }

        Ok(run)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_step_passed(
        &self,
        run: &mut WorkflowRun,
        step_index: usize,
        summary: Option<String>,
        linked_task_id: Option<String>,
        linked_team_id: Option<String>,
        verification_receipt_id: Option<String>,
        now: i64,
    ) -> Result<Option<usize>, String> {
        let step = &mut run.steps[step_index];
        step.status = WorkflowStepStatus::Passed;
        if let Some(s) = summary {
            step.summary = Some(s);
        }
        step.apply_link_override(linked_task_id.as_deref(), linked_team_id.as_deref());
        if let Some(rid) = verification_receipt_id {
            step.verification_receipt_id = Some(rid);
        }
        step.updated_at = now;
        self.db
            .update_workflow_step(step)
            .map_err(|e| format!("更新工作流步骤失败: {}", e))?;

        let gate_idx = self.advance_cursor_to_next_step(run, step_index, now)?;
        self.db
            .update_workflow_run(run)
            .map_err(|e| format!("更新工作流状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            run.steps[step_index].linked_task_id.as_deref(),
            "workflow_step_passed",
            &run.id,
            run.status.as_str(),
            &format!("step={} -> status={}", step_index, run.status.as_str()),
        );
        Ok(gate_idx)
    }

    fn apply_step_skipped(
        &self,
        run: &mut WorkflowRun,
        step_index: usize,
        reason: Option<String>,
        now: i64,
    ) -> Result<Option<usize>, String> {
        let step = &mut run.steps[step_index];
        step.status = WorkflowStepStatus::Skipped;
        if let Some(r) = reason {
            step.summary = Some(r);
        }
        step.updated_at = now;
        self.db
            .update_workflow_step(step)
            .map_err(|e| format!("更新跳过步骤失败: {}", e))?;

        let gate_idx = self.advance_cursor_to_next_step(run, step_index, now)?;
        self.db
            .update_workflow_run(run)
            .map_err(|e| format!("更新工作流状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            None,
            "workflow_step_skipped",
            &run.id,
            run.status.as_str(),
            &format!("step={}", step_index),
        );
        Ok(gate_idx)
    }

    fn advance_cursor_to_next_step(
        &self,
        run: &mut WorkflowRun,
        step_index: usize,
        now: i64,
    ) -> Result<Option<usize>, String> {
        let next_idx = step_index + 1;
        if next_idx >= run.steps.len() {
            run.status = WorkflowRunStatus::Completed;
            run.updated_at = now;
            return Ok(None);
        }

        run.current_step_index = next_idx as i64;
        let next_step = &mut run.steps[next_idx];
        let next_run_status = active_run_status_for_step(next_step);
        let gate_idx = if next_run_status == WorkflowRunStatus::AwaitingGate {
            // HARD 90/10 INVARIANT: never bypass ReleaseCheckpoint / irreversible steps
            // regardless of AutonomyLevel::HandsFree or PermissionMode::Turbo.
            next_step.status = WorkflowStepStatus::AwaitingGate;
            Some(next_idx)
        } else {
            next_step.status = WorkflowStepStatus::Running;
            None
        };
        next_step.updated_at = now;
        self.db
            .update_workflow_step(next_step)
            .map_err(|e| format!("更新下一步骤失败: {}", e))?;
        run.status = next_run_status;
        run.updated_at = now;
        Ok(gate_idx)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_step_failed(
        &self,
        run: &mut WorkflowRun,
        step_index: usize,
        error: String,
        linked_task_id: Option<String>,
        linked_team_id: Option<String>,
        verification_receipt_id: Option<String>,
        now: i64,
    ) -> Result<(), String> {
        let step = &mut run.steps[step_index];
        step.summary = Some(error.clone());
        step.apply_link_override(linked_task_id.as_deref(), linked_team_id.as_deref());
        if let Some(rid) = verification_receipt_id {
            step.verification_receipt_id = Some(rid);
        }
        step.updated_at = now;

        let audit_action = match step.on_failure {
            WorkflowFailurePolicy::Retry if step.retries_used < step.max_retries => {
                step.retries_used += 1;
                step.status = WorkflowStepStatus::Running;
                run.status = active_run_status_for_step(step);
                "workflow_step_retry"
            }
            WorkflowFailurePolicy::Retry => {
                step.status = WorkflowStepStatus::Failed;
                run.status = WorkflowRunStatus::Paused;
                "workflow_step_retry_exhausted"
            }
            WorkflowFailurePolicy::Escalate => {
                step.status = WorkflowStepStatus::Failed;
                run.status = WorkflowRunStatus::Paused;
                "workflow_step_escalated"
            }
            WorkflowFailurePolicy::Pause => {
                step.status = WorkflowStepStatus::Failed;
                run.status = WorkflowRunStatus::Paused;
                "workflow_step_paused"
            }
        };
        let step_name = step.name.clone();
        let step_linked_task = step.linked_task_id.clone();
        let retries_used = step.retries_used;
        let max_retries = step.max_retries;
        let should_notify_escalation = audit_action == "workflow_step_escalated";

        self.db
            .update_workflow_step(step)
            .map_err(|e| format!("更新失败步骤状态失败: {}", e))?;
        run.updated_at = now;
        self.db
            .update_workflow_run(run)
            .map_err(|e| format!("更新工作流状态失败: {}", e))?;

        let _ = self.db.record_audit_log(
            step_linked_task.as_deref(),
            audit_action,
            &run.id,
            run.status.as_str(),
            &format!(
                "step={} retries={}/{} error={}",
                step_index,
                retries_used,
                max_retries,
                truncate_tail_utf8(&error, 512)
            ),
        );

        if should_notify_escalation {
            send_native_notification_if_enabled(
                &self.db,
                self.host.as_ref(),
                &format!("工作流需要介入 · {}", step_name),
                &truncate_tail_utf8(&error, 200),
            );
        }
        Ok(())
    }

    fn register_gate_card_after_transition(&self, run: &WorkflowRun, gate_idx: usize) {
        let gate_step = &run.steps[gate_idx];
        let completed_summaries: Vec<Value> = run.steps[..gate_idx]
            .iter()
            .map(|s| {
                json!({
                    "stepIndex": s.step_index,
                    "name": s.name,
                    "kind": s.kind,
                    "status": s.status,
                    "summary": s.summary,
                    "verificationReceiptId": s.verification_receipt_id,
                })
            })
            .collect();
        let meta = json!({
            "workflowRunId": run.id,
            "workflowStepId": gate_step.id,
            "stepName": gate_step.name,
            "stepKind": gate_step.kind,
            "command": gate_step.command,
            "irreversible": true,
            "completedSteps": completed_summaries,
        });
        let detail = gate_step
            .command
            .as_deref()
            .map(|c| format!("前置步骤已全部通过，即将执行不可逆步骤「{}」：{}", gate_step.name, c))
            .unwrap_or_else(|| format!("前置步骤已全部通过，等待确认放行「{}」", gate_step.name));
        self.register_workflow_gate_card_internal(run, gate_step, &detail, meta);
    }

    /// Crash-safe startup recovery: delegates to `StartupRecoveryService` to scan persisted
    /// SQLite `WorkflowRun`s (`Running | Verifying | Delivering` and `AwaitingGate`) and converge
    /// them idempotently without losing passed steps or bypassing irreversible gates.
    pub fn recover_interrupted_workflows(&self) -> Result<Vec<WorkflowRun>, String> {
        self.recovery.recover_interrupted_workflows()
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::setup_test_env;
    use super::*;
    use crate::models::AutonomyLevel;

    #[tokio::test]
    async fn test_workflow_state_machine_full_lifecycle_retries_escalation_and_recovery() {
        let (dir, db, host, orch, proj) = setup_test_env(AutonomyLevel::Milestone, "auto");

        // 1. Start workflow: Implement -> VerifyGate (Retry) -> Deliver (Escalate)
        let run = orch
            .start_workflow_run(
                &proj.id,
                Some("sess-1"),
                "Implement auth fix and ship",
                vec![
                    WorkflowStepSpec {
                        name: "Implement fix".into(),
                        kind: WorkflowStepKind::Implement,
                        linked_task_id: Some("t-impl".into()),
                        linked_team_id: None,
                        on_failure: WorkflowFailurePolicy::Pause,
                        max_retries: Some(0),
                        command: None,
                        irreversible: false,
                        summary: None,
                    },
                    WorkflowStepSpec {
                        name: "Run verification gate".into(),
                        kind: WorkflowStepKind::VerifyGate,
                        linked_task_id: None,
                        linked_team_id: None,
                        on_failure: WorkflowFailurePolicy::Retry,
                        max_retries: Some(2),
                        command: None,
                        irreversible: false,
                        summary: None,
                    },
                    WorkflowStepSpec {
                        name: "Deliver changes".into(),
                        kind: WorkflowStepKind::Deliver,
                        linked_task_id: None,
                        linked_team_id: None,
                        on_failure: WorkflowFailurePolicy::Escalate,
                        max_retries: Some(0),
                        command: None,
                        irreversible: false,
                        summary: None,
                    },
                ],
                None,
            )
            .unwrap();

        assert_eq!(run.status, WorkflowRunStatus::Running);
        assert_eq!(run.autonomy_level, AutonomyLevel::Milestone);
        assert_eq!(run.max_hops, 6);
        assert_eq!(run.steps.len(), 3);
        assert_eq!(run.steps[0].status, WorkflowStepStatus::Running);
        assert_eq!(run.steps[1].status, WorkflowStepStatus::Pending);
        assert!(host.event_names().contains(&"workflow-run-updated".to_string()));

        // Out-of-order step advance MUST be rejected
        assert!(orch
            .advance_workflow_step(
                &run.id,
                1,
                WorkflowStepOutcome::Passed {
                    summary: None,
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: None,
                }
            )
            .is_err());

        // 2. Step 0 passes -> transitions to Verifying (step 1)
        let run = orch
            .advance_workflow_step(
                &run.id,
                0,
                WorkflowStepOutcome::Passed {
                    summary: Some("Implemented auth fix".into()),
                    linked_task_id: Some("t-impl".into()),
                    linked_team_id: None,
                    verification_receipt_id: None,
                },
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Verifying);
        assert_eq!(run.current_step_index, 1);
        assert_eq!(run.steps[0].status, WorkflowStepStatus::Passed);
        assert_eq!(run.steps[1].status, WorkflowStepStatus::Running);

        // 3. Step 1 fails twice (within max_retries=2) -> stays Verifying with incremented retries_used
        let run = orch
            .advance_workflow_step(
                &run.id,
                1,
                WorkflowStepOutcome::Failed {
                    error: "test failed #1".into(),
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: Some("rec-1".into()),
                },
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Verifying);
        assert_eq!(run.steps[1].retries_used, 1);
        assert_eq!(run.steps[1].status, WorkflowStepStatus::Running);

        let run = orch
            .advance_workflow_step(
                &run.id,
                1,
                WorkflowStepOutcome::Failed {
                    error: "test failed #2".into(),
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: Some("rec-2".into()),
                },
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Verifying);
        assert_eq!(run.steps[1].retries_used, 2);

        // 3rd failure exhausts budget -> transitions to Paused
        let run = orch
            .advance_workflow_step(
                &run.id,
                1,
                WorkflowStepOutcome::Failed {
                    error: "test failed #3".into(),
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: Some("rec-3".into()),
                },
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Paused);
        assert_eq!(run.steps[1].status, WorkflowStepStatus::Failed);

        // 4. Resume from Paused -> back to Verifying; then pass step 1 -> Delivering (step 2)
        let run = orch.resume_workflow_run(&run.id).unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Verifying);
        assert_eq!(run.steps[1].status, WorkflowStepStatus::Running);

        let run = orch
            .advance_workflow_step(
                &run.id,
                1,
                WorkflowStepOutcome::Passed {
                    summary: Some("All tests green".into()),
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: Some("rec-pass".into()),
                },
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Delivering);
        assert_eq!(run.current_step_index, 2);
        assert_eq!(run.steps[2].status, WorkflowStepStatus::Running);

        // 5. Simulate crash recovery while in Delivering -> safely pauses at step 2 keeping steps 0..1 Passed
        let recovered = orch.recover_interrupted_workflows().unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id, run.id);
        assert_eq!(recovered[0].status, WorkflowRunStatus::Paused);
        assert_eq!(recovered[0].steps[0].status, WorkflowStepStatus::Passed);
        assert_eq!(recovered[0].steps[1].status, WorkflowStepStatus::Passed);
        assert_eq!(recovered[0].steps[2].status, WorkflowStepStatus::Pending);

        // Reload directly from SQLite to confirm persistence
        let reloaded = db.get_workflow_run(&run.id).unwrap().unwrap();
        assert_eq!(reloaded.status, WorkflowRunStatus::Paused);

        // Resume and complete step 2 -> Completed
        let run = orch.resume_workflow_run(&run.id).unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Delivering);
        let run = orch
            .advance_workflow_step(
                &run.id,
                2,
                WorkflowStepOutcome::Passed {
                    summary: Some("Merged cleanly".into()),
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: None,
                },
            )
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::Completed);
        assert!(orch.pause_workflow_run(&run.id).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
