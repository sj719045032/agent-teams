//! Non-blocking deterministic post-task and post-team governance:
//! verification gate execution, bounded verification self-heal retries, and policy-driven
//! auto-delivery vs milestone delivery gating.

use super::policy::{
    decide_post_task_action, effective_autonomy_level, PostTaskContext, PostTaskDirective,
    PostTaskReceiptSnapshot,
};
use super::prompt::build_verify_retry_prompt;
use super::ContinuationService;
use crate::logging;
use crate::models::{AppSettings, Task, TaskStatus, Team, TeamStatus};
use crate::services::delivery_service::DeliveryRuntime;
use crate::services::report_batch::{PostTaskOutcomeSummary, SystemCallbackEvent};
use std::sync::Arc;

#[derive(Default)]
struct TeamGovernanceAccumulator {
    delivered_notes: Vec<String>,
    milestone_notes: Vec<String>,
    downgraded_notes: Vec<String>,
    blocked_notes: Vec<String>,
    failed_notes: Vec<String>,
    last_receipt_id: Option<String>,
    any_verified_passed: bool,
    any_verified_failed: bool,
}

impl TeamGovernanceAccumulator {
    fn format_extra_section(&self) -> String {
        let mut sections: Vec<String> = Vec::new();
        if !self.delivered_notes.is_empty() {
            sections.push(format!(
                "[自动交付完成]\n{}",
                self.delivered_notes.join("\n")
            ));
        }
        if !self.milestone_notes.is_empty() {
            sections.push(format!(
                "[验证门禁已通过，待交付验收]\n{}",
                self.milestone_notes.join("\n")
            ));
        }
        if !self.downgraded_notes.is_empty() {
            sections.push(format!(
                "[自动交付降级保留 Worktree]\n{}",
                self.downgraded_notes.join("\n")
            ));
        }
        if !self.blocked_notes.is_empty() {
            sections.push(format!(
                "[自动交付受阻（Worktree 已保留）]\n{}",
                self.blocked_notes.join("\n")
            ));
        }
        if !self.failed_notes.is_empty() {
            sections.push(format!(
                "[验证门禁未通过]\n{}",
                self.failed_notes.join("\n")
            ));
        }
        if sections.is_empty() {
            String::new()
        } else {
            format!("\n\n{}", sections.join("\n\n"))
        }
    }
}

/// Unified verification-stage outcome shared by standalone tasks and writable team members
/// so both execute the exact same `decide_post_task_action -> run_task_verification` pipeline.
enum TaskVerificationStageOutcome {
    AbortedSuperseded,
    VerificationExecError(String),
    Resolved {
        directive: PostTaskDirective,
        verify_cmd: Option<String>,
        fresh_receipt_id: Option<String>,
    },
}

/// Phase-1 control flow for team post-completion verification across writable members.
enum TeamVerifyStepFlow {
    /// Continue verifying remaining writable members.
    Continue,
    /// Stop Phase 1 early (e.g., retry dispatch failed and team rolled back to `Paused`)
    /// and proceed directly to Phase 2 / board summary / callback reporting.
    StopAndReport,
    /// Abort silently without emitting a callback (team superseded externally or retry dispatched).
    AbortSilently,
}

impl ContinuationService {
    /// Spawns non-blocking deterministic post-task governance (`decide_post_task_action` ->
    /// `run_task_verification` -> bounded `RetryVerificationFailure` self-heal ->
    /// `HandsFree` `auto_deliver_task_by_policy` / `Milestone` delivery gate) off the worker
    /// event loop so other concurrent workers are never stalled.
    pub(crate) fn spawn_post_task_governance_and_notify(
        self: &Arc<Self>,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
    ) {
        self.continuation.begin_settlement_in_flight(&task.id);
        let svc = Arc::clone(self);
        self.runtime.spawn(async move {
            svc.run_post_task_governance_and_notify(
                delivery_runtime,
                task,
                base_detail,
                has_auto_promoted_downstream,
            )
            .await;
        });
    }

    /// Single-source-of-truth verification evaluation shared by standalone tasks and writable
    /// team members (`build_task_post_context` -> `decide_post_task_action` ->
    /// `VerificationService::run_task_verification` -> re-decision + consistent step text updates).
    async fn evaluate_task_verification_stage<F>(
        &self,
        task: &Task,
        settings: &AppSettings,
        forced_code_changes: Option<bool>,
        still_settled: F,
    ) -> TaskVerificationStageOutcome
    where
        F: Fn() -> bool,
    {
        let (verify_cmd, mut ctx) = self
            .build_task_post_context(task, settings, forced_code_changes)
            .await;
        if forced_code_changes == Some(true) {
            ctx.task_failed_or_stopped = false;
        }
        let mut directive = decide_post_task_action(&ctx);
        let is_team_member = task.team_id.is_some();

        if directive == PostTaskDirective::RunVerification {
            self.update_settled_task_step_text(
                &task.id,
                is_team_member,
                "正在执行确定性验证门禁...",
            );

            match self.verification_service.run_task_verification(&task.id).await {
                Ok(receipt) => {
                    if !still_settled() {
                        return TaskVerificationStageOutcome::AbortedSuperseded;
                    }
                    ctx.fresh_receipt = Some(PostTaskReceiptSnapshot {
                        receipt_id: receipt.id,
                        passed: receipt.passed,
                        output_tail: receipt.output_tail,
                    });
                    directive = decide_post_task_action(&ctx);
                }
                Err(err_msg) => {
                    if !still_settled() {
                        return TaskVerificationStageOutcome::AbortedSuperseded;
                    }
                    self.update_settled_task_step_text(
                        &task.id,
                        is_team_member,
                        "验证门禁执行异常，待人工处理",
                    );
                    return TaskVerificationStageOutcome::VerificationExecError(err_msg);
                }
            }
        }

        match &directive {
            PostTaskDirective::PauseVerificationExhausted { .. } => {
                self.update_settled_task_step_text(
                    &task.id,
                    is_team_member,
                    "验证门禁未通过（重试耗尽，待人工处理）",
                );
            }
            PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id }
                if receipt_id.is_some() =>
            {
                self.update_settled_task_step_text(
                    &task.id,
                    is_team_member,
                    "验证门禁已通过，待交付验收",
                );
            }
            _ => {}
        }

        let fresh_receipt_id = ctx.fresh_receipt.as_ref().map(|r| r.receipt_id.clone());
        TaskVerificationStageOutcome::Resolved {
            directive,
            verify_cmd,
            fresh_receipt_id,
        }
    }

    fn update_settled_task_step_text(&self, task_id: &str, is_team_member: bool, step_text: &str) {
        let _ = self.db.update_task_status_if(
            task_id,
            &[TaskStatus::Done.as_str()],
            TaskStatus::Done.as_str(),
            Some(step_text),
            None,
            None,
            None,
        );
        self.emit_task_updated(task_id);
        if is_team_member {
            self.emit_teams_changed();
        }
    }

    fn is_task_still_done_and_idle(&self, task_id: &str) -> bool {
        self.db
            .get_task(task_id)
            .ok()
            .flatten()
            .map(|cur| {
                cur.has_status(TaskStatus::Done)
                    && self.workers.runtime_activity(task_id).is_none()
            })
            .unwrap_or(false)
    }

    /// Runs deterministic post-task governance for a single settled standalone task and emits
    /// the resulting `SystemCallbackEvent` (unless a bounded verification self-heal retry was
    /// automatically dispatched to the worker).
    pub async fn run_post_task_governance_and_notify(
        &self,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
    ) {
        let settings = self.db.load_settings().unwrap_or_default();
        let stage = self
            .evaluate_task_verification_stage(&task, &settings, None, || {
                self.is_task_still_done_and_idle(&task.id)
            })
            .await;

        let (directive, verify_cmd, fresh_receipt_id) = match stage {
            TaskVerificationStageOutcome::AbortedSuperseded => {
                self.continuation.end_settlement_in_flight(&task.id);
                return;
            }
            TaskVerificationStageOutcome::VerificationExecError(err_msg) => {
                let outcome = PostTaskOutcomeSummary {
                    verification_passed: Some(false),
                    delivery_blocked_reason: Some(err_msg.clone()),
                    ..Default::default()
                };
                let detail = format!("{}\n\n[验证门禁执行异常]\n{}", base_detail, err_msg);
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "verification_failed",
                        detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream)
                    .with_post_task_outcome(outcome),
                );
                return;
            }
            TaskVerificationStageOutcome::Resolved {
                directive,
                verify_cmd,
                fresh_receipt_id,
            } => (directive, verify_cmd, fresh_receipt_id),
        };

        match directive {
            PostTaskDirective::PassiveReport | PostTaskDirective::RunVerification => {
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        TaskStatus::Done.as_str(),
                        base_detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream),
                );
            }
            PostTaskDirective::RetryVerificationFailure {
                attempt,
                max_retries,
                failure_tail,
            } => {
                self.handle_post_task_verify_retry(
                    task,
                    base_detail,
                    verify_cmd.as_deref(),
                    fresh_receipt_id,
                    attempt,
                    max_retries,
                    failure_tail,
                );
            }
            PostTaskDirective::PauseVerificationExhausted { failure_tail } => {
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: fresh_receipt_id,
                    verification_passed: Some(false),
                    ..Default::default()
                };
                let detail = format!(
                    "{}\n\n[验证门禁未通过（已达最大自动重试上限）]\n{}",
                    base_detail,
                    failure_tail.chars().take(1200).collect::<String>()
                );
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "verification_failed",
                        detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_post_task_outcome(outcome),
                );
            }
            PostTaskDirective::AutoDeliverByPolicy => {
                self.handle_post_task_auto_deliver(
                    delivery_runtime.as_ref(),
                    task,
                    base_detail,
                    has_auto_promoted_downstream,
                    fresh_receipt_id,
                )
                .await;
            }
            PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id } => {
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: receipt_id.clone(),
                    verification_passed: receipt_id.as_ref().map(|_| true),
                    ..Default::default()
                };
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        TaskStatus::Done.as_str(),
                        base_detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream)
                    .with_post_task_outcome(outcome),
                );
            }
        }
    }

    async fn build_task_post_context(
        &self,
        task: &Task,
        settings: &AppSettings,
        forced_code_changes: Option<bool>,
    ) -> (Option<String>, PostTaskContext) {
        let project = self.db.get_project(&task.project_id).ok().flatten();
        let autonomy = effective_autonomy_level(settings, project.as_ref());
        let delivery_policy = project
            .as_ref()
            .map(|p| p.delivery_policy)
            .unwrap_or_default();
        let verify_cmd = project
            .as_ref()
            .and_then(|p| p.verify_command.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Offload blocking Git workspace baseline & freshness subprocess checks off Tokio worker threads.
        let verification_service = Arc::clone(&self.verification_service);
        let task_clone = task.clone();
        let has_verify_cmd = verify_cmd.is_some();
        let (has_code_changes, initial_fresh) = tokio::task::spawn_blocking(move || {
            let changed = forced_code_changes
                .unwrap_or_else(|| verification_service.task_has_code_changes(&task_clone));
            let fresh = if has_verify_cmd && changed {
                verification_service
                    .check_verification_freshness(&task_clone.id)
                    .ok()
                    .and_then(|(is_fresh, latest, _)| {
                        if is_fresh {
                            latest.map(|r| PostTaskReceiptSnapshot {
                                receipt_id: r.id,
                                passed: r.passed,
                                output_tail: r.output_tail,
                            })
                        } else {
                            None
                        }
                    })
            } else {
                None
            };
            (changed, fresh)
        })
        .await
        .unwrap_or_else(|_| (forced_code_changes.unwrap_or(true), None));

        let ctx = PostTaskContext {
            autonomy,
            delivery_policy,
            has_code_changes,
            has_verify_command: verify_cmd.is_some(),
            task_failed_or_stopped: !task.has_status(TaskStatus::Done),
            fresh_receipt: initial_fresh,
            verify_retries_used: task.verify_retries_used.clamp(0, u8::MAX as i64) as u8,
            max_auto_verify_retries: settings.max_auto_verify_retries,
        };
        (verify_cmd, ctx)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_post_task_verify_retry(
        &self,
        task: Task,
        base_detail: String,
        verify_cmd: Option<&str>,
        fresh_receipt_id: Option<String>,
        attempt: u8,
        max_retries: u8,
        failure_tail: String,
    ) {
        let _ = self.db.increment_task_verify_retries(&task.id);
        let cmd_label = verify_cmd.unwrap_or("verify_command");
        let retry_prompt =
            build_verify_retry_prompt(cmd_label, attempt, max_retries, &failure_tail);
        if let Err(e) = self
            .task_service
            .send_to_task_for_verify_retry(&task.id, retry_prompt)
        {
            logging::warn(
                "post-task-verify",
                &format!("触发任务 {} 验证失败自动修复失败: {}", task.id, e),
            );
            let outcome = PostTaskOutcomeSummary {
                verification_receipt_id: fresh_receipt_id,
                verification_passed: Some(false),
                delivery_blocked_reason: Some(format!("自动触发修复重试失败: {}", e)),
                ..Default::default()
            };
            let detail = format!(
                "{}\n\n[验证门禁未通过（自动自愈派发失败）]\n{}",
                base_detail, failure_tail
            );
            let entity_id = task.id.clone();
            self.send_in_flight_callback(
                &entity_id,
                SystemCallbackEvent::new(
                    task.id,
                    task.project_name,
                    task.title,
                    "verification_failed",
                    detail,
                )
                .with_project_id(task.project_id)
                .with_workflow(task.workflow_run_id, task.workflow_step_id)
                .with_post_task_outcome(outcome),
            );
        } else {
            self.continuation.end_settlement_in_flight(&task.id);
        }
    }

    async fn handle_post_task_auto_deliver(
        &self,
        delivery_runtime: &dyn DeliveryRuntime,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
        fresh_receipt_id: Option<String>,
    ) {
        match self.auto_deliver_via_runtime(delivery_runtime, &task.id).await {
            Ok(deliv) if deliv.merged || deliv.pr_url.is_some() => {
                let summary = if deliv.merged {
                    format!(
                        "已通过验证门禁并自动合入主分支、清理 Worktree{}",
                        if deliv.archived { "并归档任务" } else { "" }
                    )
                } else {
                    format!(
                        "已通过验证门禁并自动创建 PR：{}",
                        deliv.pr_url.as_deref().unwrap_or("")
                    )
                };
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: deliv.receipt_id.or(fresh_receipt_id),
                    verification_passed: Some(true),
                    auto_delivered: true,
                    delivery_summary: Some(summary.clone()),
                    ..Default::default()
                };
                let detail = format!("{}\n\n[自动交付结果]\n{}", base_detail, summary);
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "delivered",
                        detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream)
                    .with_post_task_outcome(outcome),
                );
            }
            Ok(deliv) => {
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: deliv.receipt_id.or(fresh_receipt_id),
                    verification_passed: Some(true),
                    delivery_downgraded_reason: deliv.downgraded_reason.clone(),
                    ..Default::default()
                };
                let detail = match deliv.downgraded_reason {
                    Some(reason) => {
                        format!("{}\n\n[自动交付降级保留 Worktree]\n{}", base_detail, reason)
                    }
                    None => base_detail,
                };
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        TaskStatus::Done.as_str(),
                        detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream)
                    .with_post_task_outcome(outcome),
                );
            }
            Err(err_msg) => {
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: fresh_receipt_id,
                    verification_passed: Some(true),
                    delivery_blocked_reason: Some(err_msg.clone()),
                    ..Default::default()
                };
                let detail = format!(
                    "{}\n\n[自动交付受阻（Worktree 已保留，可能需要先 rebase/解决冲突）]\n{}",
                    base_detail, err_msg
                );
                let entity_id = task.id.clone();
                self.send_in_flight_callback(
                    &entity_id,
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "delivery_blocked",
                        detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_post_task_outcome(outcome),
                );
            }
        }
    }

    /// Spawns non-blocking deterministic post-completion governance for a completed team
    /// (runs verification gate & bounded self-heal / HandsFree auto-delivery on writable
    /// worktree members before emitting the consolidated team callback to Master).
    pub(crate) fn spawn_team_post_completion_governance_and_notify(
        self: &Arc<Self>,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
        team: Team,
        members: Vec<Task>,
        base_detail: String,
    ) {
        self.continuation
            .begin_settlement_in_flight(&format!("team:{}", team.id));
        let svc = Arc::clone(self);
        self.runtime.spawn(async move {
            svc.run_team_post_completion_governance_and_notify(
                delivery_runtime,
                team,
                members,
                base_detail,
            )
            .await;
        });
    }

    pub async fn run_team_post_completion_governance_and_notify(
        &self,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
        team: Team,
        members: Vec<Task>,
        base_detail: String,
    ) {
        let settings = self.db.load_settings().unwrap_or_default();
        let primary_project_id = members
            .iter()
            .find(|m| !m.project_id.trim().is_empty())
            .map(|m| m.project_id.clone());
        let linked_wf = members
            .iter()
            .find(|m| m.workflow_run_id.is_some())
            .map(|m| (m.workflow_run_id.clone(), m.workflow_step_id.clone()));

        let verification_service = Arc::clone(&self.verification_service);
        let done_members: Vec<Task> = members
            .into_iter()
            .filter(|m| m.has_status(TaskStatus::Done))
            .collect();
        let writable_members: Vec<Task> = tokio::task::spawn_blocking(move || {
            done_members
                .into_iter()
                .filter(|m| verification_service.task_has_code_changes(m))
                .collect()
        })
        .await
        .unwrap_or_default();

        let mut acc = TeamGovernanceAccumulator::default();
        let mut auto_deliver_queue: Vec<(Task, Option<String>)> = Vec::new();

        // Phase 1: Deterministic verification & bounded self-heal across ALL writable members
        // BEFORE executing any merge/delivery, ensuring zero partial merges when another member
        // still requires verification retry or fails the gate.
        for member in &writable_members {
            match self
                .verify_writable_team_member(
                    &team,
                    member,
                    &settings,
                    &mut acc,
                    &mut auto_deliver_queue,
                )
                .await
            {
                TeamVerifyStepFlow::Continue => {}
                TeamVerifyStepFlow::StopAndReport => break,
                TeamVerifyStepFlow::AbortSilently => return,
            }
        }

        // Phase 2: Policy-driven auto-delivery for `HandsFree` members once Phase 1 is clean.
        if !auto_deliver_queue.is_empty() {
            if !acc.failed_notes.is_empty() {
                for (member, _) in &auto_deliver_queue {
                    let name = team_member_label(member);
                    acc.downgraded_notes.push(format!(
                        "{}: 同队存在验证未通过成员，暂缓自动交付并保留 Worktree",
                        name
                    ));
                }
            } else {
                for (member, receipt_id) in auto_deliver_queue {
                    // Abort silently only when nothing was delivered yet and the team was
                    // reactivated/superseded externally; if earlier members already delivered,
                    // break so their delivery receipts and callback are NEVER silently dropped.
                    let team_still_settled = self
                        .db
                        .get_team(&team.id)
                        .ok()
                        .flatten()
                        .map(|cur| cur.has_status(TeamStatus::Completed))
                        .unwrap_or(false);
                    if !team_still_settled || !self.is_task_still_done_and_idle(&member.id) {
                        if acc.delivered_notes.is_empty()
                            && acc.milestone_notes.is_empty()
                            && acc.downgraded_notes.is_empty()
                            && acc.blocked_notes.is_empty()
                            && acc.failed_notes.is_empty()
                        {
                            self.continuation
                                .end_settlement_in_flight(&format!("team:{}", team.id));
                            return;
                        }
                        break;
                    }
                    self.deliver_writable_team_member(
                        delivery_runtime.as_ref(),
                        &member,
                        receipt_id,
                        &mut acc,
                    )
                    .await;
                }
            }
        }

        let extra_section = acc.format_extra_section();
        let cb_kind = if !acc.failed_notes.is_empty() {
            "verification_failed"
        } else if !acc.blocked_notes.is_empty() {
            "delivery_blocked"
        } else if !acc.delivered_notes.is_empty()
            && acc.delivered_notes.len() == writable_members.len()
        {
            "delivered"
        } else {
            "team_completed"
        };

        if !extra_section.is_empty() {
            let _ = self.db.append_team_message(
                &team.id,
                None,
                "system",
                &[],
                extra_section.trim(),
                "",
            );
            self.emit_teams_changed();
        }

        let outcome = PostTaskOutcomeSummary {
            verification_receipt_id: acc.last_receipt_id,
            verification_passed: if acc.any_verified_failed {
                Some(false)
            } else if acc.any_verified_passed {
                Some(true)
            } else {
                None
            },
            auto_delivered: !acc.delivered_notes.is_empty(),
            delivery_summary: (!acc.delivered_notes.is_empty())
                .then(|| acc.delivered_notes.join("；")),
            delivery_downgraded_reason: (!acc.downgraded_notes.is_empty())
                .then(|| acc.downgraded_notes.join("；")),
            delivery_blocked_reason: (!acc.blocked_notes.is_empty())
                .then(|| acc.blocked_notes.join("；")),
        };

        let team_entity_id = format!("team:{}", team.id);
        let mut ev = SystemCallbackEvent::new(
            team_entity_id.clone(),
            "协作小队",
            team.title,
            cb_kind,
            format!("{}{}", base_detail, extra_section),
        )
        .with_team_id(team.id)
        .with_post_task_outcome(outcome);
        if let Some(pid) = primary_project_id {
            ev = ev.with_project_id(pid);
        }
        if let Some((wf_run, wf_step)) = linked_wf {
            ev = ev.with_workflow(wf_run, wf_step);
        }
        self.send_in_flight_callback(&team_entity_id, ev);
    }

    /// Phase 1 helper: evaluates the shared single-task verification stage for a writable team
    /// member, dispatching bounded self-heal retry or queueing eligible `AutoDeliverByPolicy`
    /// members for Phase 2.
    async fn verify_writable_team_member(
        &self,
        team: &Team,
        member: &Task,
        settings: &AppSettings,
        acc: &mut TeamGovernanceAccumulator,
        auto_deliver_queue: &mut Vec<(Task, Option<String>)>,
    ) -> TeamVerifyStepFlow {
        let member_label = team_member_label(member);
        let stage = self
            .evaluate_task_verification_stage(member, settings, Some(true), || {
                let team_completed = self
                    .db
                    .get_team(&team.id)
                    .ok()
                    .flatten()
                    .map(|cur| cur.has_status(TeamStatus::Completed))
                    .unwrap_or(false);
                team_completed && self.is_task_still_done_and_idle(&member.id)
            })
            .await;

        let (directive, verify_cmd, fresh_receipt_id) = match stage {
            TaskVerificationStageOutcome::AbortedSuperseded => {
                self.continuation
                    .end_settlement_in_flight(&format!("team:{}", team.id));
                return TeamVerifyStepFlow::AbortSilently;
            }
            TaskVerificationStageOutcome::VerificationExecError(err_msg) => {
                acc.any_verified_failed = true;
                acc.failed_notes
                    .push(format!("{}: {}", member_label, err_msg));
                return TeamVerifyStepFlow::Continue;
            }
            TaskVerificationStageOutcome::Resolved {
                directive,
                verify_cmd,
                fresh_receipt_id,
            } => (directive, verify_cmd, fresh_receipt_id),
        };

        match directive {
            PostTaskDirective::RetryVerificationFailure {
                attempt,
                max_retries,
                failure_tail,
            } => {
                // Atomic CAS `Completed -> Active` FIRST before consuming retry budget so a
                // concurrently reactivated or disbanded team never burns a retry or emits stale failure.
                let reactivated = {
                    let t_lock = self.team_locks.get(&team.id);
                    let _g = t_lock.lock().unwrap_or_else(|e| e.into_inner());
                    self.db
                        .update_team_status_if(
                            &team.id,
                            TeamStatus::Completed.as_str(),
                            TeamStatus::Active.as_str(),
                        )
                        .unwrap_or(false)
                };
                if !reactivated {
                    self.continuation
                        .end_settlement_in_flight(&format!("team:{}", team.id));
                    return TeamVerifyStepFlow::AbortSilently;
                }

                let _ = self.db.increment_task_verify_retries(&member.id);
                let cmd_label = verify_cmd.as_deref().unwrap_or("verify_command");
                let retry_prompt =
                    build_verify_retry_prompt(cmd_label, attempt, max_retries, &failure_tail);
                let _ = self.db.append_team_message(
                    &team.id,
                    None,
                    "system",
                    std::slice::from_ref(&member.member_name),
                    &format!(
                        "验证门禁未通过，已自动唤醒 {} 修复（第 {}/{} 次重试）。",
                        member_label, attempt, max_retries
                    ),
                    "",
                );
                self.emit_teams_changed();
                match self
                    .task_service
                    .send_to_task_for_verify_retry(&member.id, retry_prompt)
                {
                    Ok(_) => {
                        // Wait for the retry cycle to settle before reporting team completion.
                        self.continuation
                            .end_settlement_in_flight(&format!("team:{}", team.id));
                        return TeamVerifyStepFlow::AbortSilently;
                    }
                    Err(err) => {
                        // Roll back `active` -> `paused` so the team never wedges in `active`
                        // with zero live members, then stop Phase 1 and report failure cleanly
                        // so subsequent members don't hit `AbortedSuperseded` and swallow callbacks.
                        {
                            let t_lock = self.team_locks.get(&team.id);
                            let _g = t_lock.lock().unwrap_or_else(|e| e.into_inner());
                            let _ = self.db.update_team_status_if(
                                &team.id,
                                TeamStatus::Active.as_str(),
                                TeamStatus::Paused.as_str(),
                            );
                        }
                        self.emit_teams_changed();
                        logging::warn(
                            "post-team-verify",
                            &format!(
                                "触发小队 {} 成员 {} 验证失败自动修复失败: {}",
                                team.id, member.id, err
                            ),
                        );
                        acc.any_verified_failed = true;
                        acc.last_receipt_id = fresh_receipt_id;
                        acc.failed_notes
                            .push(format!("{}: 验证未通过（自动自愈唤醒失败）", member_label));
                        return TeamVerifyStepFlow::StopAndReport;
                    }
                }
            }
            PostTaskDirective::PauseVerificationExhausted { failure_tail } => {
                acc.any_verified_failed = true;
                acc.last_receipt_id = fresh_receipt_id;
                let short: String = failure_tail.chars().take(400).collect();
                acc.failed_notes
                    .push(format!("{}: {}", member_label, short));
            }
            PostTaskDirective::AutoDeliverByPolicy => {
                acc.any_verified_passed = true;
                acc.last_receipt_id = fresh_receipt_id.clone();
                auto_deliver_queue.push((member.clone(), fresh_receipt_id));
            }
            PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id } => {
                if let Some(rid) = receipt_id {
                    acc.any_verified_passed = true;
                    acc.last_receipt_id = Some(rid);
                    acc.milestone_notes
                        .push(format!("{} 已通过验证门禁，待交付验收", member_label));
                }
            }
            PostTaskDirective::PassiveReport | PostTaskDirective::RunVerification => {}
        }

        TeamVerifyStepFlow::Continue
    }

    /// Phase 2 helper: runs `DeliveryService::auto_deliver_task_by_policy` for one verified
    /// writable team member and records its structured outcome into `acc`.
    async fn deliver_writable_team_member(
        &self,
        delivery_runtime: &dyn DeliveryRuntime,
        member: &Task,
        fresh_receipt_id: Option<String>,
        acc: &mut TeamGovernanceAccumulator,
    ) {
        let member_label = team_member_label(member);
        self.update_settled_task_step_text(&member.id, true, "验证门禁已通过，正在执行自动交付...");
        match self
            .auto_deliver_via_runtime(delivery_runtime, &member.id)
            .await
        {
            Ok(deliv) if deliv.merged || deliv.pr_url.is_some() => {
                acc.last_receipt_id = deliv.receipt_id.or(fresh_receipt_id).or(acc.last_receipt_id.take());
                let label = if deliv.merged {
                    format!(
                        "{} 已自动合入主分支并清理 Worktree{}",
                        member_label,
                        if deliv.team_disbanded {
                            "（小队已自动解散）"
                        } else {
                            ""
                        }
                    )
                } else {
                    format!(
                        "{} 已自动创建 PR：{}",
                        member_label,
                        deliv.pr_url.as_deref().unwrap_or("")
                    )
                };
                acc.delivered_notes.push(label);
            }
            Ok(deliv) => {
                acc.last_receipt_id = deliv.receipt_id.or(fresh_receipt_id).or(acc.last_receipt_id.take());
                if let Some(reason) = deliv.downgraded_reason {
                    acc.downgraded_notes
                        .push(format!("{}: {}", member_label, reason));
                }
            }
            Err(err_msg) => {
                acc.blocked_notes
                    .push(format!("{}: {}", member_label, err_msg));
            }
        }
    }
}

fn team_member_label(member: &Task) -> String {
    let trimmed = member.member_name.trim();
    if trimmed.is_empty() {
        member.title.clone()
    } else {
        format!("@{}", trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git;
    use crate::models::{AutonomyLevel, DeliveryPolicy, Project};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_post_task_governance_milestone_verify_and_hands_free_auto_deliver() {
        let suffix = Uuid::new_v4();
        let repo_dir = std::env::temp_dir().join(format!("baton-ptg-repo-{}", suffix));
        let db_dir = std::env::temp_dir().join(format!("baton-ptg-db-{}", suffix));
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&db_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "initial"]);

        let db = Arc::new(crate::db::Database::open(db_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        // Set max_auto_verify_retries = 0 so failure case exhausts cleanly without spawning a real CLI
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 0;
        db.save_settings(&settings).unwrap();

        let now = Utc::now().timestamp_millis();
        let proj_name = format!("ptg-{}", &suffix.to_string()[..8]);

        // Helper to create a done worktree task with a new file
        let make_wt_task = |proj_id: &str, title: &str, filename: &str| -> Task {
            let task_id = Uuid::new_v4().to_string();
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                &proj_name,
                &task_id,
                title,
                "worktree",
                0,
                None,
                db.worktrees_root(),
            )
            .unwrap();
            std::fs::write(std::path::Path::new(&wt.workdir).join(filename), "ok\n").unwrap();
            let task = Task {
                id: task_id,
                project_id: proj_id.to_string(),
                project_name: proj_name.clone(),
                title: title.to_string(),
                prompt: "impl".into(),
                status: "done".into(),
                mode: "turbo".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "worktree".into(),
                workdir: wt.workdir,
                branch_name: wt.branch_name,
                base_branch: wt.base_branch,
                pr_url: None,
                merged_pr_head_sha: None,
                agy_conversation_id: None,
                latest_step_text: "done".into(),
                latest_step_kind: crate::models::default_step_kind(),
                final_summary: Some("implemented".into()),
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 1,
                diff_additions: 1,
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
            };
            db.insert_task(&task).unwrap();
            task
        };

        // 1. Milestone: auto-verifies, creates green receipt, does NOT auto-merge (worktree kept!)
        db.upsert_project(&Project {
            id: "proj-ptg".into(),
            name: proj_name.clone(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("test -f milestone.txt".into()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();

        let ms_task = make_wt_task("proj-ptg", "Milestone feature", "milestone.txt");
        orch.run_post_task_governance_and_notify(ms_task.clone(), "done".into(), false)
            .await;

        let ms_receipts = orch.list_task_verifications(&ms_task.id).unwrap();
        assert_eq!(ms_receipts.len(), 1);
        assert!(ms_receipts[0].passed);
        assert!(
            std::path::Path::new(&ms_task.workdir).exists(),
            "Milestone mode must keep worktree for delivery gate instead of auto-merging"
        );
        assert!(!repo_dir.join("milestone.txt").exists());
        let _ = git::cleanup_worktree(
            &repo_str,
            &ms_task.workdir,
            ms_task.branch_name.as_deref(),
            true,
        );

        // 2. HandsFree: auto-verifies AND auto-delivers (merges to main, cleans worktree, archives)
        db.update_project_autonomy_config(
            "proj-ptg",
            Some("test -f handsfree.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::HandsFree),
        )
        .unwrap();

        let hf_task = make_wt_task("proj-ptg", "HandsFree feature", "handsfree.txt");
        orch.run_post_task_governance_and_notify(hf_task.clone(), "done".into(), false)
            .await;

        let hf_receipts = orch.list_task_verifications(&hf_task.id).unwrap();
        assert_eq!(hf_receipts.len(), 1);
        assert!(hf_receipts[0].passed);
        assert!(repo_dir.join("handsfree.txt").exists());
        assert!(!std::path::Path::new(&hf_task.workdir).exists());
        assert_eq!(db.get_task(&hf_task.id).unwrap().unwrap().status, "archived");

        // 3. Supervised: skips verification & delivery completely
        db.update_project_autonomy_config(
            "proj-ptg",
            Some("test -f supervised.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::Supervised),
        )
        .unwrap();
        let sup_task = make_wt_task("proj-ptg", "Supervised feature", "supervised.txt");
        orch.run_post_task_governance_and_notify(sup_task.clone(), "done".into(), false)
            .await;
        assert!(orch
            .list_task_verifications(&sup_task.id)
            .unwrap()
            .is_empty());
        assert!(std::path::Path::new(&sup_task.workdir).exists());
        let _ = git::cleanup_worktree(
            &repo_str,
            &sup_task.workdir,
            sup_task.branch_name.as_deref(),
            true,
        );

        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[tokio::test]
    async fn test_team_readonly_direct_member_on_dirty_repo_skips_verification_gate() {
        let suffix = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("baton-team-ro-dirty-{}", suffix));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "initial"]);

        // External dirty changes in main repo BEFORE team starts
        std::fs::write(repo_dir.join("base.txt"), "init\nexternal dirty\n").unwrap();
        std::fs::write(repo_dir.join("external.tmp"), "wip\n").unwrap();

        let db = Arc::new(crate::db::Database::open(root.join("data.db")).unwrap());
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 0;
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        let now = Utc::now().timestamp_millis();
        let proj_name = format!("team-ro-{}", &suffix.to_string()[..8]);
        db.upsert_project(&Project {
            id: "proj-team-ro".into(),
            name: proj_name.clone(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            // Passes only in worktrees that contain coder.txt; fails on main repo!
            verify_command: Some("test -f coder.txt".into()),
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();

        let team = Team {
            id: "team-ro-dirty".into(),
            title: "Dirty repo team".into(),
            goal: "Research and implement".into(),
            status: TeamStatus::Completed.as_str().into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 1,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        // Member 1: Read-only researcher in `direct` mode on dirty main repo (matches baseline)
        let ro_member = Task {
            id: "m-researcher".into(),
            project_id: "proj-team-ro".into(),
            project_name: proj_name.clone(),
            title: "Researcher".into(),
            prompt: "Read-only analysis".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: repo_str.clone(),
            branch_name: Some("main".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("analysis done".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 2, // Even if stale diff stats exist, baseline proves 0 new changes
            diff_additions: 2,
            diff_deletions: 0,
            team_id: Some(team.id.clone()),
            member_name: "researcher".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&ro_member).unwrap();
        let ro_baseline = git::snapshot_workspace_baseline(&repo_dir).unwrap();
        db.set_task_workspace_baseline_if_absent(&ro_member.id, &ro_baseline)
            .unwrap();

        // Member 2: Writable coder in isolated worktree that created `coder.txt`
        let coder_id = "m-coder".to_string();
        let wt = git::prepare_workdir_in_root(
            &repo_str,
            &proj_name,
            &coder_id,
            "Coder feature",
            "worktree",
            0,
            None,
            db.worktrees_root(),
        )
        .unwrap();
        let wt_path = std::path::PathBuf::from(&wt.workdir);
        let coder_baseline = git::snapshot_workspace_baseline(&wt_path).unwrap();
        std::fs::write(wt_path.join("coder.txt"), "implemented\n").unwrap();

        let coder_member = Task {
            id: coder_id.clone(),
            project_id: "proj-team-ro".into(),
            project_name: proj_name.clone(),
            title: "Coder".into(),
            prompt: "Implement feature".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("implemented".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
            diff_deletions: 0,
            team_id: Some(team.id.clone()),
            member_name: "coder".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&coder_member).unwrap();
        db.set_task_workspace_baseline_if_absent(&coder_member.id, &coder_baseline)
            .unwrap();

        orch.continuation_service
            .run_team_post_completion_governance_and_notify(
                Arc::clone(&orch) as Arc<dyn DeliveryRuntime>,
                team,
                vec![ro_member.clone(), coder_member.clone()],
                "team settled".into(),
            )
            .await;

        assert!(
            orch.list_task_verifications(&ro_member.id)
                .unwrap()
                .is_empty(),
            "read-only direct team member matching dirty baseline must skip verification gate"
        );
        let coder_receipts = orch.list_task_verifications(&coder_member.id).unwrap();
        assert_eq!(coder_receipts.len(), 1);
        assert!(coder_receipts[0].passed);

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn test_team_post_completion_governance_reuses_single_task_verify_and_auto_deliver_pipeline()
    {
        let suffix = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("baton-team-gov-pipe-{}", suffix));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "initial"]);

        let db = Arc::new(crate::db::Database::open(root.join("data.db")).unwrap());
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 0;
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        let proj_name = format!("team-pipe-{}", &suffix.to_string()[..8]);

        db.upsert_project(&Project {
            id: "proj-team-pipe".into(),
            name: proj_name.clone(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("test -f team_hf.txt".into()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: now,
        })
        .unwrap();

        let mk_team_pair = |team_id: &str, filename: &str| -> (Team, Task, Task) {
            let team = Team {
                id: team_id.into(),
                title: format!("Team {}", team_id),
                goal: "Build and review".into(),
                status: TeamStatus::Completed.as_str().into(),
                max_handoff_rounds: 6,
                handoff_rounds_used: 1,
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
                created_at: now,
                updated_at: now,
            };
            db.insert_team(&team).unwrap();

            let coder_id = format!("{}-coder", team_id);
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                &proj_name,
                &coder_id,
                "Implement feature",
                "worktree",
                0,
                None,
                db.worktrees_root(),
            )
            .unwrap();
            std::fs::write(std::path::Path::new(&wt.workdir).join(filename), "ship\n").unwrap();

            let coder = Task {
                id: coder_id,
                project_id: "proj-team-pipe".into(),
                project_name: proj_name.clone(),
                title: "Coder".into(),
                prompt: "impl".into(),
                status: TaskStatus::Done.as_str().into(),
                mode: "turbo".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "worktree".into(),
                workdir: wt.workdir.clone(),
                branch_name: wt.branch_name.clone(),
                base_branch: wt.base_branch.clone(),
                pr_url: None,
                merged_pr_head_sha: None,
                agy_conversation_id: None,
                latest_step_text: "done".into(),
                latest_step_kind: crate::models::default_step_kind(),
                final_summary: Some("implemented".into()),
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 1,
                diff_additions: 1,
                diff_deletions: 0,
                team_id: Some(team_id.into()),
                member_name: "coder".into(),
                verify_retries_used: 0,
                inherit_workdir_from: None,
                workflow_run_id: None,
                workflow_step_id: None,
                access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                mounted_task_ids: vec![],
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };
            let reviewer = Task {
                id: format!("{}-reviewer", team_id),
                project_id: "proj-team-pipe".into(),
                project_name: proj_name.clone(),
                title: "Reviewer".into(),
                prompt: "review".into(),
                status: TaskStatus::Done.as_str().into(),
                mode: "auto".into(),
                model: String::new(),
                provider: "claude".into(),
                isolation_type: "shared".into(),
                workdir: wt.workdir,
                branch_name: wt.branch_name,
                base_branch: wt.base_branch,
                pr_url: None,
                merged_pr_head_sha: None,
                agy_conversation_id: None,
                latest_step_text: "LGTM".into(),
                latest_step_kind: crate::models::default_step_kind(),
                final_summary: Some("LGTM".into()),
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 0,
                diff_additions: 0,
                diff_deletions: 0,
                team_id: Some(team_id.into()),
                member_name: "reviewer".into(),
                verify_retries_used: 0,
                inherit_workdir_from: None,
                workflow_run_id: None,
                workflow_step_id: None,
                access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                mounted_task_ids: vec![],
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };
            db.insert_task(&coder).unwrap();
            db.insert_task(&reviewer).unwrap();
            (team, coder, reviewer)
        };

        // 1. HandsFree + LocalMergeAndCleanup -> verifies, merges to main, cleans worktree, archives & disbands
        let (hf_team, hf_coder, hf_reviewer) = mk_team_pair("team-hf", "team_hf.txt");
        orch.run_team_post_completion_governance_and_notify(
            hf_team.clone(),
            vec![hf_coder.clone(), hf_reviewer.clone()],
            "team completed".into(),
        )
        .await;

        let hf_receipts = orch.list_task_verifications(&hf_coder.id).unwrap();
        assert_eq!(hf_receipts.len(), 1);
        assert!(hf_receipts[0].passed);
        assert!(repo_dir.join("team_hf.txt").exists());
        assert!(!std::path::Path::new(&hf_coder.workdir).exists());
        assert_eq!(
            db.get_task(&hf_coder.id).unwrap().unwrap().status,
            TaskStatus::Archived.as_str()
        );
        assert_eq!(
            db.get_task(&hf_reviewer.id).unwrap().unwrap().status,
            TaskStatus::Archived.as_str()
        );
        assert_eq!(
            db.get_team(&hf_team.id).unwrap().unwrap().status,
            TeamStatus::Disbanded.as_str()
        );
        let hf_board = db.list_team_messages(&hf_team.id, None, 20).unwrap();
        assert!(
            hf_board
                .iter()
                .any(|m| m.content.contains("自动交付完成") && m.content.contains("@coder")),
            "team board should record post-completion auto-delivery summary"
        );

        // 2. Milestone + LocalMergeAndCleanup -> verifies, updates step text, keeps worktree & completed team
        db.update_project_autonomy_config(
            "proj-team-pipe",
            Some("test -f team_ms.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::Milestone),
        )
        .unwrap();
        let (ms_team, ms_coder, ms_reviewer) = mk_team_pair("team-ms", "team_ms.txt");
        orch.run_team_post_completion_governance_and_notify(
            ms_team.clone(),
            vec![ms_coder.clone(), ms_reviewer.clone()],
            "team completed".into(),
        )
        .await;
        assert_eq!(orch.list_task_verifications(&ms_coder.id).unwrap().len(), 1);
        assert!(std::path::Path::new(&ms_coder.workdir).exists());
        assert!(!repo_dir.join("team_ms.txt").exists());
        assert_eq!(
            db.get_team(&ms_team.id).unwrap().unwrap().status,
            TeamStatus::Completed.as_str()
        );
        assert!(db
            .get_task(&ms_coder.id)
            .unwrap()
            .unwrap()
            .latest_step_text
            .contains("验证门禁已通过"));
        let _ = git::cleanup_worktree(
            &repo_str,
            &ms_coder.workdir,
            ms_coder.branch_name.as_deref(),
            true,
        );

        // 3. Supervised -> skips verification & delivery
        db.update_project_autonomy_config(
            "proj-team-pipe",
            Some("test -f team_sup.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::Supervised),
        )
        .unwrap();
        let (sup_team, sup_coder, sup_reviewer) = mk_team_pair("team-sup", "team_sup.txt");
        orch.run_team_post_completion_governance_and_notify(
            sup_team.clone(),
            vec![sup_coder.clone(), sup_reviewer.clone()],
            "team completed".into(),
        )
        .await;
        assert!(orch
            .list_task_verifications(&sup_coder.id)
            .unwrap()
            .is_empty());
        assert!(std::path::Path::new(&sup_coder.workdir).exists());
        assert_eq!(
            db.get_team(&sup_team.id).unwrap().unwrap().status,
            TeamStatus::Completed.as_str()
        );
        let _ = git::cleanup_worktree(
            &repo_str,
            &sup_coder.workdir,
            sup_coder.branch_name.as_deref(),
            true,
        );

        // 4. HandsFree WITHOUT verify_command -> VerificationReceipt invariant blocks auto-merge!
        db.update_project_autonomy_config(
            "proj-team-pipe",
            None,
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::HandsFree),
        )
        .unwrap();
        let (nv_team, nv_coder, nv_reviewer) = mk_team_pair("team-noverify", "team_nv.txt");
        orch.run_team_post_completion_governance_and_notify(
            nv_team.clone(),
            vec![nv_coder.clone(), nv_reviewer.clone()],
            "team completed".into(),
        )
        .await;
        assert!(std::path::Path::new(&nv_coder.workdir).exists());
        assert!(!repo_dir.join("team_nv.txt").exists());
        assert_eq!(
            db.get_team(&nv_team.id).unwrap().unwrap().status,
            TeamStatus::Completed.as_str()
        );
        let _ = git::cleanup_worktree(
            &repo_str,
            &nv_coder.workdir,
            nv_coder.branch_name.as_deref(),
            true,
        );

        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn test_team_two_phase_governance_blocks_partial_merge_and_rolls_back_retry_failure() {
        let suffix = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("baton-team-2phase-{}", suffix));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "initial"]);

        let db = Arc::new(crate::db::Database::open(root.join("data.db")).unwrap());
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 0;
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        let proj_name = format!("two-phase-{}", &suffix.to_string()[..8]);

        // Verify passes ONLY when `pass.txt` exists
        db.upsert_project(&Project {
            id: "proj-2p".into(),
            name: proj_name.clone(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("test -f pass.txt".into()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: now,
        })
        .unwrap();

        let team = Team {
            id: "team-2p".into(),
            title: "Two-phase team".into(),
            goal: "Verify all before merging".into(),
            status: TeamStatus::Completed.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        let wt_a = git::prepare_workdir_in_root(
            &repo_str,
            &proj_name,
            "m-pass",
            "Pass member",
            "worktree",
            0,
            None,
            db.worktrees_root(),
        )
        .unwrap();
        std::fs::write(std::path::Path::new(&wt_a.workdir).join("pass.txt"), "ok\n").unwrap();

        let wt_b = git::prepare_workdir_in_root(
            &repo_str,
            &proj_name,
            "m-fail",
            "Fail member",
            "worktree",
            1,
            None,
            db.worktrees_root(),
        )
        .unwrap();
        std::fs::write(std::path::Path::new(&wt_b.workdir).join("broken.txt"), "fail\n").unwrap();

        let mk_member = |id: &str, name: &str, provider: &str, wt: &git::PreparedWorkdir| Task {
            id: id.into(),
            project_id: "proj-2p".into(),
            project_name: proj_name.clone(),
            title: name.into(),
            prompt: "impl".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: provider.into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
            diff_deletions: 0,
            team_id: Some("team-2p".into()),
            member_name: name.into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };

        let m_pass = mk_member("m-pass", "coder-a", "agy", &wt_a);
        let m_fail = mk_member("m-fail", "coder-b", "unsupported-cli", &wt_b);
        db.insert_task(&m_pass).unwrap();
        db.insert_task(&m_fail).unwrap();

        // Phase 1 sees m_fail failed verification -> Phase 2 MUST hold back m_pass (zero partial merge!)
        orch.run_team_post_completion_governance_and_notify(
            team.clone(),
            vec![m_pass.clone(), m_fail.clone()],
            "settled".into(),
        )
        .await;

        assert!(
            !repo_dir.join("pass.txt").exists(),
            "passed sibling must NOT be auto-merged when another member failed verification"
        );
        assert!(std::path::Path::new(&wt_a.workdir).exists());
        assert!(std::path::Path::new(&wt_b.workdir).exists());
        assert_eq!(
            db.get_team("team-2p").unwrap().unwrap().status,
            TeamStatus::Completed.as_str()
        );

        // Now allow 1 auto-retry on unsupported-cli with BOTH [m_fail, m_pass] in Phase 1:
        // m_fail retry dispatch fails -> rolls back `active` -> `paused` AND stops Phase 1 cleanly
        // so m_pass does NOT trigger AbortedSuperseded and swallow the board summary / callback!
        settings.max_auto_verify_retries = 1;
        db.save_settings(&settings).unwrap();
        let board_count_before = db.list_team_messages("team-2p", None, 50).unwrap().len();
        orch.run_team_post_completion_governance_and_notify(
            team.clone(),
            vec![m_fail.clone(), m_pass.clone()],
            "settled".into(),
        )
        .await;
        assert_eq!(
            db.get_team("team-2p").unwrap().unwrap().status,
            TeamStatus::Paused.as_str(),
            "team must roll back from active to paused if verify retry dispatch fails"
        );
        let board_after = db.list_team_messages("team-2p", None, 50).unwrap();
        assert!(board_after.len() > board_count_before);
        assert!(
            board_after
                .iter()
                .skip(board_count_before)
                .any(|m| m.content.contains("验证门禁未通过") && m.content.contains("@coder-b")),
            "retry dispatch failure in multi-member team must STILL emit board failure summary instead of aborting silently"
        );
        assert!(
            !repo_dir.join("pass.txt").exists(),
            "m_pass must not be merged after m_fail retry rollback"
        );

        // Concurrent external status change BEFORE retry CAS MUST NOT burn `verify_retries_used`
        // (team is currently `Paused`, NOT `Completed`).
        let retries_before_external_race = db
            .get_task("m-fail")
            .unwrap()
            .unwrap()
            .verify_retries_used;
        db.update_task_status_if(
            "m-fail",
            &[TaskStatus::Error.as_str()],
            TaskStatus::Done.as_str(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        settings.max_auto_verify_retries = 3;
        db.save_settings(&settings).unwrap();
        orch.run_team_post_completion_governance_and_notify(
            team,
            vec![db.get_task("m-fail").unwrap().unwrap()],
            "settled".into(),
        )
        .await;
        assert_eq!(
            db.get_task("m-fail").unwrap().unwrap().verify_retries_used,
            retries_before_external_race,
            "stale team status (non-Completed) must abort before incrementing verify_retries_used"
        );

        let _ = git::cleanup_worktree(&repo_str, &wt_a.workdir, wt_a.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(&repo_str, &wt_b.workdir, wt_b.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&root);
    }
}
