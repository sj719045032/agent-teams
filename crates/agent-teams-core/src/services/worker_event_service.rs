//! Worker lifecycle event dispatcher & settlement service (`WorkerEventService`).
//!
//! Consumes `WorkerEvent` streams from active interactive CLI workers, enforces current-run
//! ownership guards (`workers.is_current_run`), persists clean domain events & status
//! transitions using strongly-typed [`TaskStatus`], offloads Git diff computation off the
//! event loop, and triggers downstream DAG promotion, queued follow-up draining, team
//! lifecycle reconciliation, and post-task governance.

use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::master::TaskStreamEvent;
use crate::models::{DiffResult, TaskStatus};
use crate::orchestrator::Orchestrator;
use crate::services::approval_service::ApprovalService;
use crate::services::callback_service::CallbackDispatchService;
use crate::services::report_batch::SystemCallbackEvent;
use crate::services::task_context_service::TaskContextService;
use crate::services::watchdog::StallAlertTracker;
use crate::worker::{WorkerEvent, WorkerPool};
use std::sync::Arc;
use tokio::sync::mpsc;

pub struct WorkerEventService {
    db: Arc<Database>,
    workers: Arc<WorkerPool>,
    host: Arc<dyn HostBridge>,
    stall_alerts: Arc<StallAlertTracker>,
    approval_service: Arc<ApprovalService>,
    callback_service: Arc<CallbackDispatchService>,
    task_context_service: Arc<TaskContextService>,
    worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
}

impl WorkerEventService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Arc<Database>,
        workers: Arc<WorkerPool>,
        host: Arc<dyn HostBridge>,
        stall_alerts: Arc<StallAlertTracker>,
        approval_service: Arc<ApprovalService>,
        callback_service: Arc<CallbackDispatchService>,
        task_context_service: Arc<TaskContextService>,
        worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    ) -> Self {
        Self {
            db,
            workers,
            host,
            stall_alerts,
            approval_service,
            callback_service,
            task_context_service,
            worker_event_tx,
        }
    }

    pub async fn run_loop(
        self: Arc<Self>,
        orch: Arc<Orchestrator>,
        mut rx: mpsc::UnboundedReceiver<WorkerEvent>,
    ) {
        while let Some(evt) = rx.recv().await {
            match evt {
                WorkerEvent::Init {
                    task_id,
                    run_id,
                    conversation_id,
                    model,
                } => self.handle_init(&task_id, run_id, &conversation_id, model.as_deref()),
                WorkerEvent::Preview {
                    task_id,
                    run_id,
                    summary_text,
                    step_kind,
                    total_tokens,
                } => self.handle_preview(&task_id, run_id, &summary_text, &step_kind, total_tokens),
                WorkerEvent::Stream {
                    task_id,
                    run_id,
                    active,
                    text,
                } => {
                    if self.workers.is_current_run(&task_id, run_id) {
                        if active && !text.is_empty() {
                            self.record_live_progress(&task_id, run_id);
                        }
                        emit_serialized(
                            self.host.as_ref(),
                            "task-stream",
                            &TaskStreamEvent {
                                task_id,
                                active,
                                text,
                            },
                        );
                    }
                }
                WorkerEvent::Step {
                    task_id,
                    run_id,
                    step_index,
                    step_type,
                    summary_text,
                    raw_content,
                    total_tokens,
                } => self.handle_step(
                    &task_id,
                    run_id,
                    step_index,
                    &step_type,
                    &summary_text,
                    &raw_content,
                    total_tokens,
                ),
                WorkerEvent::ApprovalRequested { run_id, approval } => {
                    if !self.workers.is_current_run(&approval.task_id, run_id) {
                        self.approval_service.cancel_for_task(&approval.task_id);
                        continue;
                    }
                    self.workers.mark_approval_paused(
                        &approval.task_id,
                        run_id,
                        chrono::Utc::now().timestamp_millis(),
                    );
                    self.approval_service.apply_approval_requested(&approval);
                }
                WorkerEvent::ApprovalResolved {
                    task_id,
                    run_id,
                    approval_id,
                    allowed,
                    allow_task,
                    title,
                } => self.handle_approval_resolved(
                    &task_id,
                    run_id,
                    &approval_id,
                    allowed,
                    allow_task,
                    &title,
                ),
                WorkerEvent::AuditLog {
                    task_id,
                    action,
                    target,
                    decision,
                    detail,
                } => {
                    if let Err(e) = self.db.record_audit_log(
                        Some(&task_id),
                        &action,
                        &target,
                        &decision,
                        &detail,
                    ) {
                        logging::warn(
                            "guardrails",
                            &format!("写入 worker shell 审计日志失败: {}", e),
                        );
                    }
                }
                WorkerEvent::Done {
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                } => self.handle_done(
                    &orch,
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                ),
                WorkerEvent::DoneSettled {
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                    diff_opt,
                    workspace_mutated,
                } => self.settle_worker_done(
                    &orch,
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                    diff_opt,
                    workspace_mutated,
                ),
                WorkerEvent::Error {
                    task_id,
                    run_id,
                    message,
                } => self.handle_error(&orch, &task_id, run_id, message),
                WorkerEvent::Stopped { task_id, run_id } => {
                    self.handle_stopped(&orch, &task_id, run_id);
                }
            }
        }
    }

    fn clear_stalled(&self, task_id: &str) {
        self.stall_alerts.clear(task_id);
    }

    fn record_live_progress(&self, task_id: &str, run_id: u64) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        self.workers.record_activity(task_id, run_id, now_ms);
        let runtime_activity = self.workers.runtime_activity(task_id);
        let active_tools = runtime_activity.as_ref().map(|a| a.active_tools.as_slice());
        self.stall_alerts.on_progress(task_id, now_ms, active_tools);
    }

    fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            emit_serialized(self.host.as_ref(), "task-updated", &task);
        }
    }

    fn clear_task_live_stream(&self, task_id: &str) {
        emit_serialized(
            self.host.as_ref(),
            "task-stream",
            &TaskStreamEvent {
                task_id: task_id.to_string(),
                active: false,
                text: String::new(),
            },
        );
    }

    fn handle_init(
        &self,
        task_id: &str,
        run_id: u64,
        conversation_id: &str,
        model: Option<&str>,
    ) {
        if !self.workers.is_current_run(task_id, run_id) {
            return;
        }
        self.clear_task_live_stream(task_id);
        let _ = self
            .db
            .update_task_conversation_id(task_id, conversation_id);
        if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = self.db.update_task_model(task_id, m);
        }
        let model_note = model
            .filter(|s| !s.is_empty())
            .map(|m| format!(" · 模型: {}", m))
            .unwrap_or_default();
        if let Ok(ev) = self.db.append_task_event(
            task_id,
            "init",
            None,
            None,
            &format!("会话已建立 ({}){}", conversation_id, model_note),
        ) {
            emit_serialized(self.host.as_ref(), "task-event", &ev);
        }
        self.emit_task_updated(task_id);
    }

    fn handle_preview(
        &self,
        task_id: &str,
        run_id: u64,
        summary_text: &str,
        step_kind: &str,
        total_tokens: Option<i64>,
    ) {
        if !self.workers.is_current_run(task_id, run_id) {
            return;
        }
        self.record_live_progress(task_id, run_id);
        let _ = self
            .db
            .update_task_progress(task_id, summary_text, step_kind, total_tokens);
        self.emit_task_updated(task_id);
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_step(
        &self,
        task_id: &str,
        run_id: u64,
        step_index: Option<i64>,
        step_type: &str,
        summary_text: &str,
        raw_content: &str,
        total_tokens: Option<i64>,
    ) {
        if !self.workers.is_current_run(task_id, run_id) {
            return;
        }
        self.record_live_progress(task_id, run_id);
        let _ = self.db.update_task_progress(
            task_id,
            summary_text,
            crate::models::STEP_KIND_STEP,
            total_tokens,
        );
        if let Ok(ev) =
            self.db
                .append_task_event(task_id, "step", step_index, Some(step_type), raw_content)
        {
            emit_serialized(self.host.as_ref(), "task-event", &ev);
        }
        self.emit_task_updated(task_id);
    }

    fn handle_approval_resolved(
        &self,
        task_id: &str,
        run_id: u64,
        approval_id: &str,
        allowed: bool,
        allow_task: bool,
        title: &str,
    ) {
        // Always notify frontend to remove the approval card (even on cancel/stale run)
        emit_serialized(
            self.host.as_ref(),
            "approval-resolved",
            &serde_json::json!({
                "approvalId": approval_id,
                "taskId": task_id,
                "allowed": allowed,
                "allowTask": allow_task,
            }),
        );
        if !self.workers.is_current_run(task_id, run_id) {
            return;
        }
        self.workers.mark_approval_resumed(
            task_id,
            run_id,
            chrono::Utc::now().timestamp_millis(),
        );
        let status_text = if allow_task {
            format!("已放行本任务后续权限，继续: {}", title)
        } else if allowed {
            format!("已批准权限，继续: {}", title)
        } else {
            format!("已拒绝权限，等待 Agent 调整: {}", title)
        };
        let _ = self.db.update_task_status_if(
            task_id,
            &[
                TaskStatus::WaitingInput.as_str(),
                TaskStatus::Running.as_str(),
            ],
            TaskStatus::Running.as_str(),
            Some(&status_text),
            None,
            None,
            None,
        );
        self.emit_task_updated(task_id);
    }

    fn handle_done(
        &self,
        orch: &Arc<Orchestrator>,
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
    ) {
        if !self.workers.is_current_run(&task_id, run_id) {
            return;
        }
        self.approval_service.cancel_for_task(&task_id);
        self.clear_stalled(&task_id);

        let task_opt = self.db.get_task(&task_id).ok().flatten();

        // Offload potentially slow `git::get_diff_since_baseline` off the single worker event loop
        // so other concurrent workers' Stream/Step/Approval/Done events never stall.
        if let Some(ref t) = task_opt {
            if t.tracks_code_diff() {
                let workdir = t.workdir.clone();
                let base_branch = t.base_branch.clone();
                let isolation_type = t.isolation_type.clone();
                let baseline = self
                    .db
                    .get_task_workspace_baseline(&task_id)
                    .ok()
                    .flatten();
                let tx = self.worker_event_tx.clone();
                orch.runtime.spawn(async move {
                    let (diff_opt, workspace_mutated) = tokio::task::spawn_blocking(move || {
                        match git::get_diff_since_baseline(
                            &workdir,
                            base_branch.as_deref(),
                            &isolation_type,
                            baseline.as_ref(),
                        ) {
                            Ok(outcome) => (Some(outcome.diff), outcome.changed_since_baseline),
                            Err(_) => (None, None),
                        }
                    })
                    .await
                    .unwrap_or((None, None));
                    let _ = tx.send(WorkerEvent::DoneSettled {
                        task_id,
                        run_id,
                        response,
                        total_tokens,
                        denied_actions,
                        diff_opt,
                        workspace_mutated,
                    });
                });
                return;
            }
        }

        self.settle_worker_done(
            orch,
            task_id,
            run_id,
            response,
            total_tokens,
            denied_actions,
            None,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn settle_worker_done(
        &self,
        orch: &Arc<Orchestrator>,
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
        diff_opt: Option<DiffResult>,
        workspace_mutated: Option<bool>,
    ) {
        // Re-verify run ownership after async git diff in case a newer run,
        // archive, or delete superseded us while diffing off the event loop.
        if !self.workers.is_current_run(&task_id, run_id) {
            return;
        }

        let task_opt = self.db.get_task(&task_id).ok().flatten();

        if let Some(tok) = total_tokens {
            let _ = self.db.update_task_progress(
                &task_id,
                "处理完成",
                crate::models::STEP_KIND_STEP,
                Some(tok),
            );
        }
        if task_opt.as_ref().is_some_and(|t| t.tracks_code_diff())
            && workspace_mutated != Some(false)
        {
            // Fail-Closed: only an explicit baseline match (`Some(false)`) leaves the task clean;
            // mutations (`Some(true)`) or missing/failed snapshots (`None`) lock the task so
            // subsequent retries/follow-ups never absorb prior edits into a new baseline.
            let _ = self.db.mark_task_workspace_mutated(&task_id, true);
        }
        if let Some(diff) = diff_opt {
            let _ = self.db.update_task_diff_stats(
                &task_id,
                diff.files.len() as i64,
                diff.total_additions,
                diff.total_deletions,
            );
        } else if task_opt.as_ref().is_some_and(|t| {
            !t.tracks_code_diff()
                && (t.diff_files_count != 0 || t.diff_additions != 0 || t.diff_deletions != 0)
        }) {
            let _ = self.db.update_task_diff_stats(&task_id, 0, 0, 0);
        }

        let full_summary = response.trim();
        let callback_summary: String = full_summary.chars().take(1800).collect();

        let (new_status, step_text, waiting_reason) = if !denied_actions.is_empty() {
            let reason = format!("部分操作未获授权：{}", denied_actions.join("、"));
            (TaskStatus::WaitingInput, "部分操作待处理", Some(reason))
        } else {
            (TaskStatus::Done, "已完成，待验收", None)
        };
        let status_str = new_status.as_str();

        let status_updated = self
            .db
            .update_task_status_if(
                &task_id,
                TaskStatus::LIVE_STATUS_STRS,
                status_str,
                Some(step_text),
                Some(full_summary),
                None,
                waiting_reason.as_deref(),
            )
            .unwrap_or(false);
        let mut settled_event_id: Option<i64> = None;
        if status_updated {
            if let Ok(ev) = self.db.append_task_event(
                &task_id,
                status_str,
                None,
                Some("agent_response"),
                if response.trim().is_empty() {
                    waiting_reason.as_deref().unwrap_or("执行结束")
                } else {
                    &response
                },
            ) {
                settled_event_id = Some(ev.id);
                emit_serialized(self.host.as_ref(), "task-event", &ev);
            }
        }

        // Hold an overlap in-flight settlement reference BEFORE releasing the worker run slot
        // so concurrent `attach_continuation_goal` calls never observe a race gap between
        // `finish_run` and `spawn_post_task_governance_and_notify`.
        let _settlement_handoff_guard = if status_updated
            && new_status == TaskStatus::Done
            && task_opt.as_ref().and_then(|t| t.team_id.as_ref()).is_none()
        {
            Some(orch.continuation.guard_settlement_in_flight(&task_id))
        } else {
            None
        };

        // Release worker run slot ONLY AFTER all async git diff & DB writes complete.
        self.workers.finish_run(&task_id, run_id);

        // Clear stream AFTER persisting done event to prevent UI collapse flash
        self.clear_task_live_stream(&task_id);
        if !status_updated {
            return;
        }
        orch.emit_tasks_changed();

        let updated_task = self.db.get_task(&task_id).ok().flatten();
        if let Some(ref settled) = updated_task {
            if let Err(e) = self.task_context_service.materialize_task_output(settled) {
                logging::warn(
                    "context",
                    &format!("任务 {} 完结后物化完整输出文件失败: {}", task_id, e),
                );
            }
            self.spawn_post_turn_pr_discovery(orch, settled, &response, settled_event_id);
        }
        let promoted_downstream = orch.on_task_terminal_state(
            updated_task.as_ref().or(task_opt.as_ref()),
            &task_id,
            status_str,
            total_tokens,
            true,
        );

        // Auto-drain any user-queued follow-up instructions seamlessly once the turn
        // finishes cleanly (`done`), skipping intermediate completion notifications.
        if new_status == TaskStatus::Done && orch.drain_queued_followups_if_any(&task_id) {
            return;
        }
        if let Some(tid) = updated_task.as_ref().and_then(|t| t.team_id.as_deref()) {
            orch.emit_teams_changed();
            if new_status == TaskStatus::Done {
                orch.check_pending_team_mentions_on_idle(&task_id);
            }
            orch.reconcile_team_lifecycle(tid);
        } else if let Some(t) = updated_task {
            self.notify_standalone_settled(
                orch,
                t,
                new_status,
                waiting_reason,
                &callback_summary,
                promoted_downstream,
            );
        }
    }

    fn notify_standalone_settled(
        &self,
        orch: &Arc<Orchestrator>,
        t: crate::models::Task,
        new_status: TaskStatus,
        waiting_reason: Option<String>,
        callback_summary: &str,
        promoted_downstream: bool,
    ) {
        let cb_kind = new_status.as_str();
        let loc = i18n::normalize_locale(
            &self
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let diff_detail = match loc {
            i18n::Locale::ZhCn => format!(
                "改 {} 文件 +{} -{}",
                t.diff_files_count, t.diff_additions, t.diff_deletions
            ),
            i18n::Locale::EnUs => format!(
                "{} files +{} -{}",
                t.diff_files_count, t.diff_additions, t.diff_deletions
            ),
        };
        let notif = i18n::notification_text_with_detail(
            cb_kind,
            &t.project_name,
            &t.title,
            Some(&diff_detail),
            loc,
        );
        orch.send_native_notification(&notif.title, &notif.body);

        let base_detail = format!(
            "状态: {}\n权限模式: {}\n变更: {} 个文件 (+{} -{})\n等待原因: {}\n子 Agent 输出摘要:\n{}",
            cb_kind,
            t.mode,
            t.diff_files_count,
            t.diff_additions,
            t.diff_deletions,
            waiting_reason.unwrap_or_else(|| "无".to_string()),
            callback_summary
        );

        if new_status == TaskStatus::Done {
            orch.spawn_post_task_governance_and_notify(t, base_detail, promoted_downstream);
        } else {
            self.callback_service.send_event(
                SystemCallbackEvent::new(t.id, t.project_name, t.title, cb_kind, base_detail)
                    .with_project_id(t.project_id)
                    .with_workflow(t.workflow_run_id, t.workflow_step_id)
                    .with_auto_promoted_downstream(promoted_downstream),
            );
        }
    }

    /// Spawns a non-blocking background probe after a worker turn settles so manually created
    /// PRs/MRs (e.g. `gh pr create` run directly by a sub-agent) are backfilled into `tasks.pr_url`
    /// without stalling the worker event loop or bypassing `VerificationReceipt` invariants.
    fn spawn_post_turn_pr_discovery(
        &self,
        orch: &Arc<Orchestrator>,
        settled: &crate::models::Task,
        response: &str,
        settled_event_id: Option<i64>,
    ) {
        if settled.access_mode.is_read_only() || settled.is_workspace_cleaned() {
            return;
        }
        let is_shared_team_member = settled.team_id.is_some()
            && settled.isolation_type == crate::models::ISOLATION_SHARED;
        if settled.owns_feature_branch_workspace() {
            if settled
                .pr_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some()
                || settled
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                return;
            }
        } else if !is_shared_team_member {
            return;
        }

        let db = Arc::clone(&self.db);
        let git_service = Arc::clone(&orch.git_service);
        let shutting_down = Arc::clone(&orch.shutting_down);
        let task_id = settled.id.clone();
        let response_owned = response.to_string();

        orch.runtime.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                if shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let hints = crate::services::pr_discovery::collect_current_turn_hint_texts(
                    &db,
                    &task_id,
                    &response_owned,
                    settled_event_id,
                );
                let hint_refs: Vec<&str> = hints.iter().map(String::as_str).collect();
                if let Err(e) = git_service.discover_and_backfill_task_pr_url(&task_id, &hint_refs)
                {
                    logging::debug_fields(
                        "pr-discovery",
                        "post_turn_pr_backfill_error",
                        &[("task_id", &task_id), ("error", &e.to_string())],
                    );
                }
            })
            .await;
        });
    }

    fn handle_error(&self, orch: &Arc<Orchestrator>, task_id: &str, run_id: u64, message: String) {
        if !self.workers.is_current_run(task_id, run_id) {
            return;
        }
        self.approval_service.cancel_for_task(task_id);
        self.clear_stalled(task_id);
        let status_updated = self
            .db
            .update_task_status_if(
                task_id,
                TaskStatus::LIVE_STATUS_STRS,
                TaskStatus::Error.as_str(),
                Some("执行出错，请查看详情"),
                None,
                Some(&message),
                None,
            )
            .unwrap_or(false);
        if status_updated {
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                TaskStatus::Error.as_str(),
                None,
                None,
                &message,
            ) {
                emit_serialized(self.host.as_ref(), "task-event", &ev);
            }
        }
        // Release worker run slot ONLY AFTER DB status & event writes complete.
        self.workers.finish_run(task_id, run_id);
        self.clear_task_live_stream(task_id);
        if !status_updated {
            return;
        }
        orch.emit_tasks_changed();

        let task_opt = self.db.get_task(task_id).ok().flatten();
        orch.on_task_terminal_state(
            task_opt.as_ref(),
            task_id,
            TaskStatus::Error.as_str(),
            None,
            true,
        );
        if let Some(tid) = task_opt.as_ref().and_then(|t| t.team_id.as_deref()) {
            orch.emit_teams_changed();
            orch.reconcile_team_lifecycle(tid);
        } else if let Some(t) = task_opt {
            let loc = i18n::normalize_locale(
                &self
                    .db
                    .load_settings()
                    .map(|s| s.language)
                    .unwrap_or_default(),
            );
            let short_err: String = message.chars().take(80).collect();
            let notif = i18n::notification_text_with_detail(
                TaskStatus::Error.as_str(),
                &t.project_name,
                &t.title,
                Some(&short_err),
                loc,
            );
            orch.send_native_notification(&notif.title, &notif.body);
            self.callback_service.send_event(
                SystemCallbackEvent::new(
                    t.id,
                    t.project_name,
                    t.title,
                    TaskStatus::Error.as_str(),
                    message,
                )
                .with_project_id(t.project_id)
                .with_workflow(t.workflow_run_id, t.workflow_step_id),
            );
        }
    }

    fn handle_stopped(&self, orch: &Arc<Orchestrator>, task_id: &str, run_id: u64) {
        // Crucial: ignore Stopped emitted by an old run superseded by send_to_task!
        if !self.workers.is_current_run(task_id, run_id) {
            return;
        }
        self.approval_service.cancel_for_task(task_id);
        self.clear_stalled(task_id);
        let status_updated = self
            .db
            .update_task_status_if(
                task_id,
                TaskStatus::LIVE_STATUS_STRS,
                TaskStatus::Stopped.as_str(),
                Some("已停止（可随时续跑）"),
                None,
                None,
                None,
            )
            .unwrap_or(false);
        if status_updated {
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                TaskStatus::Stopped.as_str(),
                None,
                None,
                "进程已中止",
            ) {
                emit_serialized(self.host.as_ref(), "task-event", &ev);
            }
        }
        // Release worker run slot ONLY AFTER DB status & event writes complete.
        self.workers.finish_run(task_id, run_id);
        self.clear_task_live_stream(task_id);
        if !status_updated {
            return;
        }
        let task_opt = self.db.get_task(task_id).ok().flatten();
        orch.on_task_terminal_state(
            task_opt.as_ref(),
            task_id,
            TaskStatus::Stopped.as_str(),
            None,
            true,
        );
        orch.emit_tasks_changed();
        if let Some(tid) = task_opt.as_ref().and_then(|t| t.team_id.as_deref()) {
            orch.emit_teams_changed();
            orch.reconcile_team_lifecycle(tid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project, Task};
    use std::sync::Mutex;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_worker_events_preserve_full_summary_and_broadcast_init_and_stopped() {
        struct RecordingHost(Mutex<Vec<(String, serde_json::Value)>>);
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, payload: serde_json::Value) {
                self.0.lock().unwrap().push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-worker-events-summary-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let host = Arc::new(RecordingHost(Mutex::new(Vec::new())));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );

        let project = Project {
            id: "proj-summary".to_string(),
            name: "demo".to_string(),
            path: std::env::temp_dir().to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        };
        db.upsert_project(&project).unwrap();

        let make_running_task = |id: &str| Task {
            id: id.to_string(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: format!("Task {}", id),
            prompt: "Run checks".to_string(),
            status: TaskStatus::Running.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: project.path.clone(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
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
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };

        db.insert_task(&make_running_task("task-full-done"))
            .unwrap();
        db.insert_task(&make_running_task("task-stopped")).unwrap();

        let (tx1, _rx1) = tokio::sync::oneshot::channel();
        let run1 = orch.workers.start_new_run("task-full-done".to_string(), tx1);
        let (tx2, _rx2) = tokio::sync::oneshot::channel();
        let run2 = orch.workers.start_new_run("task-stopped".to_string(), tx2);

        let long_body = "结论段落".repeat(650);
        assert_eq!(long_body.chars().count(), 2600);
        let raw_response = format!("  \n{}\n  ", long_body);

        orch.worker_event_tx
            .send(WorkerEvent::Init {
                task_id: "task-full-done".to_string(),
                run_id: run1,
                conversation_id: "conv-1".to_string(),
                model: Some("gemini-4-neon-high".to_string()),
            })
            .unwrap();
        // Stale run_id event MUST be ignored
        orch.worker_event_tx
            .send(WorkerEvent::Stopped {
                task_id: "task-full-done".to_string(),
                run_id: run1 + 999,
            })
            .unwrap();
        orch.worker_event_tx
            .send(WorkerEvent::Done {
                task_id: "task-full-done".to_string(),
                run_id: run1,
                response: raw_response,
                total_tokens: Some(1234),
                denied_actions: vec![],
            })
            .unwrap();
        orch.worker_event_tx
            .send(WorkerEvent::Stopped {
                task_id: "task-stopped".to_string(),
                run_id: run2,
            })
            .unwrap();

        for _ in 0..80 {
            if !orch.workers.is_current_run("task-full-done", run1)
                && !orch.workers.is_current_run("task-stopped", run2)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let done_task = db.get_task("task-full-done").unwrap().unwrap();
        assert_eq!(done_task.status_enum(), Some(TaskStatus::Done));
        assert_eq!(done_task.final_summary.as_deref(), Some(long_body.as_str()));

        let stopped_task = db.get_task("task-stopped").unwrap().unwrap();
        assert_eq!(stopped_task.status_enum(), Some(TaskStatus::Stopped));

        let emitted = host.0.lock().unwrap().clone();
        assert!(emitted
            .iter()
            .any(|(e, p)| e == "task-event" && p["taskId"] == "task-full-done" && p["eventType"] == "init"));
        assert!(emitted
            .iter()
            .any(|(e, p)| e == "task-event" && p["taskId"] == "task-full-done" && p["eventType"] == "done"));
        assert!(emitted
            .iter()
            .any(|(e, p)| e == "task-event" && p["taskId"] == "task-stopped" && p["eventType"] == "stopped"));

        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_readonly_direct_task_on_dirty_repo_skips_verification_gate_while_mutating_task_triggers_it() {
        use crate::models::AutonomyLevel;
        use std::process::Command;

        let root = std::env::temp_dir().join(format!(
            "baton-wev-dirty-readonly-{}",
            Uuid::new_v4()
        ));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_dir)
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
        std::fs::write(repo_dir.join("README.md"), "base\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        // Seed pre-existing external dirty edits in main repo (tracked + untracked).
        std::fs::write(repo_dir.join("README.md"), "base\nexternal wip edit\n").unwrap();
        std::fs::write(repo_dir.join("external_wip.txt"), "uncommitted external file\n").unwrap();

        let db = Arc::new(Database::open(root.join("data.db")).expect("open temp db"));
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 0;
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        let project = Project {
            id: "proj-dirty-ro".to_string(),
            name: "dirty-ro".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            // Failing gate: if falsely triggered on a read-only task, this creates a failed receipt!
            verify_command: Some("echo 'wip broken' >&2 && exit 1".to_string()),
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: 1,
        };
        db.upsert_project(&project).unwrap();

        let make_direct_task = |id: &str, title: &str| Task {
            id: id.to_string(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: title.to_string(),
            prompt: "Inspect codebase".to_string(),
            status: TaskStatus::Running.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: project.path.clone(),
            branch_name: Some("main".to_string()),
            base_branch: Some("main".to_string()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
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
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };

        // Case A: Read-only direct task on dirty main repo -> touches NOTHING -> skips verification gate!
        let ro_id = "task-ro-dirty";
        db.insert_task(&make_direct_task(ro_id, "Read-only research"))
            .unwrap();
        let baseline_ro = git::snapshot_workspace_baseline(&repo_dir).unwrap();
        db.set_task_workspace_baseline_if_absent(ro_id, &baseline_ro)
            .unwrap();

        let (tx_ro, _rx_ro) = tokio::sync::oneshot::channel();
        let run_ro = orch.workers.start_new_run(ro_id.to_string(), tx_ro);
        orch.worker_event_tx
            .send(WorkerEvent::Done {
                task_id: ro_id.to_string(),
                run_id: run_ro,
                response: "Read-only findings complete.".to_string(),
                total_tokens: Some(42),
                denied_actions: vec![],
            })
            .unwrap();

        for _ in 0..600 {
            if !orch.workers.is_current_run(ro_id, run_ro)
                && !orch.continuation.is_settlement_in_flight(ro_id)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let ro_settled = db.get_task(ro_id).unwrap().unwrap();
        assert_eq!(ro_settled.status_enum(), Some(TaskStatus::Done));
        assert_eq!(ro_settled.diff_files_count, 0);
        assert_eq!(ro_settled.diff_additions, 0);
        assert_eq!(ro_settled.diff_deletions, 0);
        assert!(!db.is_task_workspace_mutated(ro_id).unwrap());
        assert!(
            orch.list_task_verifications(ro_id).unwrap().is_empty(),
            "read-only task matching dirty repo baseline must NEVER trigger verification gate"
        );
        let ro_diff = orch.get_task_diff(ro_id).unwrap();
        assert!(
            ro_diff.files.is_empty(),
            "get_task_diff for unchanged read-only task must not report pre-existing external dirty files"
        );

        // Case B: Writable direct task on the SAME dirty main repo -> edits a file -> MUST trigger gate!
        let rw_id = "task-rw-dirty";
        db.insert_task(&make_direct_task(rw_id, "Direct code edit"))
            .unwrap();
        let baseline_rw = git::snapshot_workspace_baseline(&repo_dir).unwrap();
        db.set_task_workspace_baseline_if_absent(rw_id, &baseline_rw)
            .unwrap();

        // Simulate the worker writing a new file during execution.
        std::fs::write(repo_dir.join("new_feature.rs"), "pub fn feat() {}\n").unwrap();

        let (tx_rw, _rx_rw) = tokio::sync::oneshot::channel();
        let run_rw = orch.workers.start_new_run(rw_id.to_string(), tx_rw);
        orch.worker_event_tx
            .send(WorkerEvent::Done {
                task_id: rw_id.to_string(),
                run_id: run_rw,
                response: "Implemented new_feature.rs".to_string(),
                total_tokens: Some(88),
                denied_actions: vec![],
            })
            .unwrap();

        for _ in 0..600 {
            if !orch.workers.is_current_run(rw_id, run_rw)
                && !orch.continuation.is_settlement_in_flight(rw_id)
                && !orch.list_task_verifications(rw_id).unwrap().is_empty()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let rw_settled = db.get_task(rw_id).unwrap().unwrap();
        assert!(rw_settled.diff_files_count > 0);
        assert!(db.is_task_workspace_mutated(rw_id).unwrap());
        let rw_receipts = orch.list_task_verifications(rw_id).unwrap();
        assert_eq!(
            rw_receipts.len(),
            1,
            "mutating task must trigger deterministic verification gate"
        );
        assert!(!rw_receipts[0].passed);
        assert_eq!(rw_receipts[0].exit_code, 1);

        // Case C (Fail-Closed regression): Task with NO recorded baseline (e.g. legacy pre-v19
        // or failed first snapshot) settles on dirty repo -> MUST lock `workspace_mutated = true`
        // AND still trigger deterministic verification gate (cannot bypass via subsequent no-op run).
        let legacy_id = "task-legacy-no-baseline";
        db.insert_task(&make_direct_task(legacy_id, "Legacy unbaselined edit"))
            .unwrap();
        assert!(db.get_task_workspace_baseline(legacy_id).unwrap().is_none());

        let (tx_leg, _rx_leg) = tokio::sync::oneshot::channel();
        let run_leg = orch.workers.start_new_run(legacy_id.to_string(), tx_leg);
        orch.worker_event_tx
            .send(WorkerEvent::Done {
                task_id: legacy_id.to_string(),
                run_id: run_leg,
                response: "Finished without modifying further files".to_string(),
                total_tokens: Some(15),
                denied_actions: vec![],
            })
            .unwrap();

        for _ in 0..600 {
            if !orch.workers.is_current_run(legacy_id, run_leg)
                && !orch.continuation.is_settlement_in_flight(legacy_id)
                && !orch.list_task_verifications(legacy_id).unwrap().is_empty()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        assert!(
            db.is_task_workspace_mutated(legacy_id).unwrap(),
            "missing baseline settlement must fail-closed by setting workspace_mutated = true"
        );
        assert!(
            db.get_task_workspace_baseline(legacy_id).unwrap().is_none(),
            "missing baseline must stay None so no dirty baseline is retroactively recorded"
        );
        let legacy_receipts = orch.list_task_verifications(legacy_id).unwrap();
        assert_eq!(
            legacy_receipts.len(),
            1,
            "task without baseline on dirty workspace must Fail-Closed and still trigger verification gate"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
