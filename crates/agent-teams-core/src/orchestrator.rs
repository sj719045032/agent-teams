use crate::attachments;
use crate::db::{Database, MasterUserMessageInsertOutcome};
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::master::{
    self, MasterBusyEvent, MasterContextUsage, MasterRuntimeState, MasterStreamEvent,
    MasterTraceEvent, PersistentMasterAcp, TaskStreamEvent,
};
use crate::models::{
    MasterMessage, ModelInfo, Project, QueuedTaskFollowup, Task, TaskStatus, Team, TeamStatus,
    UiActionEvent, WorkflowGateDecision, WorkflowRunStatus,
};
use crate::scheduler::{SchedulerConfig, TaskScheduler};
use crate::services::continuation_service::MasterContinuationEngine;
pub use crate::services::recovery_service::{
    ResumeInterruptedResult, StartupRecoveryReport, StartupRecoveryService, StartupRecoveryState,
    WorktreeConsistencyOutcome,
};
use crate::services::report_batch::ReportBatchTracker;
pub use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use crate::worker::approval::{ApprovalBroker, ApprovalDecision, PendingApproval};
use crate::worker::registry::ProviderRegistry;
use crate::worker::{kill_process_group, WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use uuid::Uuid;

pub use crate::services::project_service::{build_terminal_open_command, parse_ide_command};

#[derive(Debug, Clone)]
pub(crate) struct QueuedLaunchSpec {
    pub prompt: String,
    pub force_skip_permissions: bool,
    pub attachment_paths: Vec<String>,
    pub native_team: bool,
}

const MASTER_USER_DEDUP_WINDOW_MS: i64 = 5_000;

#[derive(Debug, Clone)]
struct InFlightMasterSend {
    token: u64,
    fingerprint: String,
    client_message_id: Option<String>,
}

struct InFlightMasterSendGuard {
    in_flight: Arc<Mutex<Vec<InFlightMasterSend>>>,
    token: u64,
}

impl Drop for InFlightMasterSendGuard {
    fn drop(&mut self) {
        let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|entry| entry.token != self.token);
    }
}

fn build_master_send_fingerprint(content: &str, attachments: &[crate::models::Attachment]) -> String {
    let mut ids: Vec<&str> = attachments
        .iter()
        .map(|a| a.id.trim())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    format!("{}||{}", content.trim(), ids.join(","))
}

pub struct Orchestrator {
    pub db: Arc<Database>,
    pub workers: Arc<WorkerPool>,
    pub approvals: Arc<ApprovalBroker>,
    pub scheduler: Arc<TaskScheduler>,
    pub continuation: MasterContinuationEngine,
    pub provider_registry: Arc<ProviderRegistry>,
    pub host: Arc<dyn HostBridge>,
    pub runtime: tokio::runtime::Handle,
    pub worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub master_lock: Arc<AsyncMutex<()>>,
    pub master_acp: Arc<AsyncMutex<Option<PersistentMasterAcp>>>,
    pub master_acp_pid: Arc<AtomicU32>,
    pub master_cancel_requested: Arc<AtomicBool>,
    pub shutting_down: Arc<AtomicBool>,
    master_auto_compacting: Arc<AtomicBool>,
    master_session_switched_in_turn: Arc<AtomicBool>,
    master_runtime: Mutex<MasterRuntimeState>,
    in_flight_master_sends: Arc<Mutex<Vec<InFlightMasterSend>>>,
    in_flight_send_seq: std::sync::atomic::AtomicU64,
    pub mcp_url: Mutex<String>,
    team_mcp_secret: Mutex<String>,
    pub stalled_notified: Mutex<HashSet<String>>,
    pub cached_models: Mutex<HashMap<String, Vec<ModelInfo>>>,
    pub cached_providers: Mutex<Option<Vec<crate::worker::provider::ProviderBinaryStatus>>>,
    project_git_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    team_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    turn_touched_task_ids: Mutex<Vec<String>>,
    turn_ui_cards: Mutex<Vec<serde_json::Value>>,
    report_batches: Mutex<ReportBatchTracker>,
    pub(crate) task_started_at: Mutex<HashMap<String, i64>>,
    pub(crate) queued_launches: Mutex<HashMap<String, QueuedLaunchSpec>>,
    pub(crate) queued_followups: Mutex<HashMap<String, Vec<QueuedTaskFollowup>>>,
    pub recovery: StartupRecoveryService,
    worktrees_root: PathBuf,
}

impl Orchestrator {
    pub fn new(
        db: Arc<Database>,
        host: Arc<dyn HostBridge>,
        runtime: tokio::runtime::Handle,
    ) -> Arc<Self> {
        let (worker_event_tx, worker_event_rx) = mpsc::unbounded_channel();
        let (system_callback_tx, system_callback_rx) = mpsc::unbounded_channel();

        // 1. Initialize concurrency scheduler from persisted settings
        let max_workers = db
            .load_settings()
            .map(|s| s.max_concurrent_workers)
            .unwrap_or_else(|_| {
                crate::system_profile::SystemProfile::current().recommended_max_concurrent_workers
            });
        let scheduler = Arc::new(TaskScheduler::new(SchedulerConfig::new(
            max_workers,
            max_workers,
        )));

        let worktrees_root = db.worktrees_root().to_path_buf();
        let enable_startup_gc = db.uses_primary_data_dir();
        let approvals = Arc::new(ApprovalBroker::new());
        let recovery = StartupRecoveryService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
            worktrees_root.clone(),
        );

        let orch = Arc::new(Self {
            db,
            workers: Arc::new(WorkerPool::new()),
            approvals,
            scheduler,
            continuation: MasterContinuationEngine::new(),
            provider_registry: Arc::new(ProviderRegistry::with_builtin_providers()),
            host,
            runtime: runtime.clone(),
            worker_event_tx,
            system_callback_tx,
            master_lock: Arc::new(AsyncMutex::new(())),
            master_acp: Arc::new(AsyncMutex::new(None)),
            master_acp_pid: Arc::new(AtomicU32::new(0)),
            master_cancel_requested: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            master_auto_compacting: Arc::new(AtomicBool::new(false)),
            master_session_switched_in_turn: Arc::new(AtomicBool::new(false)),
            master_runtime: Mutex::new(MasterRuntimeState::default()),
            in_flight_master_sends: Arc::new(Mutex::new(Vec::new())),
            in_flight_send_seq: std::sync::atomic::AtomicU64::new(1),
            mcp_url: Mutex::new(String::new()),
            team_mcp_secret: Mutex::new(String::new()),
            stalled_notified: Mutex::new(HashSet::new()),
            cached_models: Mutex::new(HashMap::new()),
            cached_providers: Mutex::new(None),
            project_git_locks: Mutex::new(HashMap::new()),
            team_locks: Mutex::new(HashMap::new()),
            turn_touched_task_ids: Mutex::new(Vec::new()),
            turn_ui_cards: Mutex::new(Vec::new()),
            report_batches: Mutex::new(ReportBatchTracker::default()),
            task_started_at: Mutex::new(HashMap::new()),
            queued_launches: Mutex::new(HashMap::new()),
            queued_followups: Mutex::new(HashMap::new()),
            recovery,
            worktrees_root,
        });

        // 2. Production startup crash recovery: reconcile interrupted tasks/teams, validate &
        // repair interrupted worktrees, recover interrupted workflows & re-hydrate AwaitingGate
        // approval cards BEFORE exposing the orchestrator to UI/MCP/background loops.
        if let Err(e) = orch.run_startup_recovery() {
            logging::warn("recovery", &format!("启动断点恢复巡检失败: {}", e));
        }

        {
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                orch_clone.run_worker_event_loop(worker_event_rx).await;
            });
        }

        {
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                orch_clone
                    .run_system_callback_loop(system_callback_rx)
                    .await;
            });
        }

        {
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                orch_clone.run_stall_watchdog().await;
            });
        }

        // 3. Background safe orphan worktree GC scan (min_age_secs = 3600).
        // ONLY runs automatically for the primary app database (`<data_dir>/data.db`) so
        // unit tests, integration tests, and ephemeral databases NEVER scan or clean
        // `~/.baton/worktrees/`. Explicit `orch.run_worktree_gc(...)` calls remain strictly
        // scoped to `orch.worktrees_root()`.
        if enable_startup_gc {
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                let res =
                    tokio::task::spawn_blocking(move || orch_clone.run_worktree_gc(false, 3600))
                        .await;
                match res {
                    Ok(Ok(report)) => {
                        logging::info(
                            "worktree-gc",
                            &format!(
                                "启动孤儿 Worktree GC 完成：扫描 {} 个，清理 {} 个（回收 {} bytes），跳过 {} 个",
                                report.scanned_count,
                                report.removed_paths.len(),
                                report.reclaimed_bytes,
                                report.skipped.len()
                            ),
                        );
                    }
                    Ok(Err(e)) => {
                        logging::warn("worktree-gc", &format!("孤儿 Worktree GC 失败: {}", e));
                    }
                    Err(e) => {
                        logging::warn("worktree-gc", &format!("孤儿 Worktree GC 任务异常: {}", e));
                    }
                }
            });
        }

        // Hydrate initial Master context usage from persisted CLI telemetry & active messages
        let _ = orch.compute_master_context_usage();

        orch
    }

    pub fn worktrees_root(&self) -> &Path {
        &self.worktrees_root
    }

    pub fn list_pending_approvals(&self) -> Vec<PendingApproval> {
        self.approvals.list_pending()
    }

    pub fn resolve_approval(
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
        self.emit_event(
            "approval-resolved",
            serde_json::json!({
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
    pub fn resolve_approval_with_overrides(
        self: &Arc<Self>,
        approval_id: &str,
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
        overrides: Option<serde_json::Value>,
    ) -> Result<PendingApproval> {
        if let Some((info, gate_req)) = self.approvals.peek_workflow_gate(approval_id) {
            let gate_decision = WorkflowGateDecision::from_action(action, overrides)?;
            let updated_run = self
                .apply_workflow_gate_decision(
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
                let orch = Arc::clone(self);
                let run_id = updated_run.id.clone();
                self.runtime.spawn(async move {
                    if let Err(err) = orch.execute_runbook_commit_step(&run_id, None).await {
                        logging::warn(
                            "workflow-runbook",
                            &format!("执行 Runbook 提交步骤失败 (run_id={}): {}", run_id, err),
                        );
                    }
                });
            }

            return Ok(info);
        }

        self.resolve_approval(approval_id, action, reason, answers)
    }

    /// Persists a live approval/question pause into `waiting_reason` (never polluting
    /// `error_message`), records the clean timeline step event, and notifies the UI host.
    pub fn apply_approval_requested(&self, approval: &crate::worker::approval::PendingApproval) {
        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&approval.task_id);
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
            &["running", "waiting_input"],
            "waiting_input",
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
            self.emit_event("task-event", ev);
        }
        self.emit_event("approval-requested", approval);
        self.emit_task_updated(&approval.task_id);
        if is_question {
            self.send_native_notification(
                &format!("需要确认选项 · {}", approval.project_name),
                &format!("《{}》询问: {}", approval.task_title, approval.title),
            );
        } else {
            self.send_native_notification(
                &format!("需要权限审批 · {}", approval.project_name),
                &format!("《{}》请求执行: {}", approval.task_title, approval.title),
            );
        }
    }

    pub(crate) fn cancel_task_approvals(&self, task_id: &str) {
        for removed in self.approvals.cancel_for_task(task_id) {
            self.emit_event(
                "approval-resolved",
                serde_json::json!({
                    "approvalId": removed.approval_id,
                    "taskId": removed.task_id,
                    "allowed": false,
                    "allowTask": false,
                }),
            );
        }
    }

    pub(crate) fn project_git_lock(&self, project_id: &str) -> Arc<Mutex<()>> {
        let mut map = self
            .project_git_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(project_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub(crate) fn team_lock(&self, team_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.team_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(team_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub fn set_mcp_url(&self, url: String) {
        let mut guard = self.mcp_url.lock().unwrap_or_else(|e| e.into_inner());
        *guard = url;
    }

    /// Runs the full idempotent startup crash-recovery pipeline against the current DB state
    /// while skipping any tasks currently live in `self.workers`.
    pub fn run_startup_recovery(&self) -> Result<StartupRecoveryReport> {
        let active_ids = self.workers.active_task_ids();
        self.recovery.run_startup_recovery(&active_ids)
    }

    /// Returns the most recent `StartupRecoveryReport` captured during startup recovery.
    pub fn last_startup_recovery_report(&self) -> Option<StartupRecoveryReport> {
        self.recovery.last_report()
    }

    /// Returns any pending interrupted standalone tasks, paused teams & paused workflows from
    /// startup recovery after verifying live DB state.
    pub fn get_startup_recovery(&self) -> Option<StartupRecoveryState> {
        self.recovery.get_pending_recovery()
    }

    pub fn dismiss_startup_recovery(&self) {
        self.recovery.dismiss();
    }

    /// Resumes all startup-interrupted standalone tasks, paused teams & paused workflows
    /// atomically and idempotently:
    /// - Completed (`done`), `archived`, or already-running tasks are never re-dispatched.
    /// - Completed or `disbanded` teams are never re-activated.
    /// - `Completed`, `Cancelled`, or `AwaitingGate` workflows are never bypassed or re-dispatched.
    /// - Tasks linked to a recovered workflow are deduplicated against standalone/team resumes.
    pub fn resume_interrupted_work(&self) -> Result<ResumeInterruptedResult> {
        let Some(state) = self.recovery.take_pending_recovery() else {
            self.emit_event(
                "startup-recovery-changed",
                Option::<StartupRecoveryState>::None,
            );
            return Ok(ResumeInterruptedResult::default());
        };

        let mut result = ResumeInterruptedResult::default();
        let mut resumed_task_ids: HashSet<String> = HashSet::new();
        let mut resumed_team_ids: HashSet<String> = HashSet::new();

        for task_id in &state.standalone_task_ids {
            let Ok(Some(task)) = self.db.get_task(task_id) else {
                continue;
            };
            if TaskStatus::from_str_opt(&task.status) != Some(TaskStatus::Stopped) {
                continue;
            }
            if let WorktreeConsistencyOutcome::Blocked { reason } =
                self.recovery.validate_and_repair_task_worktree(&task)
            {
                logging::warn(
                    "recovery",
                    &format!("跳过工作区异常的中断任务 {}: {}", task_id, reason),
                );
                result.failed += 1;
                continue;
            }
            match self.send_to_task(
                task_id,
                "上次运行因应用重启被中断，请从断点继续完成原任务。".to_string(),
                None,
                None,
                None,
                false,
                vec![],
            ) {
                Ok(_) => {
                    result.resumed_tasks += 1;
                    resumed_task_ids.insert(task_id.clone());
                }
                Err(e) => {
                    logging::warn(
                        "recovery",
                        &format!("自动/批量恢复中断任务 {} 失败: {}", task_id, e),
                    );
                    result.failed += 1;
                }
            }
        }

        for team_id in &state.team_ids {
            let still_paused = self
                .db
                .get_team(team_id)
                .ok()
                .flatten()
                .and_then(|t| TeamStatus::from_str_opt(&t.status))
                == Some(TeamStatus::Paused);
            if !still_paused {
                continue;
            }
            match self.resume_team(team_id) {
                Ok(detail) => {
                    result.resumed_teams += 1;
                    resumed_team_ids.insert(team_id.clone());
                    for member in detail.members {
                        if TaskStatus::from_str_opt(&member.status)
                            .is_some_and(TaskStatus::is_live)
                        {
                            resumed_task_ids.insert(member.id);
                        }
                    }
                }
                Err(e) => {
                    logging::warn(
                        "recovery",
                        &format!("自动/批量恢复中断小队 {} 失败: {}", team_id, e),
                    );
                    result.failed += 1;
                }
            }
        }

        for wf_id in &state.workflow_run_ids {
            let Ok(Some(run)) = self.db.get_workflow_run(wf_id) else {
                continue;
            };
            if run.status != WorkflowRunStatus::Paused {
                continue;
            }
            match self.resume_workflow_run(wf_id) {
                Ok(updated_run) => {
                    if !updated_run.status.is_active() {
                        continue;
                    }
                    result.resumed_workflows += 1;

                    let step_idx = updated_run.current_step_index.max(0) as usize;
                    let Some(current_step) = updated_run.steps.get(step_idx) else {
                        continue;
                    };

                    if let Some(ref linked_task_id) = current_step.linked_task_id {
                        if !resumed_task_ids.contains(linked_task_id) {
                            if let Ok(Some(task)) = self.db.get_task(linked_task_id) {
                                if TaskStatus::from_str_opt(&task.status)
                                    == Some(TaskStatus::Stopped)
                                {
                                    match self.recovery.validate_and_repair_task_worktree(&task) {
                                        WorktreeConsistencyOutcome::Blocked { reason } => {
                                            logging::warn(
                                                "recovery",
                                                &format!(
                                                    "工作流 {} 关联任务 {} 工作区异常，跳过自动续跑: {}",
                                                    wf_id, linked_task_id, reason
                                                ),
                                            );
                                            result.failed += 1;
                                        }
                                        WorktreeConsistencyOutcome::Healthy
                                        | WorktreeConsistencyOutcome::Repaired { .. } => {
                                            match self.send_to_task(
                                                linked_task_id,
                                                "上次运行因应用重启被中断，工作流已恢复，请从断点继续完成当前步骤。".to_string(),
                                                None,
                                                None,
                                                None,
                                                false,
                                                vec![],
                                            ) {
                                                Ok(_) => {
                                                    result.resumed_tasks += 1;
                                                    resumed_task_ids.insert(linked_task_id.clone());
                                                }
                                                Err(e) => {
                                                    logging::warn(
                                                        "recovery",
                                                        &format!(
                                                            "恢复工作流 {} 关联任务 {} 失败: {}",
                                                            wf_id, linked_task_id, e
                                                        ),
                                                    );
                                                    result.failed += 1;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if let Some(ref linked_team_id) = current_step.linked_team_id {
                        if !resumed_team_ids.contains(linked_team_id) {
                            let is_paused = self
                                .db
                                .get_team(linked_team_id)
                                .ok()
                                .flatten()
                                .and_then(|t| TeamStatus::from_str_opt(&t.status))
                                == Some(TeamStatus::Paused);
                            if is_paused {
                                match self.resume_team(linked_team_id) {
                                    Ok(_) => {
                                        result.resumed_teams += 1;
                                        resumed_team_ids.insert(linked_team_id.clone());
                                    }
                                    Err(e) => {
                                        logging::warn(
                                            "recovery",
                                            &format!(
                                                "恢复工作流 {} 关联小队 {} 失败: {}",
                                                wf_id, linked_team_id, e
                                            ),
                                        );
                                        result.failed += 1;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    logging::warn(
                        "recovery",
                        &format!("自动/批量恢复中断工作流 {} 失败: {}", wf_id, e),
                    );
                    result.failed += 1;
                }
            }
        }

        self.emit_event(
            "startup-recovery-changed",
            Option::<StartupRecoveryState>::None,
        );
        self.emit_tasks_changed();
        self.emit_teams_changed();
        Ok(result)
    }

    /// Triggered once right after the embedded MCP server finishes binding:
    /// if `AppSettings::auto_resume_interrupted` is enabled, automatically resumes all
    /// interrupted standalone tasks, paused teams & paused workflows from the prior session.
    pub fn maybe_auto_resume_interrupted(&self) {
        let auto_resume = self
            .db
            .load_settings()
            .map(|s| s.auto_resume_interrupted)
            .unwrap_or(false);
        if !auto_resume {
            if let Some(pending) = self.get_startup_recovery() {
                self.emit_event("startup-recovery-changed", Some(pending));
            }
            return;
        }
        if self.get_startup_recovery().is_none() {
            return;
        }
        match self.resume_interrupted_work() {
            Ok(res)
                if res.resumed_tasks > 0
                    || res.resumed_teams > 0
                    || res.resumed_workflows > 0 =>
            {
                logging::info(
                    "recovery",
                    &format!(
                        "启动自动恢复完成：续跑 {} 个独立任务、{} 个协作小队、{} 条工作流（失败 {}）",
                        res.resumed_tasks, res.resumed_teams, res.resumed_workflows, res.failed
                    ),
                );
                self.emit_event("startup-recovery-auto-resumed", res);
            }
            Ok(_) => {}
            Err(e) => {
                logging::warn("recovery", &format!("启动自动恢复中断任务失败: {}", e));
            }
        }
    }

    pub fn get_mcp_url(&self) -> String {
        self.mcp_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_team_mcp_secret(&self, secret: String) {
        let mut guard = self
            .team_mcp_secret
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = secret;
    }

    pub fn get_team_mcp_secret(&self) -> String {
        self.team_mcp_secret
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            self.emit_event("tasks-updated", tasks);
        }
    }

    /// Lightweight incremental update for a single task (avoids full-table reload + full-board churn).
    pub fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            self.emit_event("task-updated", task);
        }
    }

    /// Clears the frontend live-streaming buffer for `task_id`.
    pub(crate) fn clear_task_live_stream(&self, task_id: &str) {
        self.emit_event(
            "task-stream",
            TaskStreamEvent {
                task_id: task_id.to_string(),
                active: false,
                text: String::new(),
            },
        );
    }

    /// Atomically detaches and stops any active worker run for `task_id` AND
    /// clears its in-memory live stream buffer in the UI so stale output from
    /// an interrupted/superseded run can never linger into the next turn.
    pub(crate) fn detach_and_stop_task_worker(&self, task_id: &str) -> bool {
        let had_active = self.workers.detach_and_stop(task_id);
        self.clear_task_live_stream(task_id);
        had_active
    }

    pub fn emit_projects_changed(&self) {
        if let Ok(projects) = self.db.list_projects() {
            self.emit_event("projects-updated", projects);
        }
    }

    pub fn emit_master_messages_changed(&self) {
        if let Ok(msgs) = self.db.list_master_messages(200) {
            self.emit_event("master-messages-updated", msgs);
        }
    }

    pub fn emit_settings_changed(&self) {
        if let Ok(settings) = self.db.load_settings() {
            self.emit_event("settings-updated", settings);
        }
    }

    pub fn clear_turn_touched_tasks(&self) {
        self.turn_touched_task_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn record_turn_touched_task(&self, task_id: &str) {
        if task_id.trim().is_empty() {
            return;
        }
        let mut guard = self
            .turn_touched_task_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !guard.iter().any(|x| x == task_id) {
            guard.push(task_id.to_string());
        }
    }

    pub fn record_turn_dispatched_task(&self, task_id: &str) {
        self.record_turn_touched_task(task_id);
        let session_key = self.active_master_session_key();
        self.continuation
            .record_session_dispatch(&session_key, task_id);
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_dispatched_task(task_id);
    }

    pub fn notify_callback_batches_changed(&self) {
        let _ = self.system_callback_tx.send(CallbackSignal::CheckBatches);
    }

    pub fn take_turn_touched_tasks(&self) -> Vec<String> {
        let mut guard = self
            .turn_touched_task_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    pub fn clear_turn_ui_cards(&self) {
        self.turn_ui_cards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn record_turn_ui_card(&self, card: serde_json::Value) {
        let mut guard = self
            .turn_ui_cards
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        record_ui_card_into(&mut guard, card);
    }

    pub fn take_turn_ui_cards(&self) -> Vec<serde_json::Value> {
        let mut guard = self
            .turn_ui_cards
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    pub fn emit_ui_action(&self, kind: &str, payload: serde_json::Value) {
        self.emit_event(
            "ui-action",
            UiActionEvent {
                kind: kind.to_string(),
                payload,
            },
        );
    }

    pub fn emit_health_changed(&self) {
        let status = self.check_health();
        self.emit_event("health-updated", status);
    }

    pub fn get_master_runtime_state(&self) -> MasterRuntimeState {
        let _ = self.compute_master_context_usage();
        self.master_runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn compute_master_context_usage(&self) -> MasterContextUsage {
        let settings = self.db.load_settings().unwrap_or_default();
        let used = self
            .db
            .get_setting(master::MASTER_CONTEXT_USED_TOKENS_KEY)
            .ok()
            .flatten()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|&v| v > 0);
        let window = self
            .db
            .get_setting(master::MASTER_CONTEXT_WINDOW_KEY)
            .ok()
            .flatten()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|&v| v > 0);
        let recent = self.db.list_master_messages(120).unwrap_or_default();
        let (uncompacted, _) = master::slice_uncompacted_messages(&recent, 120);
        let usage = master::evaluate_master_context_usage(
            used,
            window,
            &settings.master_provider,
            &settings.master_model,
            uncompacted,
        );
        {
            let mut rt = self
                .master_runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.context_usage = usage.clone();
        }
        usage
    }

    pub fn emit_master_context_usage(&self) -> MasterContextUsage {
        let usage = self.compute_master_context_usage();
        self.emit_event("master-context-usage", usage.clone());
        usage
    }

    pub fn record_master_turn_usage(
        &self,
        used_tokens: Option<i64>,
        context_window: Option<i64>,
    ) {
        if let Some(used) = used_tokens.filter(|&v| v > 0) {
            let _ = self
                .db
                .set_setting(master::MASTER_CONTEXT_USED_TOKENS_KEY, &used.to_string());
        }
        if let Some(win) = context_window.filter(|&v| v > 0) {
            let _ = self
                .db
                .set_setting(master::MASTER_CONTEXT_WINDOW_KEY, &win.to_string());
        }
        let _ = self.emit_master_context_usage();
    }

    pub fn clear_master_context_usage(&self) {
        let _ = self
            .db
            .set_setting(master::MASTER_CONTEXT_USED_TOKENS_KEY, "");
        let _ = self.db.set_setting(master::MASTER_CONTEXT_WINDOW_KEY, "");
        let _ = self.emit_master_context_usage();
    }

    pub fn is_master_busy(&self) -> bool {
        self.master_runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .busy
    }

    pub fn emit_master_busy(&self, busy: bool, status_text: &str) {
        {
            let mut rt = self
                .master_runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.busy = busy;
            rt.status_text = if busy {
                status_text.to_string()
            } else {
                String::new()
            };
        }
        self.emit_event(
            "master-busy",
            MasterBusyEvent {
                busy,
                status_text: status_text.to_string(),
            },
        );
    }

    pub fn emit_master_stream(&self, stream: MasterStreamEvent) {
        {
            let mut rt = self
                .master_runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.stream = stream.clone();
        }
        self.emit_event("master-stream", stream);
    }

    pub fn emit_master_trace(&self, trace: MasterTraceEvent) {
        {
            let mut rt = self
                .master_runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.trace = trace.clone();
        }
        self.emit_event("master-trace", trace);
    }

    pub fn emit_event<T: serde::Serialize>(&self, event: &str, payload: T) {
        emit_serialized(self.host.as_ref(), event, &payload);
    }

    pub(crate) fn send_native_notification(&self, title: &str, body: &str) {
        let enabled = self
            .db
            .load_settings()
            .map(|s| s.notifications_enabled)
            .unwrap_or(true);
        if !enabled {
            return;
        }
        self.host.notify(title, body);
    }

    // ---------- Lifecycle & Shutdown ----------

    pub fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        logging::info("orchestrator", "正在关闭所有 Worker 与常驻总控进程...");
        self.workers.stop_all();
        let pid = self.master_acp_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            kill_process_group(pid);
        }
        if let Ok(mut guard) = self.master_acp.try_lock() {
            if let Some(ref mut client) = *guard {
                client.kill();
            }
            *guard = None;
        }
    }

    pub fn cancel_master_turn(&self) -> bool {
        self.master_cancel_requested.store(true, Ordering::SeqCst);
        let session_key = self.active_master_session_key();
        self.continuation.mark_user_cancelled(&session_key);
        let pid = self.master_acp_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            logging::info("orchestrator", &format!("用户手动中止总控进程 (pid={})", pid));
            kill_process_group(pid);
            self.emit_master_stream(MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            });
            self.emit_master_trace(MasterTraceEvent {
                active: false,
                steps: vec![],
            });
            self.emit_master_busy(false, "");
            return true;
        }
        false
    }

    // ---------- Skills Registry ----------

    pub fn list_skills(&self) -> Vec<crate::skills::SkillDef> {
        let locale = i18n::normalize_locale(
            &self
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let installed = self.get_installed_provider_ids();
        let projects = self.db.list_projects().unwrap_or_default();
        crate::skills::list_skills(locale, &installed, &projects)
    }

    pub fn reload_skills(&self) -> Vec<crate::skills::SkillDef> {
        let skills = self.list_skills();
        self.emit_event("skills-changed", &skills);
        skills
    }

    // ---------- Master Console Coordination ----------

    pub async fn send_master_user_message(
        self: &Arc<Self>,
        content: String,
        attachment_ids: Vec<String>,
        skill_id: Option<String>,
        client_message_id: Option<String>,
        quoted_message_id: Option<String>,
        related_task_ids: Vec<String>,
    ) -> Result<MasterMessage> {
        let resolved_attachments = self.db.get_attachments_by_ids(
            &attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        let locale = i18n::normalize_locale(
            &self
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let projects = self.db.list_projects().unwrap_or_default();
        let normalized_skill_id = skill_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let formatted_text = crate::skills::format_user_display_text(
            normalized_skill_id,
            &content,
            locale,
            &projects,
        );
        if formatted_text.is_none() && resolved_attachments.is_empty() {
            return Err(anyhow!("消息不能为空"));
        }
        let display_text = formatted_text.unwrap_or_else(|| match locale {
            i18n::Locale::EnUs => "Please review the attached image(s).".to_string(),
            i18n::Locale::ZhCn => "请查看附带的图片".to_string(),
        });
        let resolved_playbook = crate::skills::resolve_playbook(
            normalized_skill_id,
            &display_text,
            locale,
            &projects,
        );

        let clean_client_id = client_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let fingerprint = build_master_send_fingerprint(&display_text, &resolved_attachments);

        let clean_quoted_id = quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut clean_related_ids: Vec<String> = Vec::new();
        for raw_id in related_task_ids {
            let trimmed = raw_id.trim();
            if !trimmed.is_empty() && !clean_related_ids.iter().any(|x| x == trimmed) {
                clean_related_ids.push(trimmed.to_string());
                if clean_related_ids.len() >= 20 {
                    break;
                }
            }
        }

        let user_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "user".to_string(),
            content: display_text.clone(),
            related_task_ids: clean_related_ids,
            attachments: resolved_attachments.clone(),
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: clean_quoted_id,
            created_at: Utc::now().timestamp_millis(),
        };

        // Atomic in-flight + DB idempotent dedup check (never held across `.await`).
        let _in_flight_guard: InFlightMasterSendGuard = {
            let mut in_flight = self
                .in_flight_master_sends
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            let dup_in_flight = in_flight.iter().any(|entry| {
                entry.fingerprint == fingerprint
                    || (clean_client_id.is_some() && entry.client_message_id == clean_client_id)
            });
            if dup_in_flight {
                logging::info(
                    "orchestrator",
                    "忽略并发重复的总控用户消息（相同请求正在处理中）",
                );
                let existing = self
                    .db
                    .find_latest_matching_master_user_message(
                        &display_text,
                        &resolved_attachments,
                        clean_client_id.as_deref(),
                    )
                    .ok()
                    .flatten()
                    .unwrap_or(user_msg);
                return Ok(existing);
            }

            let master_is_busy = !in_flight.is_empty() || self.is_master_busy();
            match self.db.append_master_user_message_idempotent(
                &user_msg,
                clean_client_id.as_deref(),
                master_is_busy,
                MASTER_USER_DEDUP_WINDOW_MS,
            )? {
                MasterUserMessageInsertOutcome::Inserted(_) => {
                    self.emit_master_messages_changed();
                }
                MasterUserMessageInsertOutcome::ReusedPendingUser(existing) => {
                    logging::info(
                        "orchestrator",
                        &format!(
                            "复用重启前未回复的同内容用户消息 ({})，避免重复落库",
                            existing.id
                        ),
                    );
                }
                MasterUserMessageInsertOutcome::DuplicateByClientId(existing)
                | MasterUserMessageInsertOutcome::DuplicateRecent(existing) => {
                    logging::info(
                        "orchestrator",
                        &format!("幂等去重命中历史消息 ({})，跳过重复执行", existing.id),
                    );
                    return Ok(existing);
                }
            }

            let token = self.in_flight_send_seq.fetch_add(1, Ordering::Relaxed);
            in_flight.push(InFlightMasterSend {
                token,
                fingerprint,
                client_message_id: clean_client_id,
            });
            InFlightMasterSendGuard {
                in_flight: Arc::clone(&self.in_flight_master_sends),
                token,
            }
        };

        if is_pure_status_fast_path(
            normalized_skill_id,
            &content,
            !resolved_attachments.is_empty(),
            locale,
            &projects,
        ) {
            let tasks = self.db.list_tasks(false).unwrap_or_default();
            let teams = self.db.list_teams(50).unwrap_or_default();
            let pending_approvals = self.list_pending_approvals();
            let fast = build_fast_status_reply(
                locale,
                &projects,
                &tasks,
                &teams,
                pending_approvals.len(),
            );
            let assistant_msg = MasterMessage {
                id: Uuid::new_v4().to_string(),
                role: "assistant".to_string(),
                content: fast.clean_text,
                related_task_ids: vec![],
                attachments: vec![],
                ui_cards: fast.ui_cards,
                next_actions: fast.next_actions,
                quoted_message_id: None,
                created_at: Utc::now().timestamp_millis(),
            };
            self.db.append_master_message(&assistant_msg)?;
            self.emit_master_messages_changed();
            self.emit_tasks_changed();
            self.emit_teams_changed();
            return Ok(assistant_msg);
        }

        let _guard = self.master_lock.lock().await;
        self.master_cancel_requested.store(false, Ordering::SeqCst);
        let active_session_key = self.active_master_session_key();
        self.continuation.on_new_user_turn(&active_session_key);
        self.master_session_switched_in_turn
            .store(false, Ordering::SeqCst);
        self.clear_turn_touched_tasks();
        self.clear_turn_ui_cards();
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin_turn_batch();
        self.emit_master_busy(true, "总控大管家正在调度...");

        let reply_res = master::run_master_turn(
            self,
            &display_text,
            &resolved_attachments,
            false,
            resolved_playbook.as_ref(),
        )
        .await;
        let was_cancelled = self.master_cancel_requested.swap(false, Ordering::SeqCst);

        // If the app is shutting down / restarting, NEVER persist a truncated, empty,
        // or bogus "已处理完成。" assistant reply. Leaving the user's message cleanly
        // unanswered allows seamless idempotent retry after restart.
        if self.shutting_down.load(Ordering::SeqCst) {
            self.emit_master_stream(MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            });
            self.emit_master_trace(MasterTraceEvent {
                active: false,
                steps: vec![],
            });
            self.emit_master_busy(false, "");
            return Ok(user_msg);
        }

        let reply_ok = reply_res.is_ok();
        let reply_text = match reply_res {
            Ok(text) => text,
            Err(e) if was_cancelled => {
                let loc = i18n::normalize_locale(
                    &self
                        .db
                        .load_settings()
                        .map(|s| s.language)
                        .unwrap_or_default(),
                );
                let _ = e;
                match loc {
                    i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                    i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                }
            }
            Err(e) => format!("总控执行出错：{}", e),
        };

        let touched_task_ids = self.take_turn_touched_tasks();
        let turn_cards = self.take_turn_ui_cards();
        let extracted = crate::directives::extract_master_directives(&reply_text);
        let ui_cards =
            crate::directives::merge_structured_ui_cards(extracted.ui_cards, turn_cards);
        let assistant_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "assistant".to_string(),
            content: extracted.clean_text,
            related_task_ids: touched_task_ids,
            attachments: vec![],
            ui_cards,
            next_actions: extracted.next_actions,
            quoted_message_id: None,
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.append_master_message(&assistant_msg)?;
        // Emit persisted message FIRST, then clear stream, trace & busy to prevent UI height-collapse flash
        self.emit_master_messages_changed();
        let latest_context_usage = self.emit_master_context_usage();
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seal_turn_batch();
        self.notify_callback_batches_changed();
        self.emit_master_stream(MasterStreamEvent {
            active: false,
            role: "assistant".to_string(),
            text: String::new(),
        });
        self.emit_master_trace(MasterTraceEvent {
            active: false,
            steps: vec![],
        });
        self.emit_master_busy(false, "");
        self.emit_tasks_changed();
        self.emit_projects_changed();
        // If a Master MCP tool (e.g. `restore_past_session`) switched the active session during
        // this turn, drop the warm ACP process now (after the confirmation reply is saved) so the
        // very next user turn connects cleanly to the restored session's conversation ID.
        let session_switched = self
            .master_session_switched_in_turn
            .swap(false, Ordering::SeqCst);
        if session_switched {
            master::drop_warm_master(self).await;
        }
        drop(_guard);

        // Background idle-gap auto-compaction when real context usage crosses ratio/cap threshold
        if reply_ok && !was_cancelled && !session_switched && latest_context_usage.should_auto_compact {
            self.maybe_spawn_auto_compact();
        }
        Ok(assistant_msg)
    }

    /// Spawns a single non-overlapping background auto-compaction pass during the idle gap
    /// right after a Master turn finishes, serializing cleanly on `master_lock`.
    pub fn maybe_spawn_auto_compact(self: &Arc<Self>) {
        if self
            .master_auto_compacting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let orch = Arc::clone(self);
        self.runtime.spawn(async move {
            struct AutoCompactGuard(Arc<AtomicBool>);
            impl Drop for AutoCompactGuard {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _flag_guard = AutoCompactGuard(Arc::clone(&orch.master_auto_compacting));

            let guard = orch.master_lock.lock().await;
            let current = orch.compute_master_context_usage();
            if !current.should_auto_compact {
                drop(guard);
                return;
            }
            let res = orch.compact_master_context_locked(true).await;
            drop(guard);

            match res {
                Ok(_) => {
                    logging::info(
                        "master-compact",
                        "已根据底层真实上下文占用自动完成总控会话压缩并预热新会话",
                    );
                    if let Err(e) = master::prewarm_master(&orch).await {
                        logging::warn(
                            "master-compact",
                            &format!("自动压缩后预热常驻总控失败（将在下次对话时按需拉起）: {}", e),
                        );
                    }
                }
                Err(e) => {
                    logging::warn(
                        "master-compact",
                        &format!("自动压缩总控上下文跳过或失败: {}", e),
                    );
                }
            }
        });
    }

fn derive_archived_session_title(messages: &[MasterMessage], locale: i18n::Locale) -> String {
    for m in messages {
        if m.role != "user" {
            continue;
        }
        let first_line = m
            .content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        // Strip leading `[/cmd]` skill pill tag if present
        let stripped = if let Some(rest) = first_line.strip_prefix("[/") {
            rest.split_once(']')
                .map(|(_, after)| after.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(first_line)
        } else {
            first_line
        };
        if !stripped.is_empty() {
            let mut title: String = stripped.chars().take(28).collect();
            if stripped.chars().count() > 28 {
                title.push('…');
            }
            return title;
        }
    }
    match locale {
        i18n::Locale::EnUs => "Archived session".to_string(),
        i18n::Locale::ZhCn => "历史归档会话".to_string(),
    }
}

    pub async fn reset_master_context(self: &Arc<Self>) -> Result<()> {
        let _guard = self.master_lock.lock().await;
        let prev_session_key = self.active_master_session_key();
        self.continuation.reset_session(&prev_session_key);
        let mut settings = self.db.load_settings()?;
        let prev_conv_id = settings.master_conversation_id.clone();
        let locale = i18n::normalize_locale(&settings.language);

        // Silently archive the current session with an auto-derived title and distilled
        // summary (instead of physically deleting history) so Master can recall earlier
        // discussions on demand via `recall_past_sessions` with zero extra UI clutter.
        let recent_msgs = self.db.list_master_messages(100).unwrap_or_default();
        if !recent_msgs.is_empty() {
            let derived_title = Self::derive_archived_session_title(&recent_msgs, locale);
            let prior_stored = self
                .db
                .get_setting(master::MASTER_COMPACTED_SUMMARY_KEY)
                .ok()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let (uncompacted, prior_divider) =
                master::slice_uncompacted_messages(&recent_msgs, 40);
            let prior = prior_stored.or(prior_divider);
            let summary = if !uncompacted.is_empty() {
                master::build_deterministic_compaction_digest(
                    uncompacted,
                    prior.as_deref(),
                    locale,
                )
            } else {
                prior.unwrap_or_default()
            };
            let _ = self.db.archive_active_master_session(
                &derived_title,
                &summary,
                prev_conv_id.as_deref(),
            )?;
        }

        settings.master_conversation_id = None;
        self.db.save_settings(&settings)?;
        let _ = self.db.set_setting(master::MASTER_COMPACTED_SUMMARY_KEY, "");
        let _ = self.db.set_setting(master::MASTER_SESSION_BINDING_KEY, "");
        self.clear_master_context_usage();
        let _ = master::reset_warm_master(self).await;
        self.emit_settings_changed();
        self.emit_master_messages_changed();
        Ok(())
    }

    /// Restores an archived Master session from the MCP orchestration plane without deadlocking
    /// on `master_lock` (the active Master turn already holds `master_lock`). Updates the active
    /// session & UI chat stream immediately and defers dropping the warm ACP process until the
    /// current confirmation turn finishes.
    pub fn restore_past_session_from_mcp(
        &self,
        session_id: &str,
    ) -> Result<(crate::migrations::MasterSession, i64)> {
        let prev_session_key = self.active_master_session_key();
        self.continuation.reset_session(&prev_session_key);
        let mut settings = self.db.load_settings()?;
        let prev_conv_id = settings.master_conversation_id.clone();
        let locale = i18n::normalize_locale(&settings.language);

        let recent_msgs = self.db.list_master_messages(100).unwrap_or_default();
        let outgoing_title = Self::derive_archived_session_title(&recent_msgs, locale);
        let (uncompacted, prior_divider) = master::slice_uncompacted_messages(&recent_msgs, 40);
        let outgoing_summary = if !uncompacted.is_empty() {
            master::build_deterministic_compaction_digest(
                uncompacted,
                prior_divider.as_deref(),
                locale,
            )
        } else {
            prior_divider.unwrap_or_default()
        };

        let (restored, msg_count) = self.db.restore_archived_master_session(
            session_id,
            &outgoing_title,
            &outgoing_summary,
            prev_conv_id.as_deref(),
        )?;

        settings.master_conversation_id = restored.conversation_id.clone();
        self.db.save_settings(&settings)?;
        let _ = self.db.set_setting(master::MASTER_COMPACTED_SUMMARY_KEY, "");
        let _ = self.db.set_setting(master::MASTER_SESSION_BINDING_KEY, "");
        self.master_session_switched_in_turn
            .store(true, Ordering::SeqCst);
        self.clear_master_context_usage();
        self.emit_settings_changed();
        self.emit_master_messages_changed();
        Ok((restored, msg_count))
    }

    /// Direct UI command entry point to restore an archived Master session immediately
    /// (acquires `master_lock` and resets the warm ACP process in place, zero LLM wait).
    pub async fn restore_past_session(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<(crate::migrations::MasterSession, i64)> {
        let _guard = self.master_lock.lock().await;
        let res = self.restore_past_session_from_mcp(session_id)?;
        self.master_session_switched_in_turn
            .store(false, Ordering::SeqCst);
        master::drop_warm_master(self).await;
        Ok(res)
    }

    pub async fn compact_master_context(self: &Arc<Self>) -> Result<MasterMessage> {
        let _guard = self.master_lock.lock().await;
        self.compact_master_context_locked(false).await
    }

    async fn compact_master_context_locked(
        self: &Arc<Self>,
        is_auto: bool,
    ) -> Result<MasterMessage> {
        self.master_cancel_requested.store(false, Ordering::SeqCst);

        let locale = i18n::normalize_locale(
            &self
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let pre_usage = self.compute_master_context_usage();
        let busy_text = match (is_auto, locale) {
            (true, i18n::Locale::ZhCn) => "正在自动优化总控会话上下文...",
            (true, i18n::Locale::EnUs) => "Auto-compacting Master context...",
            (false, i18n::Locale::ZhCn) => "正在压缩总控会话上下文...",
            (false, i18n::Locale::EnUs) => "Compacting Master context...",
        };
        self.emit_master_busy(true, busy_text);

        struct BusyResetGuard<'a>(&'a Orchestrator);
        impl Drop for BusyResetGuard<'_> {
            fn drop(&mut self) {
                self.0.emit_master_busy(false, "");
            }
        }
        let _busy_guard = BusyResetGuard(self);

        let all_recent = self.db.list_master_messages(100)?;
        let (uncompacted, prior_divider_summary) =
            master::slice_uncompacted_messages(&all_recent, 48);
        if uncompacted.is_empty() {
            return Err(anyhow!(match locale {
                i18n::Locale::ZhCn => "当前没有需要压缩的新对话上下文",
                i18n::Locale::EnUs => "No new conversation messages to compact",
            }));
        }

        let stored_prior = self
            .db
            .get_setting(master::MASTER_COMPACTED_SUMMARY_KEY)
            .ok()
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let prior_summary = stored_prior.or(prior_divider_summary);

        let summary = master::distill_master_session_summary(
            self,
            uncompacted,
            prior_summary.as_deref(),
            locale,
            is_auto,
        )
        .await;

        // Reset underlying CLI session to a brand-new 0-history lightweight session
        let mut settings = self.db.load_settings()?;
        settings.master_conversation_id = None;
        self.db.save_settings(&settings)?;
        let _ = master::reset_warm_master(self).await;

        // Persist distilled structured summary for transient injection (alongside verbatim hot tail) on next turn
        self.db
            .set_setting(master::MASTER_COMPACTED_SUMMARY_KEY, &summary)?;

        // Keep visible chat history intact and append 1 clean compaction divider message
        let header = match (is_auto, locale) {
            (true, i18n::Locale::ZhCn) => {
                if let (Some(used), Some(win)) = (pre_usage.used_tokens, pre_usage.context_window) {
                    format!(
                        "📦 已自动压缩会话上下文（底层占用 {} / {}，已轻量重建并保留近期对话）",
                        master::format_compact_tokens_label(used),
                        master::format_compact_tokens_label(win)
                    )
                } else {
                    "📦 已自动压缩会话上下文（底层会话已轻量重建并保留近期对话）".to_string()
                }
            }
            (true, i18n::Locale::EnUs) => {
                if let (Some(used), Some(win)) = (pre_usage.used_tokens, pre_usage.context_window) {
                    format!(
                        "📦 Session auto-compacted ({} / {} → fresh lightweight session with recent turns preserved)",
                        master::format_compact_tokens_label(used),
                        master::format_compact_tokens_label(win)
                    )
                } else {
                    "📦 Session auto-compacted (fresh lightweight session with recent turns preserved)"
                        .to_string()
                }
            }
            (false, i18n::Locale::ZhCn) => {
                "📦 已压缩会话上下文（底层会话已重建，已保留近期对话与要点）".to_string()
            }
            (false, i18n::Locale::EnUs) => {
                "📦 Session context compacted (fresh lightweight session with recent turns preserved)"
                    .to_string()
            }
        };
        let divider_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "system_event".to_string(),
            content: format!("{}\n\n{}", header, summary),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.append_master_message(&divider_msg)?;
        self.clear_master_context_usage();
        self.emit_settings_changed();
        self.emit_master_messages_changed();

        Ok(divider_msg)
    }

    // ---------- Background Loops ----------

    async fn run_worker_event_loop(
        self: Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<WorkerEvent>,
    ) {
        while let Some(evt) = rx.recv().await {
            match evt {
                WorkerEvent::Init {
                    task_id,
                    run_id,
                    conversation_id,
                    model,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.clear_task_live_stream(&task_id);
                    let _ = self
                        .db
                        .update_task_conversation_id(&task_id, &conversation_id);
                    if let Some(ref m) = model {
                        if !m.trim().is_empty() {
                            let _ = self.db.update_task_model(&task_id, m.trim());
                        }
                    }
                    let model_note = model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|m| format!(" · 模型: {}", m))
                        .unwrap_or_default();
                    if let Ok(ev) = self.db.append_task_event(
                        &task_id,
                        "init",
                        None,
                        None,
                        &format!("会话已建立 ({}){}", conversation_id, model_note),
                    ) {
                        self.emit_event("task-event", ev);
                    }
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::Preview {
                    task_id,
                    run_id,
                    summary_text,
                    step_kind,
                    total_tokens,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self.db.update_task_progress(
                        &task_id,
                        &summary_text,
                        &step_kind,
                        total_tokens,
                    );
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::Stream {
                    task_id,
                    run_id,
                    active,
                    text,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.emit_event(
                        "task-stream",
                        TaskStreamEvent {
                            task_id,
                            active,
                            text,
                        },
                    );
                }
                WorkerEvent::Step {
                    task_id,
                    run_id,
                    step_index,
                    step_type,
                    summary_text,
                    raw_content,
                    total_tokens,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self.db.update_task_progress(
                        &task_id,
                        &summary_text,
                        crate::models::STEP_KIND_STEP,
                        total_tokens,
                    );
                    if let Ok(ev) = self.db.append_task_event(
                        &task_id,
                        "step",
                        step_index,
                        Some(&step_type),
                        &raw_content,
                    ) {
                        self.emit_event("task-event", ev);
                    }
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::ApprovalRequested { run_id, approval } => {
                    if !self.workers.is_current_run(&approval.task_id, run_id) {
                        self.cancel_task_approvals(&approval.task_id);
                        continue;
                    }
                    self.apply_approval_requested(&approval);
                }
                WorkerEvent::ApprovalResolved {
                    task_id,
                    run_id,
                    approval_id,
                    allowed,
                    allow_task,
                    title,
                } => {
                    // Always notify frontend to remove the approval card (even on cancel/stale run)
                    self.emit_event(
                        "approval-resolved",
                        serde_json::json!({
                            "approvalId": approval_id,
                            "taskId": task_id,
                            "allowed": allowed,
                            "allowTask": allow_task,
                        }),
                    );
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    let status_text = if allow_task {
                        format!("已放行本任务后续权限，继续: {}", title)
                    } else if allowed {
                        format!("已批准权限，继续: {}", title)
                    } else {
                        format!("已拒绝权限，等待 Agent 调整: {}", title)
                    };
                    let _ = self.db.update_task_status_if(
                        &task_id,
                        &["waiting_input", "running"],
                        "running",
                        Some(&status_text),
                        None,
                        None,
                        None,
                    );
                    self.emit_task_updated(&task_id);
                }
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
                        logging::warn("guardrails", &format!("写入 worker shell 审计日志失败: {}", e));
                    }
                }
                WorkerEvent::Done {
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.cancel_task_approvals(&task_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);

                    let task_opt = self.db.get_task(&task_id).ok().flatten();

                    // Offload potentially slow `git::get_diff` off the single worker event loop
                    // so other concurrent workers' Stream/Step/Approval/Done events never stall.
                    // Keep `run_id` registered until `DoneSettled` so any superseding run, stop,
                    // archive, or delete still invalidates this settling completion cleanly.
                    if let Some(ref t) = task_opt {
                        if t.tracks_code_diff() {
                            let workdir = t.workdir.clone();
                            let base_branch = t.base_branch.clone();
                            let isolation_type = t.isolation_type.clone();
                            let tx = self.worker_event_tx.clone();
                            self.runtime.spawn(async move {
                                let diff_opt = tokio::task::spawn_blocking(move || {
                                    git::get_diff(
                                        &workdir,
                                        base_branch.as_deref(),
                                        &isolation_type,
                                    )
                                })
                                .await
                                .ok()
                                .and_then(|r| r.ok());
                                let _ = tx.send(WorkerEvent::DoneSettled {
                                    task_id,
                                    run_id,
                                    response,
                                    total_tokens,
                                    denied_actions,
                                    diff_opt,
                                });
                            });
                            continue;
                        }
                    }

                    self.settle_worker_done(
                        task_id,
                        run_id,
                        response,
                        total_tokens,
                        denied_actions,
                        None,
                    );
                }
                WorkerEvent::DoneSettled {
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                    diff_opt,
                } => {
                    self.settle_worker_done(
                        task_id,
                        run_id,
                        response,
                        total_tokens,
                        denied_actions,
                        diff_opt,
                    );
                }
                WorkerEvent::Error {
                    task_id,
                    run_id,
                    message,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.cancel_task_approvals(&task_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let status_updated = self
                        .db
                        .update_task_status_if(
                            &task_id,
                            &["running", "waiting_input", "queued"],
                            "error",
                            Some("执行出错，请查看详情"),
                            None,
                            Some(&message),
                            None,
                        )
                        .unwrap_or(false);
                    if status_updated {
                        if let Ok(ev) =
                            self.db
                                .append_task_event(&task_id, "error", None, None, &message)
                        {
                            self.emit_event("task-event", ev);
                        }
                    }
                    // Release worker run slot ONLY AFTER DB status & event writes complete.
                    self.workers.finish_run(&task_id, run_id);
                    self.emit_event(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    if !status_updated {
                        continue;
                    }
                    self.emit_tasks_changed();

                    let task_opt = self.db.get_task(&task_id).ok().flatten();
                    self.on_task_terminal_state(task_opt.as_ref(), &task_id, "error", None, true);
                    if let Some(tid) = task_opt.as_ref().and_then(|t| t.team_id.as_deref()) {
                        self.emit_teams_changed();
                        self.reconcile_team_lifecycle(tid);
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
                            "error",
                            &t.project_name,
                            &t.title,
                            Some(&short_err),
                            loc,
                        );
                        self.send_native_notification(&notif.title, &notif.body);
                        let _ = self.system_callback_tx.send(CallbackSignal::Event(
                            SystemCallbackEvent::new(
                                t.id,
                                t.project_name,
                                t.title,
                                "error",
                                message,
                            )
                            .with_project_id(t.project_id)
                            .with_workflow(t.workflow_run_id, t.workflow_step_id),
                        ));
                    }
                }
                WorkerEvent::Stopped { task_id, run_id } => {
                    // Crucial: ignore Stopped emitted by an old run superseded by send_to_task!
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.cancel_task_approvals(&task_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let status_updated = self
                        .db
                        .update_task_status_if(
                            &task_id,
                            &["running", "waiting_input", "queued"],
                            "stopped",
                            Some("已停止（可随时续跑）"),
                            None,
                            None,
                            None,
                        )
                        .unwrap_or(false);
                    if status_updated {
                        if let Ok(ev) = self
                            .db
                            .append_task_event(&task_id, "stopped", None, None, "进程已中止")
                        {
                            self.emit_event("task-event", ev);
                        }
                    }
                    // Release worker run slot ONLY AFTER DB status & event writes complete.
                    self.workers.finish_run(&task_id, run_id);
                    self.emit_event(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    if !status_updated {
                        continue;
                    }
                    let task_opt = self.db.get_task(&task_id).ok().flatten();
                    self.on_task_terminal_state(task_opt.as_ref(), &task_id, "stopped", None, true);
                    self.emit_tasks_changed();
                    if let Some(tid) = task_opt.as_ref().and_then(|t| t.team_id.as_deref()) {
                        self.emit_teams_changed();
                        self.reconcile_team_lifecycle(tid);
                    }
                }
            }
        }
    }

    fn settle_worker_done(
        self: &Arc<Self>,
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
        diff_opt: Option<crate::models::DiffResult>,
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

        let (new_status, step_text, waiting_reason, cb_kind) = if !denied_actions.is_empty() {
            let reason = format!("部分操作未获授权：{}", denied_actions.join("、"));
            (
                "waiting_input",
                "部分操作待处理",
                Some(reason),
                "waiting_input",
            )
        } else {
            ("done", "已完成，待验收", None, "done")
        };

        let status_updated = self
            .db
            .update_task_status_if(
                &task_id,
                &["running", "waiting_input", "queued"],
                new_status,
                Some(step_text),
                Some(full_summary),
                None,
                waiting_reason.as_deref(),
            )
            .unwrap_or(false);
        if status_updated {
            if let Ok(ev) = self.db.append_task_event(
                &task_id,
                cb_kind,
                None,
                Some("agent_response"),
                if response.trim().is_empty() {
                    waiting_reason.as_deref().unwrap_or("执行结束")
                } else {
                    &response
                },
            ) {
                self.emit_event("task-event", ev);
            }
        }

        // Release worker run slot ONLY AFTER all async git diff & DB writes complete.
        self.workers.finish_run(&task_id, run_id);

        // Clear stream AFTER persisting done event to prevent UI collapse flash
        self.emit_event(
            "task-stream",
            TaskStreamEvent {
                task_id: task_id.clone(),
                active: false,
                text: String::new(),
            },
        );
        if !status_updated {
            return;
        }
        self.emit_tasks_changed();

        let updated_task = self.db.get_task(&task_id).ok().flatten();
        let promoted_downstream = self.on_task_terminal_state(
            updated_task.as_ref().or(task_opt.as_ref()),
            &task_id,
            new_status,
            total_tokens,
            true,
        );

        // Auto-drain any user-queued follow-up instructions seamlessly once the turn
        // finishes cleanly (`done`), skipping intermediate completion notifications.
        if new_status == "done" && self.drain_queued_followups_if_any(&task_id) {
            return;
        }
        if let Some(tid) = updated_task.as_ref().and_then(|t| t.team_id.as_deref()) {
            self.emit_teams_changed();
            if new_status == "done" {
                self.check_pending_team_mentions_on_idle(&task_id);
            }
            self.reconcile_team_lifecycle(tid);
        } else if let Some(t) = updated_task {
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
            self.send_native_notification(&notif.title, &notif.body);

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

            if new_status == "done" {
                self.spawn_post_task_governance_and_notify(t, base_detail, promoted_downstream);
            } else {
                let _ = self.system_callback_tx.send(CallbackSignal::Event(
                    SystemCallbackEvent::new(
                        t.id,
                        t.project_name,
                        t.title,
                        cb_kind,
                        base_detail,
                    )
                    .with_project_id(t.project_id)
                    .with_workflow(t.workflow_run_id, t.workflow_step_id)
                    .with_auto_promoted_downstream(promoted_downstream),
                ));
            }
        }
    }

    async fn run_system_callback_loop(
        self: Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<CallbackSignal>,
    ) {
        while let Some(first) = rx.recv().await {
            let mut incoming_events: Vec<SystemCallbackEvent> = Vec::new();
            let mut check_batches = false;
            match first {
                CallbackSignal::Event(ev) => incoming_events.push(ev),
                CallbackSignal::CheckBatches => check_batches = true,
            }

            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            while let Ok(more) = rx.try_recv() {
                match more {
                    CallbackSignal::Event(ev) => {
                        if let Some(existing) =
                            incoming_events.iter_mut().find(|e| e.task_id == ev.task_id)
                        {
                            *existing = ev;
                        } else {
                            incoming_events.push(ev);
                        }
                    }
                    CallbackSignal::CheckBatches => check_batches = true,
                }
            }

            let mut live_statuses = self.db.list_task_status_map().unwrap_or_default();
            if let Ok(teams) = self.db.list_teams(48) {
                for team in teams {
                    live_statuses.insert(format!("team:{}", team.id), team.status);
                }
            }
            let mut flush_groups: Vec<Vec<SystemCallbackEvent>> = Vec::new();
            {
                let mut tracker = self
                    .report_batches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut standalone: Vec<SystemCallbackEvent> = Vec::new();
                for ev in incoming_events {
                    let ready = tracker.ingest(ev, &live_statuses);
                    if ready.len() > 1 {
                        flush_groups.push(ready);
                    } else if ready.len() == 1 {
                        standalone.extend(ready);
                    }
                }
                if !standalone.is_empty() {
                    flush_groups.push(standalone);
                }
                if check_batches {
                    flush_groups.extend(tracker.drain_ready_batches(&live_statuses));
                }
            }

            // Merge any consecutive groups that arrived in the same window into ONE single report
            let mut batch: Vec<SystemCallbackEvent> = Vec::new();
            for group in flush_groups {
                for ev in group {
                    if let Some(existing) = batch.iter_mut().find(|e| e.task_id == ev.task_id) {
                        *existing = ev;
                    } else {
                        batch.push(ev);
                    }
                }
            }
            if batch.is_empty() {
                continue;
            }

            let related_ids: Vec<String> = batch.iter().map(|e| e.task_id.clone()).collect();
            let _guard = self.master_lock.lock().await;
            let plan = self.resolve_callback_batch_plan(&batch);
            let is_autonomous = plan.directive.is_autonomous();
            self.master_cancel_requested.store(false, Ordering::SeqCst);
            self.master_session_switched_in_turn
                .store(false, Ordering::SeqCst);

            if is_autonomous {
                self.clear_turn_touched_tasks();
                self.clear_turn_ui_cards();
                self.report_batches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .begin_turn_batch();
                self.emit_master_busy(true, "总控正在自主衔接下一阶段...");
            } else {
                self.emit_master_busy(true, "总控正在汇总子 Agent 进展...");
            }

            let turn_res = master::run_master_turn(&self, &plan.prompt, &[], true, None).await;
            let was_cancelled = self.master_cancel_requested.swap(false, Ordering::SeqCst);
            let turn_ok = turn_res.is_ok();
            let summary = match turn_res {
                Ok(text) if !text.trim().is_empty() => text,
                _ => batch
                    .iter()
                    .map(|e| {
                        format!(
                            "• [{}] 《{}》({})：{}",
                            e.project_name,
                            e.task_title,
                            e.kind,
                            e.detail.lines().next().unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };

            let (touched_in_turn, turn_cards) = if is_autonomous {
                let touched = self.take_turn_touched_tasks();
                let cards = self.take_turn_ui_cards();
                self.report_batches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .seal_turn_batch();
                self.notify_callback_batches_changed();
                (touched, cards)
            } else {
                (Vec::new(), Vec::new())
            };

            let extracted = crate::directives::extract_master_directives(&summary);
            if self.shutting_down.load(Ordering::SeqCst) {
                continue;
            }

            let mut merged_related_ids = related_ids;
            for tid in &touched_in_turn {
                if !merged_related_ids.iter().any(|x| x == tid) {
                    merged_related_ids.push(tid.clone());
                }
            }
            let ui_cards =
                crate::directives::merge_structured_ui_cards(extracted.ui_cards, turn_cards);

            let msg = MasterMessage {
                id: Uuid::new_v4().to_string(),
                role: "system_event".to_string(),
                content: extracted.clean_text,
                related_task_ids: merged_related_ids,
                attachments: vec![],
                ui_cards,
                next_actions: extracted.next_actions,
                quoted_message_id: None,
                created_at: Utc::now().timestamp_millis(),
            };

            // Preserve distinct multi-hop audit trail when Master actively invoked orchestration
            // tools during an autonomous continuation hop; deduplicate consecutive passive reports.
            if is_autonomous && !touched_in_turn.is_empty() {
                let _ = self.db.append_master_message(&msg);
            } else {
                let _ = self.db.upsert_or_append_system_event(&msg);
            }

            self.emit_master_messages_changed();
            let latest_context_usage = self.emit_master_context_usage();
            self.emit_master_stream(MasterStreamEvent {
                active: false,
                role: "system_event".to_string(),
                text: String::new(),
            });
            self.emit_master_trace(MasterTraceEvent {
                active: false,
                steps: vec![],
            });
            self.emit_master_busy(false, "");
            if is_autonomous {
                self.emit_tasks_changed();
                self.emit_teams_changed();
                self.emit_projects_changed();
            }
            let session_switched = self
                .master_session_switched_in_turn
                .swap(false, Ordering::SeqCst);
            if session_switched {
                master::drop_warm_master(&self).await;
            }
            drop(_guard);

            if turn_ok && !was_cancelled && !session_switched && latest_context_usage.should_auto_compact
            {
                self.maybe_spawn_auto_compact();
            }
        }
    }
}

fn normalize_repo_path_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "/" {
        "/".to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    }
}

fn merge_repos_card(existing: &mut serde_json::Value, incoming: &serde_json::Value) {
    let mut roots: Vec<String> = Vec::new();
    let mut seen_roots: HashSet<String> = HashSet::new();
    for raw_root in [
        existing.get("root").and_then(|v| v.as_str()),
        incoming.get("root").and_then(|v| v.as_str()),
    ].into_iter().flatten() {
        for part in raw_root.split(',') {
            let cleaned = part.trim();
            if !cleaned.is_empty() && seen_roots.insert(cleaned.to_string()) {
                roots.push(cleaned.to_string());
            }
        }
    }

    let mut merged_repos: Vec<serde_json::Value> = Vec::new();
    let mut index_by_path: HashMap<String, usize> = HashMap::new();

    for source_arr in [
        existing.get("repos").and_then(|v| v.as_array()),
        incoming.get("repos").and_then(|v| v.as_array()),
    ]
    .into_iter()
    .flatten()
    {
        for item in source_arr {
            if let Some(path_str) = item.get("path").and_then(|v| v.as_str()) {
                let key = normalize_repo_path_key(path_str);
                if key.is_empty() {
                    continue;
                }
                if let Some(&idx) = index_by_path.get(&key) {
                    merged_repos[idx] = item.clone();
                } else {
                    index_by_path.insert(key, merged_repos.len());
                    merged_repos.push(item.clone());
                }
            } else {
                merged_repos.push(item.clone());
            }
        }
    }

    if let Some(obj) = existing.as_object_mut() {
        if !roots.is_empty() {
            obj.insert("root".to_string(), serde_json::Value::String(roots.join(", ")));
        }
        obj.insert("repos".to_string(), serde_json::Value::Array(merged_repos));
    }
}

pub(crate) fn record_ui_card_into(cards: &mut Vec<serde_json::Value>, card: serde_json::Value) {
    let card_type = match card.get("type").and_then(|v| v.as_str()) {
        Some(t) if !t.trim().is_empty() => t.trim(),
        _ => return,
    };

    let is_singleton = matches!(card_type, "tasks" | "projects" | "settings");
    if is_singleton {
        if let Some(pos) = cards
            .iter()
            .position(|c| c.get("type").and_then(|v| v.as_str()) == Some(card_type))
        {
            cards[pos] = card;
            return;
        }
    } else if card_type == "repos" {
        if let Some(pos) = cards
            .iter()
            .position(|c| c.get("type").and_then(|v| v.as_str()) == Some("repos"))
        {
            merge_repos_card(&mut cards[pos], &card);
            return;
        }
    } else if card_type == "diff" {
        let pid = card.get("projectId").and_then(|v| v.as_str());
        let tid = card.get("taskId").and_then(|v| v.as_str());
        let scope = card.get("scope").and_then(|v| v.as_str());
        let cref = card.get("commitRef").and_then(|v| v.as_str());
        if let Some(pos) = cards.iter().position(|c| {
            c.get("type").and_then(|v| v.as_str()) == Some("diff")
                && c.get("projectId").and_then(|v| v.as_str()) == pid
                && c.get("taskId").and_then(|v| v.as_str()) == tid
                && c.get("scope").and_then(|v| v.as_str()) == scope
                && c.get("commitRef").and_then(|v| v.as_str()) == cref
        }) {
            cards[pos] = card;
            return;
        }
    } else if card_type == "git_log" {
        let pid = card.get("projectId").and_then(|v| v.as_str());
        if let Some(pos) = cards.iter().position(|c| {
            c.get("type").and_then(|v| v.as_str()) == Some("git_log")
                && c.get("projectId").and_then(|v| v.as_str()) == pid
        }) {
            cards[pos] = card;
            return;
        }
    }
    cards.push(card);
}

fn strip_leading_status_tag(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("[/status]")
        .or_else(|| trimmed.strip_prefix("[/STATUS]"))
    {
        return rest.trim();
    }
    if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/status"))
    {
        let rest = &trimmed[7..];
        if rest.is_empty() || rest.chars().next().is_some_and(|c| c.is_whitespace()) {
            return rest.trim();
        }
    }
    trimmed
}

/// Returns `true` when the user sent a pure `/status` invocation with no attachments and no
/// custom follow-up question, eligible for the zero-LLM Rust fast path.
pub(crate) fn is_pure_status_fast_path(
    normalized_skill_id: Option<&str>,
    raw_content: &str,
    has_attachments: bool,
    locale: i18n::Locale,
    projects: &[Project],
) -> bool {
    if has_attachments {
        return false;
    }
    if normalized_skill_id.map(|s| s.eq_ignore_ascii_case("status")) != Some(true) {
        return false;
    }
    let remainder = strip_leading_status_tag(raw_content);
    if remainder.is_empty() {
        return true;
    }

    for loc in [locale, i18n::Locale::ZhCn, i18n::Locale::EnUs] {
        if let Some(default_display) = crate::skills::default_display_text("status", loc, projects)
        {
            let seed = strip_leading_status_tag(&default_display);
            if !seed.is_empty() && remainder == seed {
                return true;
            }
        }
    }
    false
}

/// Builds the localized zero-LLM `/status` response with clean text, structured `ui_cards`,
/// and natural-language `next_actions` (zero UUIDs, zero XML string encoding).
pub(crate) fn build_fast_status_reply(
    locale: i18n::Locale,
    projects: &[Project],
    tasks: &[Task],
    teams: &[Team],
    pending_approvals_count: usize,
) -> crate::directives::ExtractedMasterDirectives {
    let projects_count = projects.len();
    let standalone: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.team_id.is_none() && t.status != "archived")
        .collect();
    let active_teams: Vec<&Team> = teams.iter().filter(|t| t.status != "disbanded").collect();

    let standalone_count = standalone.len();
    let active_teams_count = active_teams.len();

    let running_count = standalone
        .iter()
        .filter(|t| matches!(t.status.as_str(), "running" | "queued"))
        .count();
    let waiting_count = standalone
        .iter()
        .filter(|t| t.status == "waiting_input")
        .count()
        .max(pending_approvals_count);
    let error_tasks: Vec<&Task> = standalone
        .iter()
        .copied()
        .filter(|t| t.status == "error")
        .collect();
    let error_count = error_tasks.len();
    let done_count = standalone.iter().filter(|t| t.status == "done").count();
    let completed_teams_count = active_teams
        .iter()
        .filter(|t| t.status == "completed")
        .count();

    let summary = match locale {
        i18n::Locale::ZhCn => {
            let mut details: Vec<String> = Vec::new();
            if running_count > 0 {
                details.push(format!("运行中 {}", running_count));
            }
            if waiting_count > 0 {
                details.push(format!("待处理/审批 {}", waiting_count));
            }
            if error_count > 0 {
                details.push(format!("报错 {}", error_count));
            }
            if done_count > 0 {
                details.push(format!("已完成 {}", done_count));
            }
            if details.is_empty() {
                format!(
                    "当前已接入 {} 个项目，共 {} 个独立任务、{} 个协作小队，工作台空闲。",
                    projects_count, standalone_count, active_teams_count
                )
            } else {
                format!(
                    "当前已接入 {} 个项目，共 {} 个独立任务、{} 个协作小队（{}）。",
                    projects_count,
                    standalone_count,
                    active_teams_count,
                    details.join("、")
                )
            }
        }
        i18n::Locale::EnUs => {
            let p_word = if projects_count == 1 {
                "project"
            } else {
                "projects"
            };
            let t_word = if standalone_count == 1 {
                "task"
            } else {
                "tasks"
            };
            let team_word = if active_teams_count == 1 {
                "team"
            } else {
                "teams"
            };
            let mut details: Vec<String> = Vec::new();
            if running_count > 0 {
                details.push(format!("{} running", running_count));
            }
            if waiting_count > 0 {
                details.push(format!("{} needing attention", waiting_count));
            }
            if error_count > 0 {
                details.push(format!("{} failed", error_count));
            }
            if done_count > 0 {
                details.push(format!("{} done", done_count));
            }
            if details.is_empty() {
                format!(
                    "Workspace has {} {}, {} standalone {}, and {} active {} — currently idle.",
                    projects_count, p_word, standalone_count, t_word, active_teams_count, team_word
                )
            } else {
                format!(
                    "Workspace has {} {}, {} standalone {}, and {} active {} ({}).",
                    projects_count,
                    p_word,
                    standalone_count,
                    t_word,
                    active_teams_count,
                    team_word,
                    details.join(", ")
                )
            }
        }
    };

    let mut actions: Vec<crate::directives::NextActionChip> = Vec::new();
    match locale {
        i18n::Locale::ZhCn => {
            if done_count > 0 || completed_teams_count > 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "归档并清理工作区".to_string(),
                    prompt: "[/clean] 归档已完成任务，并检查可安全清理的临时工作区与已结束协作小队"
                        .to_string(),
                    send: true,
                });
            }
            if let Some(err_task) = error_tasks.first() {
                actions.push(crate::directives::NextActionChip {
                    label: "排查报错任务".to_string(),
                    prompt: format!(
                        "查看项目 {} 中《{}》的报错详情并给出修复建议",
                        err_task.project_name, err_task.title
                    ),
                    send: true,
                });
            }
            if projects_count == 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "扫描本地仓库".to_string(),
                    prompt: "帮我扫描本地代码仓库目录：~/".to_string(),
                    send: false,
                });
            } else {
                actions.push(crate::directives::NextActionChip {
                    label: "查看已接入项目".to_string(),
                    prompt: "查看所有已接入的项目列表".to_string(),
                    send: true,
                });
            }
            if actions.len() < 3 {
                actions.push(crate::directives::NextActionChip {
                    label: "派发新任务".to_string(),
                    prompt: "帮我在项目中处理一个新任务：".to_string(),
                    send: false,
                });
            }
        }
        i18n::Locale::EnUs => {
            if done_count > 0 || completed_teams_count > 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "Archive & Clean".to_string(),
                    prompt: "[/clean] Archive completed tasks and list cleanable worktrees and finished teams".to_string(),
                    send: true,
                });
            }
            if let Some(err_task) = error_tasks.first() {
                actions.push(crate::directives::NextActionChip {
                    label: "Inspect Failed Task".to_string(),
                    prompt: format!(
                        "Inspect why \"{}\" in {} failed and suggest a fix",
                        err_task.title, err_task.project_name
                    ),
                    send: true,
                });
            }
            if projects_count == 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "Scan Local Repos".to_string(),
                    prompt: "Scan my local code repositories under ~/".to_string(),
                    send: false,
                });
            } else {
                actions.push(crate::directives::NextActionChip {
                    label: "Show Projects".to_string(),
                    prompt: "Show all connected projects".to_string(),
                    send: true,
                });
            }
            if actions.len() < 3 {
                actions.push(crate::directives::NextActionChip {
                    label: "Dispatch New Task".to_string(),
                    prompt: "Start a new task in a project: ".to_string(),
                    send: false,
                });
            }
        }
    }
    actions.truncate(3);

    crate::directives::ExtractedMasterDirectives {
        clean_text: summary,
        ui_cards: vec![serde_json::json!({ "type": "tasks", "filter": "active" })],
        next_actions: actions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_record_ui_card_into_merges_multiple_repos_cards_without_losing_items() {
        let mut cards = Vec::new();
        record_ui_card_into(
            &mut cards,
            json!({
                "type": "repos",
                "root": "~/dir-a",
                "repos": [
                    { "name": "alpha", "path": "/Users/dev/dir-a/alpha", "branch": "main", "already_registered": false },
                    { "name": "shared", "path": "/Users/dev/shared/", "branch": "dev", "already_registered": false }
                ]
            }),
        );
        record_ui_card_into(
            &mut cards,
            json!({
                "type": "repos",
                "root": "~/dir-b",
                "repos": [
                    { "name": "shared", "path": "/Users/dev/shared", "branch": "main", "already_registered": true },
                    { "name": "beta", "path": "/Users/dev/dir-b/beta", "branch": "main", "already_registered": false }
                ]
            }),
        );
        record_ui_card_into(
            &mut cards,
            json!({
                "type": "repos",
                "root": "~/dir-a",
                "repos": [
                    { "name": "gamma", "path": "/Users/dev/dir-a/gamma", "branch": "feat", "already_registered": false }
                ]
            }),
        );

        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["type"], "repos");
        assert_eq!(cards[0]["root"], "~/dir-a, ~/dir-b");

        let repos = cards[0]["repos"].as_array().unwrap();
        assert_eq!(repos.len(), 4);
        assert_eq!(repos[0]["path"], "/Users/dev/dir-a/alpha");
        assert_eq!(repos[1]["path"], "/Users/dev/shared");
        assert_eq!(repos[1]["branch"], "main");
        assert_eq!(repos[1]["already_registered"], true);
        assert_eq!(repos[2]["path"], "/Users/dev/dir-b/beta");
        assert_eq!(repos[3]["path"], "/Users/dev/dir-a/gamma");
    }

    #[test]
    fn test_is_pure_status_fast_path_detection() {
        // Pure empty content with skill_id = "status"
        assert!(is_pure_status_fast_path(
            Some("status"),
            "",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "   ",
            false,
            i18n::Locale::EnUs,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "/status",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "[/status]",
            false,
            i18n::Locale::EnUs,
            &[]
        ));
        // Matches default zh-CN / en-US prompt seeds
        assert!(is_pure_status_fast_path(
            Some("status"),
            "巡检当前全局进度：汇总活跃任务、协作小队与待决策/审批事项",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "[/status] Summarize active tasks, teams, and anything waiting for my approval or review",
            false,
            i18n::Locale::EnUs,
            &[]
        ));

        // Rejected: attachments present, wrong skill_id, or extra custom question
        assert!(!is_pure_status_fast_path(
            Some("status"),
            "",
            true,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(!is_pure_status_fast_path(
            None,
            "/status",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(!is_pure_status_fast_path(
            Some("clean"),
            "",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(!is_pure_status_fast_path(
            Some("status"),
            "只看 demo 项目的报错任务",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
    }

    #[test]
    fn test_build_fast_status_reply_counts_separately_and_has_no_uuids() {
        let proj_uuid = "11111111-2222-3333-4444-555555555555";
        let task_uuid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let team_uuid = "99999999-8888-7777-6666-555555555555";
        let projects = vec![Project {
            id: proj_uuid.to_string(),
            name: "alpha".to_string(),
            path: "/tmp/alpha".to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        }];
        let make_t = |id: &str, status: &str, team_id: Option<&str>| Task {
            id: id.to_string(),
            project_id: proj_uuid.to_string(),
            project_name: "alpha".to_string(),
            title: format!("任务{}", id),
            prompt: String::new(),
            status: status.to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "worktree".to_string(),
            workdir: "/tmp/alpha".to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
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
            team_id: team_id.map(|s| s.to_string()),
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };
        let tasks = vec![
            make_t(task_uuid, "running", None),
            make_t("t-err", "error", None),
            make_t("t-done", "done", None),
            make_t("t-team-member", "running", Some(team_uuid)),
        ];
        let teams = vec![
            Team {
                id: team_uuid.to_string(),
                title: "写审小队".to_string(),
                goal: String::new(),
                status: "active".to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 1,
                created_at: 1,
                updated_at: 1,
            },
            Team {
                id: "t-disbanded".to_string(),
                title: "旧小队".to_string(),
                goal: String::new(),
                status: "disbanded".to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 0,
                created_at: 1,
                updated_at: 1,
            },
        ];

        let zh = build_fast_status_reply(i18n::Locale::ZhCn, &projects, &tasks, &teams, 1);
        assert!(zh.clean_text.contains("1 个项目"));
        assert!(zh.clean_text.contains("3 个独立任务"));
        assert!(zh.clean_text.contains("1 个协作小队"));
        assert!(!zh.clean_text.contains("<ui_cards>"));
        assert!(!zh.clean_text.contains("<next_actions>"));
        assert_eq!(zh.ui_cards, vec![json!({"type": "tasks", "filter": "active"})]);
        assert!(!zh.next_actions.is_empty());
        assert!(!zh.clean_text.contains(proj_uuid));
        assert!(!zh.clean_text.contains(task_uuid));
        assert!(!zh.clean_text.contains(team_uuid));
        for act in &zh.next_actions {
            assert!(!act.prompt.contains(proj_uuid));
            assert!(!act.prompt.contains(task_uuid));
            assert!(!act.prompt.contains(team_uuid));
        }

        let en = build_fast_status_reply(i18n::Locale::EnUs, &projects, &tasks, &teams, 0);
        assert!(en.clean_text.contains("1 project"));
        assert!(en.clean_text.contains("3 standalone tasks"));
        assert!(en.clean_text.contains("1 active team"));
        assert_eq!(en.ui_cards, vec![json!({"type": "tasks", "filter": "active"})]);
        assert!(!en.next_actions.is_empty());
        assert!(!en.clean_text.contains(proj_uuid));
        assert!(!en.clean_text.contains(task_uuid));
        assert!(!en.clean_text.contains(team_uuid));
    }

    #[tokio::test]
    async fn test_send_master_user_message_pure_status_fast_path_zero_llm() {
        struct RecordingHost(Mutex<Vec<String>>);
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, _payload: serde_json::Value) {
                self.0.lock().unwrap().push(event.to_string());
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-status-fast-path-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let host = Arc::new(RecordingHost(Mutex::new(Vec::new())));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );
        // Deliberately leave mcp_url empty: any LLM call would fail immediately!
        let reply = orch
            .send_master_user_message(String::new(), vec![], Some("status".to_string()), None, None, vec![])
            .await
            .expect("pure /status should succeed without LLM");

        assert_eq!(reply.role, "assistant");
        assert!(!reply.content.contains("<ui_cards>"));
        assert!(!reply.content.contains("<next_actions>"));
        assert_eq!(
            reply.ui_cards,
            vec![json!({"type": "tasks", "filter": "active"})]
        );
        assert!(!reply.next_actions.is_empty());

        let persisted = db.list_master_messages(10).unwrap();
        assert_eq!(persisted.len(), 2);
        assert_eq!(persisted[0].role, "user");
        assert_eq!(persisted[1].id, reply.id);
        assert_eq!(persisted[1].ui_cards, reply.ui_cards);
        assert_eq!(persisted[1].next_actions, reply.next_actions);

        let emitted = host.0.lock().unwrap().clone();
        assert!(emitted.iter().any(|e| e == "master-messages-updated"));
        assert!(emitted.iter().any(|e| e == "tasks-updated"));

        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_compact_and_reset_master_context_lifecycle() {
        struct RecordingHost(Mutex<Vec<(String, serde_json::Value)>>);
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, payload: serde_json::Value) {
                self.0.lock().unwrap().push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-compact-lifecycle-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let host = Arc::new(RecordingHost(Mutex::new(Vec::new())));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );

        // Seed existing session id + conversation turns (leave mcp_url empty -> deterministic fallback)
        db.set_setting("master_conversation_id", "old-cli-session-123")
            .unwrap();
        db.append_master_message(&MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "user".to_string(),
            content: "帮我优化 Master 调度延迟".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 1000,
        })
        .unwrap();
        db.append_master_message(&MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "assistant".to_string(),
            content: "已切换默认快模型并精简规则文件。".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 2000,
        })
        .unwrap();

        let divider = orch
            .compact_master_context()
            .await
            .expect("compaction should succeed with deterministic fallback");
        assert_eq!(divider.role, "system_event");
        assert!(divider.content.starts_with("📦 已压缩会话上下文"));
        assert!(divider.content.contains("优化 Master 调度延迟"));

        // Visible chat history stays intact (2 original + 1 divider = 3)
        let persisted = db.list_master_messages(20).unwrap();
        assert_eq!(persisted.len(), 3);
        assert_eq!(persisted[2].id, divider.id);

        // Underlying CLI conversation id cleared & summary persisted
        let settings = db.load_settings().unwrap();
        assert!(settings.master_conversation_id.is_none());
        let saved_summary = db
            .get_setting(master::MASTER_COMPACTED_SUMMARY_KEY)
            .unwrap()
            .unwrap_or_default();
        assert!(!saved_summary.is_empty());
        assert!(!saved_summary.contains("<COMPACTED_SESSION_SUMMARY>"));

        // Emitted busy(true), settings-updated, master-messages-updated, and busy(false)
        let events = host.0.lock().unwrap().clone();
        assert!(events
            .iter()
            .any(|(e, p)| e == "master-busy" && p["busy"] == true));
        assert!(events
            .iter()
            .any(|(e, p)| e == "master-busy" && p["busy"] == false));
        assert!(events.iter().any(|(e, _)| e == "settings-updated"));
        assert!(events.iter().any(|(e, _)| e == "master-messages-updated"));

        // Second immediate compaction with no new messages returns error cleanly
        let err = orch.compact_master_context().await.unwrap_err();
        assert!(err.to_string().contains("没有需要压缩"));

        // reset_master_context clears master_compacted_summary and visible messages
        orch.reset_master_context().await.unwrap();
        assert_eq!(
            db.get_setting(master::MASTER_COMPACTED_SUMMARY_KEY)
                .unwrap()
                .as_deref(),
            Some("")
        );
        assert!(db.list_master_messages(20).unwrap().is_empty());

        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_send_master_user_message_idempotent_dedup_and_runtime_backfill() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-idempotent-master-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        // 1. Runtime state snapshot tracks busy/stream/trace accurately for frontend reload backfill
        assert!(!orch.get_master_runtime_state().busy);
        orch.emit_master_busy(true, "正在思考...");
        orch.emit_master_stream(MasterStreamEvent {
            active: true,
            role: "assistant".to_string(),
            text: "半截流式输出".to_string(),
        });
        orch.emit_master_trace(MasterTraceEvent {
            active: true,
            steps: vec![master::MasterTraceStep {
                id: "s1".to_string(),
                title: "检查状态".to_string(),
                status: "running".to_string(),
            }],
        });
        let snap = orch.get_master_runtime_state();
        assert!(snap.busy);
        assert_eq!(snap.status_text, "正在思考...");
        assert!(snap.stream.active);
        assert_eq!(snap.stream.text, "半截流式输出");
        assert!(snap.trace.active);
        assert_eq!(snap.trace.steps.len(), 1);

        // Reset back to idle
        orch.emit_master_stream(MasterStreamEvent {
            active: false,
            role: "assistant".to_string(),
            text: String::new(),
        });
        orch.emit_master_trace(MasterTraceEvent {
            active: false,
            steps: vec![],
        });
        orch.emit_master_busy(false, "");
        assert!(!orch.get_master_runtime_state().busy);

        // 2. First pure /status send with client_message_id succeeds (2 messages: user + assistant)
        let first = orch
            .send_master_user_message(
                String::new(),
                vec![],
                Some("status".to_string()),
                Some("req-status-1".to_string()),
                None,
                vec![],
            )
            .await
            .expect("first /status should succeed");
        assert_eq!(first.role, "assistant");
        assert_eq!(db.list_master_messages(20).unwrap().len(), 2);

        // 3. Replaying with same client_message_id returns the exact same assistant message
        let replay_same_cid = orch
            .send_master_user_message(
                String::new(),
                vec![],
                Some("status".to_string()),
                Some("req-status-1".to_string()),
                None,
                vec![],
            )
            .await
            .expect("idempotent replay should succeed");
        assert_eq!(replay_same_cid.id, first.id);
        assert_eq!(db.list_master_messages(20).unwrap().len(), 2);

        // 4. Rapid duplicate with DIFFERENT client_message_id within dedup window is also deduped
        let replay_fast_dup = orch
            .send_master_user_message(
                String::new(),
                vec![],
                Some("status".to_string()),
                Some("req-status-2".to_string()),
                None,
                vec![],
            )
            .await
            .expect("short-window dup should be deduplicated");
        assert_eq!(replay_fast_dup.id, first.id);
        assert_eq!(db.list_master_messages(20).unwrap().len(), 2);

        // 5. Simulate dev-mode crash leaving a trailing unanswered user message for /status:
        //    re-sending while idle reuses that user row instead of inserting two identical user bubbles.
        db.clear_master_messages().unwrap();
        let default_status_display =
            crate::skills::format_user_display_text(Some("status"), "", i18n::Locale::ZhCn, &[])
                .unwrap();
        db.append_master_message(&MasterMessage {
            id: "interrupted-user-1".to_string(),
            role: "user".to_string(),
            content: default_status_display,
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: Utc::now().timestamp_millis() - 30_000,
        })
        .unwrap();

        let recovered_reply = orch
            .send_master_user_message(
                String::new(),
                vec![],
                Some("status".to_string()),
                Some("req-after-restart".to_string()),
                None,
                vec![],
            )
            .await
            .expect("should reuse unanswered user message and produce reply");
        assert_eq!(recovered_reply.role, "assistant");
        let after_recovery = db.list_master_messages(20).unwrap();
        assert_eq!(after_recovery.len(), 2);
        assert_eq!(after_recovery[0].id, "interrupted-user-1");
        assert_eq!(after_recovery[1].id, recovered_reply.id);

        let _ = std::fs::remove_file(&db_path);
    }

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
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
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
            status: "running".to_string(),
            mode: "plan".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: project.path.clone(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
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
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };

        db.insert_task(&make_running_task("task-full-done")).unwrap();
        db.insert_task(&make_running_task("task-stopped")).unwrap();

        let (tx1, _rx1) = tokio::sync::oneshot::channel();
        let run1 = orch.workers.start_new_run("task-full-done".to_string(), tx1);
        let (tx2, _rx2) = tokio::sync::oneshot::channel();
        let run2 = orch.workers.start_new_run("task-stopped".to_string(), tx2);

        let long_body = "结论段落".repeat(650); // 2600 chars (> 1800)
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
        assert_eq!(done_task.status, "done");
        assert_eq!(done_task.final_summary.as_deref(), Some(long_body.as_str()));

        let stopped_task = db.get_task("task-stopped").unwrap().unwrap();
        assert_eq!(stopped_task.status, "stopped");

        let emitted = host.0.lock().unwrap().clone();
        assert!(
            emitted.iter().any(|(e, p)| {
                e == "task-event"
                    && p["taskId"] == "task-full-done"
                    && p["eventType"] == "init"
            }),
            "WorkerEvent::Init must broadcast task-event"
        );
        assert!(
            emitted.iter().any(|(e, p)| {
                e == "task-event"
                    && p["taskId"] == "task-full-done"
                    && p["eventType"] == "done"
            }),
            "WorkerEvent::Done must broadcast task-event"
        );
        assert!(
            emitted.iter().any(|(e, p)| {
                e == "task-event"
                    && p["taskId"] == "task-stopped"
                    && p["eventType"] == "stopped"
            }),
            "WorkerEvent::Stopped must broadcast task-event"
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_auto_compaction_triggers_from_real_context_usage_and_resets_telemetry() {
        #[derive(Default)]
        struct CaptureHost(Mutex<Vec<(String, serde_json::Value)>>);
        impl HostBridge for CaptureHost {
            fn emit_event(&self, event: &str, payload: serde_json::Value) {
                self.0
                    .lock()
                    .unwrap()
                    .push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "baton-auto-compact-test-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let host = Arc::new(CaptureHost::default());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );

        for i in 0..6 {
            db.append_master_message(&MasterMessage {
                id: Uuid::new_v4().to_string(),
                role: if i % 2 == 0 { "user" } else { "assistant" }.to_string(),
                content: format!("上下文对话内容 #{}", i),
                related_task_ids: vec![],
                attachments: vec![],
                ui_cards: vec![],
                next_actions: vec![],
                quoted_message_id: None,
                created_at: 1000 + i,
            })
            .unwrap();
        }
        db.set_setting("master_conversation_id", "conv-heavy-1").unwrap();

        // Record real CLI telemetry crossing the 65% ratio threshold (140K / 200K = 70%)
        orch.record_master_turn_usage(Some(140_000), Some(200_000));
        let rt_before = orch.get_master_runtime_state();
        assert!(rt_before.context_usage.is_exact);
        assert_eq!(rt_before.context_usage.used_tokens, Some(140_000));
        assert_eq!(rt_before.context_usage.context_window, Some(200_000));
        assert!(rt_before.context_usage.should_auto_compact);

        // Trigger idle-gap background auto-compaction
        orch.maybe_spawn_auto_compact();
        for _ in 0..80 {
            let msgs = db.list_master_messages(20).unwrap();
            if msgs
                .last()
                .map(|m| m.content.starts_with("📦 已自动压缩会话上下文"))
                .unwrap_or(false)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let msgs_after = db.list_master_messages(20).unwrap();
        assert_eq!(msgs_after.len(), 7);
        let divider = msgs_after.last().unwrap();
        assert!(divider.content.contains("140K / 200K"));
        assert!(divider.content.contains("上下文对话内容 #5"));

        // Telemetry and underlying conversation ID are cleanly reset post-compaction
        let rt_after = orch.get_master_runtime_state();
        assert_eq!(rt_after.context_usage.used_tokens, None);
        assert_eq!(rt_after.context_usage.active_message_count, 0);
        assert!(!rt_after.context_usage.should_auto_compact);
        assert!(db.load_settings().unwrap().master_conversation_id.is_none());

        let emitted = host.0.lock().unwrap().clone();
        assert!(emitted.iter().any(|(e, _)| e == "master-context-usage"));

        let _ = std::fs::remove_file(&db_path);
    }
}
