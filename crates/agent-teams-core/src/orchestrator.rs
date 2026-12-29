//! Thin orchestration facade & service composition root (`Orchestrator`).
//!
//! Wires together independent domain services (`StartupRecoveryService`, `ApprovalService`,
//! `DeliveryService`, `MasterSessionService`, `CallbackDispatchService`, `WorkerEventService`,
//! `MasterContinuationEngine`, `TaskScheduler`, `WorkerPool`), runs production startup crash
//! recovery before exposing the orchestrator to UI/MCP/background loops, and exposes a stable
//! facade for GUI shells (`src-tauri`) and MCP handlers.

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::master::{
    MasterContextUsage, MasterRuntimeState, MasterStreamEvent, MasterTraceEvent,
    PersistentMasterAcp, TaskStreamEvent,
};
use crate::models::{
    CreatePrResult, DeliveryAction, DeliveryOutcome, MasterMessage, MergeResult, ModelInfo,
    Project, QueuedTaskFollowup, UiActionEvent, VerificationReceipt,
};
use crate::scheduler::{SchedulerConfig, TaskScheduler};
use crate::services::approval_service::ApprovalService;
use crate::services::backlog_service::{
    BacklogCreateSource, BacklogService, CreateBacklogRequest, UpdateBacklogRequest,
};
use crate::services::callback_service::CallbackDispatchService;
use crate::services::continuation_service::MasterContinuationEngine;
use crate::services::delivery_service::{DeliveryRuntime, DeliveryService};
use crate::services::master_session_service::MasterSessionService;
use crate::services::worker_event_service::WorkerEventService;
use crate::worker::approval::{ApprovalBroker, PendingApproval};
use crate::worker::registry::ProviderRegistry;
use crate::worker::{kill_process_group, WorkerEvent, WorkerPool};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, Mutex as AsyncMutex};

pub use crate::services::project_service::{build_terminal_open_command, parse_ide_command};
pub use crate::services::recovery_service::{
    ResumeInterruptedResult, StartupRecoveryReport, StartupRecoveryService, StartupRecoveryState,
    WorktreeConsistencyOutcome,
};
pub use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};

#[derive(Debug, Clone)]
pub(crate) struct QueuedLaunchSpec {
    pub prompt: String,
    pub force_skip_permissions: bool,
    pub attachment_paths: Vec<String>,
    pub native_team: bool,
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

    // Independent domain services composed via explicit dependency injection
    pub recovery: StartupRecoveryService,
    pub approval_service: Arc<ApprovalService>,
    pub backlog_service: Arc<BacklogService>,
    pub delivery_service: Arc<DeliveryService>,
    pub master_session_service: Arc<MasterSessionService>,
    pub callback_service: Arc<CallbackDispatchService>,
    pub worker_event_service: Arc<WorkerEventService>,

    // Shared runtime channels & coordination primitives
    pub worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub master_lock: Arc<AsyncMutex<()>>,
    pub master_acp: Arc<AsyncMutex<Option<PersistentMasterAcp>>>,
    pub master_acp_pid: Arc<AtomicU32>,
    pub master_cancel_requested: Arc<AtomicBool>,
    pub shutting_down: Arc<AtomicBool>,
    pub mcp_url: Mutex<String>,
    team_mcp_secret: Mutex<String>,
    pub stalled_notified: Arc<Mutex<HashSet<String>>>,
    pub cached_models: Mutex<HashMap<String, Vec<ModelInfo>>>,
    pub cached_providers: Mutex<Option<Vec<crate::worker::provider::ProviderBinaryStatus>>>,
    project_git_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    team_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub(crate) task_started_at: Mutex<HashMap<String, i64>>,
    pub(crate) queued_launches: Mutex<HashMap<String, QueuedLaunchSpec>>,
    pub(crate) queued_followups: Mutex<HashMap<String, Vec<QueuedTaskFollowup>>>,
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

        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let stalled_notified = Arc::new(Mutex::new(HashSet::new()));

        let recovery = StartupRecoveryService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
            worktrees_root.clone(),
        );
        let approval_service = Arc::new(ApprovalService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
            Arc::clone(&stalled_notified),
        ));
        let backlog_service = Arc::new(BacklogService::new(Arc::clone(&db), Arc::clone(&host)));
        let delivery_service = Arc::new(DeliveryService::new(Arc::clone(&db), Arc::clone(&host)));
        let continuation = MasterContinuationEngine::with_db(Arc::clone(&db));
        let master_session_service =
            Arc::new(MasterSessionService::new(Arc::clone(&db), Arc::clone(&host)));
        let callback_service = Arc::new(CallbackDispatchService::new(
            Arc::clone(&db),
            system_callback_tx.clone(),
        ));
        let worker_event_service = Arc::new(WorkerEventService::new(
            Arc::clone(&db),
            Arc::clone(&workers),
            Arc::clone(&host),
            Arc::clone(&stalled_notified),
            Arc::clone(&approval_service),
            Arc::clone(&callback_service),
            worker_event_tx.clone(),
        ));

        let orch = Arc::new(Self {
            db,
            workers,
            approvals,
            scheduler,
            continuation,
            provider_registry: Arc::new(ProviderRegistry::with_builtin_providers()),
            host,
            runtime: runtime.clone(),
            recovery,
            approval_service,
            backlog_service,
            delivery_service,
            master_session_service,
            callback_service,
            worker_event_service,
            worker_event_tx,
            system_callback_tx,
            master_lock: Arc::new(AsyncMutex::new(())),
            master_acp: Arc::new(AsyncMutex::new(None)),
            master_acp_pid: Arc::new(AtomicU32::new(0)),
            master_cancel_requested: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            mcp_url: Mutex::new(String::new()),
            team_mcp_secret: Mutex::new(String::new()),
            stalled_notified,
            cached_models: Mutex::new(HashMap::new()),
            cached_providers: Mutex::new(None),
            project_git_locks: Mutex::new(HashMap::new()),
            team_locks: Mutex::new(HashMap::new()),
            task_started_at: Mutex::new(HashMap::new()),
            queued_launches: Mutex::new(HashMap::new()),
            queued_followups: Mutex::new(HashMap::new()),
            worktrees_root,
        });

        // 2. Production startup crash recovery: reconcile interrupted tasks/teams, validate &
        // repair interrupted worktrees, recover interrupted workflows & re-hydrate AwaitingGate
        // approval cards BEFORE exposing the orchestrator to UI/MCP/background loops.
        if let Err(e) = orch.run_startup_recovery() {
            logging::warn("recovery", &format!("启动断点恢复巡检失败: {}", e));
        }

        // 3. Spawn background coordination loops
        {
            let worker_svc = Arc::clone(&orch.worker_event_service);
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                worker_svc.run_loop(orch_clone, worker_event_rx).await;
            });
        }
        {
            let cb_svc = Arc::clone(&orch.callback_service);
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                cb_svc.run_loop(orch_clone, system_callback_rx).await;
            });
        }
        {
            let orch_clone = Arc::clone(&orch);
            runtime.spawn(async move {
                orch_clone.run_stall_watchdog().await;
            });
        }

        // 4. Background safe orphan worktree GC scan (primary data dir only)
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

        orch
    }

    pub fn worktrees_root(&self) -> &Path {
        &self.worktrees_root
    }

    // ---------- Approval Service Facade ----------

    pub fn list_pending_approvals(&self) -> Vec<PendingApproval> {
        self.approval_service.list_pending()
    }

    pub fn resolve_approval(
        &self,
        approval_id: &str,
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
    ) -> Result<PendingApproval> {
        self.approval_service
            .resolve(approval_id, action, reason, answers)
    }

    pub fn resolve_approval_with_overrides(
        self: &Arc<Self>,
        approval_id: &str,
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
        overrides: Option<serde_json::Value>,
    ) -> Result<PendingApproval> {
        self.approval_service.resolve_with_overrides(
            approval_id,
            action,
            reason,
            answers,
            overrides,
            |run_id, step_id, decision| {
                self.apply_workflow_gate_decision(run_id, step_id, decision)
            },
            |run_id| {
                let orch = Arc::clone(self);
                self.runtime.spawn(async move {
                    if let Err(err) = orch.execute_runbook_commit_step(&run_id, None).await {
                        logging::warn(
                            "workflow-runbook",
                            &format!("执行 Runbook 提交步骤失败 (run_id={}): {}", run_id, err),
                        );
                    }
                });
            },
        )
    }

    pub fn apply_approval_requested(&self, approval: &PendingApproval) {
        self.approval_service.apply_approval_requested(approval);
    }

    pub(crate) fn cancel_task_approvals(&self, task_id: &str) {
        self.approval_service.cancel_for_task(task_id);
    }

    // ---------- Backlog Service Facade ----------

    pub fn list_backlog_items(
        &self,
        project_filter: Option<&str>,
        status: Option<crate::models::BacklogStatus>,
        include_closed: bool,
    ) -> Result<Vec<crate::models::BacklogItem>> {
        self.backlog_service
            .list_items(project_filter, status, include_closed)
    }

    pub fn create_backlog_item(
        &self,
        req: CreateBacklogRequest,
        source: BacklogCreateSource,
    ) -> Result<crate::models::BacklogItem> {
        self.backlog_service.create_item(req, source)
    }

    pub fn update_backlog_item(
        &self,
        item_id: &str,
        req: UpdateBacklogRequest,
    ) -> Result<crate::models::BacklogItem> {
        self.backlog_service.update_item(item_id, req)
    }

    pub fn delete_backlog_item(&self, item_id: &str) -> Result<bool> {
        self.backlog_service.delete_item(item_id)
    }

    // ---------- Delivery Service Facade ----------

    pub async fn deliver_task(
        &self,
        task_id: &str,
        action: DeliveryAction,
        require_verification: bool,
    ) -> std::result::Result<DeliveryOutcome, String> {
        let team_id = self
            .db
            .get_task(task_id)
            .ok()
            .flatten()
            .and_then(|t| t.team_id);
        let res = self
            .delivery_service
            .deliver_task(self, task_id, action, require_verification)
            .await;
        if let Ok(ref outcome) = res {
            if outcome.merged || outcome.pr_url.is_some() {
                self.backlog_service
                    .complete_items_for_delivered_entity(Some(task_id), team_id.as_deref());
            }
        }
        res
    }

    pub async fn auto_deliver_task_by_policy(
        &self,
        task_id: &str,
    ) -> std::result::Result<DeliveryOutcome, String> {
        let team_id = self
            .db
            .get_task(task_id)
            .ok()
            .flatten()
            .and_then(|t| t.team_id);
        let res = self
            .delivery_service
            .auto_deliver_task_by_policy(self, task_id)
            .await;
        if let Ok(ref outcome) = res {
            if outcome.merged || outcome.pr_url.is_some() {
                self.backlog_service
                    .complete_items_for_delivered_entity(Some(task_id), team_id.as_deref());
            }
        }
        res
    }

    // ---------- Startup Recovery Service Facade ----------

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

    pub fn resume_interrupted_work(&self) -> Result<ResumeInterruptedResult> {
        let res = self.recovery.resume_interrupted_work(
            |task_id, prompt| {
                self.send_to_task(task_id, prompt.to_string(), None, None, None, false, vec![])
                    .map(|_| ())
            },
            |team_id| self.resume_team(team_id),
            |wf_id| self.resume_workflow_run(wf_id),
        )?;
        self.emit_tasks_changed();
        self.emit_teams_changed();
        Ok(res)
    }

    pub fn maybe_auto_resume_interrupted(&self) {
        let resumed = self.recovery.maybe_auto_resume_interrupted(
            |task_id, prompt| {
                self.send_to_task(task_id, prompt.to_string(), None, None, None, false, vec![])
                    .map(|_| ())
            },
            |team_id| self.resume_team(team_id),
            |wf_id| self.resume_workflow_run(wf_id),
        );
        if resumed.is_some() {
            self.emit_tasks_changed();
            self.emit_teams_changed();
        }
    }

    // ---------- Master Session & Console Facade ----------

    pub fn get_master_runtime_state(&self) -> MasterRuntimeState {
        self.master_session_service.get_runtime_state()
    }

    pub fn compute_master_context_usage(&self) -> MasterContextUsage {
        self.master_session_service.compute_context_usage()
    }

    pub fn emit_master_context_usage(&self) -> MasterContextUsage {
        self.master_session_service.emit_context_usage()
    }

    pub fn record_master_turn_usage(
        &self,
        used_tokens: Option<i64>,
        context_window: Option<i64>,
    ) {
        self.master_session_service
            .record_turn_usage(used_tokens, context_window);
    }

    pub fn clear_master_context_usage(&self) {
        self.master_session_service.clear_context_usage();
    }

    pub fn is_master_busy(&self) -> bool {
        self.master_session_service.is_busy()
    }

    pub fn emit_master_busy(&self, busy: bool, status_text: &str) {
        self.master_session_service.emit_busy(busy, status_text);
    }

    pub fn emit_master_stream(&self, stream: MasterStreamEvent) {
        self.master_session_service.emit_stream(stream);
    }

    pub fn emit_master_trace(&self, trace: MasterTraceEvent) {
        self.master_session_service.emit_trace(trace);
    }

    pub fn clear_turn_touched_tasks(&self) {
        self.master_session_service.clear_turn_touched_tasks();
    }

    pub fn record_turn_touched_task(&self, task_id: &str) {
        self.master_session_service
            .record_turn_touched_task(task_id);
    }

    pub fn record_turn_dispatched_task(&self, task_id: &str) {
        self.record_turn_touched_task(task_id);
        let session_key = self.active_master_session_key();
        self.continuation
            .record_session_dispatch(&session_key, task_id);
        self.callback_service.record_dispatched_task(task_id);
    }

    pub fn notify_callback_batches_changed(&self) {
        self.callback_service.notify_batches_changed();
    }

    pub fn take_turn_touched_tasks(&self) -> Vec<String> {
        self.master_session_service.take_turn_touched_tasks()
    }

    pub fn clear_turn_ui_cards(&self) {
        self.master_session_service.clear_turn_ui_cards();
    }

    pub fn record_turn_ui_card(&self, card: serde_json::Value) {
        self.master_session_service.record_turn_ui_card(card);
    }

    pub fn take_turn_ui_cards(&self) -> Vec<serde_json::Value> {
        self.master_session_service.take_turn_ui_cards()
    }

    pub fn cancel_master_turn(&self) -> bool {
        self.master_session_service.cancel_master_turn(self)
    }

    pub async fn send_master_user_message(
        self: &Arc<Self>,
        content: String,
        attachment_ids: Vec<String>,
        skill_id: Option<String>,
        client_message_id: Option<String>,
        quoted_message_id: Option<String>,
        related_task_ids: Vec<String>,
    ) -> Result<MasterMessage> {
        self.master_session_service
            .send_user_message(
                self,
                content,
                attachment_ids,
                skill_id,
                client_message_id,
                quoted_message_id,
                related_task_ids,
            )
            .await
    }

    pub fn maybe_spawn_auto_compact(self: &Arc<Self>) {
        self.master_session_service.maybe_spawn_auto_compact(self);
    }

    pub async fn reset_master_context(self: &Arc<Self>) -> Result<()> {
        self.master_session_service.reset_context(self).await
    }

    pub fn restore_past_session_from_mcp(
        &self,
        session_id: &str,
    ) -> Result<(crate::migrations::MasterSession, i64)> {
        self.master_session_service
            .restore_past_session_from_mcp(self, session_id)
    }

    pub async fn restore_past_session(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<(crate::migrations::MasterSession, i64)> {
        self.master_session_service
            .restore_past_session(self, session_id)
            .await
    }

    pub async fn compact_master_context(self: &Arc<Self>) -> Result<MasterMessage> {
        self.master_session_service.compact_context(self).await
    }

    // ---------- Locks, MCP Config, Skills & Host Event Helpers ----------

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

    pub fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            self.emit_event("task-updated", task);
        }
    }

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
}

impl DeliveryRuntime for Orchestrator {
    fn enforce_verification_gate(
        &self,
        task_id: &str,
        project: &Project,
    ) -> std::result::Result<VerificationReceipt, String> {
        Orchestrator::enforce_verification_gate(self, task_id, project)
    }

    fn check_verification_freshness(
        &self,
        task_id: &str,
    ) -> std::result::Result<(bool, Option<VerificationReceipt>, Option<String>), String> {
        Orchestrator::check_verification_freshness(self, task_id)
    }

    fn merge_task_worktree(&self, task_id: &str) -> Result<MergeResult> {
        Orchestrator::merge_task_worktree(self, task_id)
    }

    fn cleanup_task_worktree(&self, task_id: &str, delete_branch: bool) -> Result<String> {
        Orchestrator::cleanup_task_worktree(self, task_id, delete_branch)
    }

    fn archive_task(&self, task_id: &str) -> Result<()> {
        Orchestrator::archive_task(self, task_id).map(|_| ())
    }

    fn disband_team(&self, team_id: &str) -> Result<()> {
        Orchestrator::disband_team(self, team_id).map(|_| ())
    }

    fn create_task_pr(&self, task_id: &str, draft: bool) -> Result<CreatePrResult> {
        Orchestrator::create_task_pr(self, task_id, None, None, draft, None)
    }
}
