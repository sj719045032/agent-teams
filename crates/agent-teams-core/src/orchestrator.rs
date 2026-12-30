//! Thin orchestration facade & service composition root (`Orchestrator`).
//!
//! Wires together all independent domain services via explicit dependency injection:
//! - Leaf/mid services: `StartupRecoveryService`, `ApprovalService`, `BacklogService`,
//!   `DeliveryService`, `MasterSessionService`, `CallbackDispatchService`, `NativeSwarmService`,
//!   `VerificationService`, `SettingsService`, `DiagnosticsService`, `WorkflowService`, `GitService`
//! - Coordination services: `TaskService`, `ProjectService`, `ContinuationService`, `TeamService`,
//!   `WatchdogService`, `WorkerEventService`
//!
//! Runs production startup crash recovery before exposing the orchestrator to UI/MCP/background
//! loops, and exposes a stable, thin facade for GUI shells (`src-tauri`) and MCP handlers.

use crate::db::Database;
use crate::diagnostics::DiagnosticExportResult;
use crate::guardrails::GuardrailDecision;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::master::{
    MasterContextUsage, MasterRuntimeState, MasterStreamEvent, MasterTraceEvent,
    PersistentMasterAcp,
};
use crate::migrations::{MasterSession, TelemetrySummary};
use crate::models::{
    AppSettings, ArchiveTaskOutcome, AttachContinuationResult, Attachment, AttentionInboxSnapshot,
    AutonomyLevel, BacklogItem, BacklogStatus, BatchArchiveReport, BatchDisbandTeamsReport,
    CleanupMergedWorktreesReport, ContinuationUpdateMode, CreatePrResult, CreateTeamInput,
    DeliveryAction, DeliveryOutcome, DeliveryPolicy, DiffResult, DisbandTeamOutcome,
    DispatchTaskInput, HealthStatus, MasterMessage, MergeResult, ModelInfo, PendingContinuation,
    Project, ProjectRunbook, PushBranchResult, QueuedTaskFollowup, Task, TaskArchivePreflight,
    TaskCiState, TaskEvent, TaskGitContext, Team, TeamDetail, TeamDisbandPreflight, TeamMessage,
    UiActionEvent, VerificationReceipt, WorkflowGateDecision, WorkflowRun, WorkspaceDeliverable,
};
use crate::recovery::WorktreeGcReport;
use crate::scheduler::{SchedulerConfig, SchedulerSnapshot, TaskScheduler};
use crate::services::approval_service::ApprovalService;
use crate::services::attention_service::AttentionService;
use crate::services::backlog_service::{
    BacklogCreateSource, BacklogService, CreateBacklogRequest, UpdateBacklogRequest,
};
use crate::services::callback_service::CallbackDispatchService;
use crate::services::continuation_service::{
    CallbackBatchPlan, ContinuationService, ContinuationServiceDeps, MasterContinuationEngine,
};
use crate::services::delivery_service::{DeliveryRuntime, DeliveryService};
use crate::services::diagnostics_service::DiagnosticsService;
use crate::services::file_preview::LocalFilePreview;
use crate::services::git_service::GitService;
use crate::services::local_merge_sync_service::{
    LocalMergeSyncService, LocalMergeSyncServiceDeps,
};
use crate::services::master_session_service::MasterSessionService;
use crate::services::native_swarm::{NativeMultiAgentSnapshot, NativeSwarmService};
use crate::services::pr_sync_service::{PrMergeSyncReport, PrSyncService, PrSyncServiceDeps};
use crate::services::project_service::ProjectService;
use crate::services::settings_service::SettingsService;
use crate::services::task_service::{TaskDispatchOptions, TaskService, TaskServiceDeps};
use crate::services::team_service::{TeamService, TeamServiceDeps};
use crate::services::verification_service::VerificationService;
use crate::services::watchdog::{
    StallAlertTracker, StallFinding, WatchdogService, WatchdogServiceDeps,
};
use crate::services::worker_event_service::WorkerEventService;
use crate::services::workflow_service::{WorkflowService, WorkflowStepOutcome, WorkflowStepSpec};
use crate::services::workspace_deliverable_service::WorkspaceDeliverableService;
use crate::services::worktree_cleanup_service::{
    WorktreeCleanupService, WorktreeCleanupServiceDeps,
};
use crate::services::KeyedLockMap;
use crate::system_profile::SystemProfile;
use crate::worker::approval::{ApprovalBroker, PendingApproval};
use crate::worker::provider::ProviderBinaryStatus;
use crate::worker::registry::ProviderRegistry;
use crate::worker::{kill_process_group, WorkerEvent, WorkerPool};
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex as AsyncMutex};

pub use crate::services::project_service::{build_terminal_open_command, parse_ide_command};
pub use crate::services::recovery_service::{
    ResumeInterruptedResult, StartupRecoveryReport, StartupRecoveryService, StartupRecoveryState,
    WorktreeConsistencyOutcome,
};
pub use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};

pub struct Orchestrator {
    pub db: Arc<Database>,
    pub workers: Arc<WorkerPool>,
    pub approvals: Arc<ApprovalBroker>,
    pub scheduler: Arc<TaskScheduler>,
    pub continuation: Arc<MasterContinuationEngine>,
    pub provider_registry: Arc<ProviderRegistry>,
    pub host: Arc<dyn HostBridge>,
    pub runtime: tokio::runtime::Handle,

    // Independent domain services composed via explicit dependency injection
    pub recovery: Arc<StartupRecoveryService>,
    pub approval_service: Arc<ApprovalService>,
    pub attention_service: Arc<AttentionService>,
    pub backlog_service: Arc<BacklogService>,
    pub delivery_service: Arc<DeliveryService>,
    pub master_session_service: Arc<MasterSessionService>,
    pub callback_service: Arc<CallbackDispatchService>,
    pub native_swarm_service: Arc<NativeSwarmService>,
    pub verification_service: Arc<VerificationService>,
    pub settings_service: Arc<SettingsService>,
    pub diagnostics_service: Arc<DiagnosticsService>,
    pub workflow_service: Arc<WorkflowService>,
    pub git_service: Arc<GitService>,
    pub workspace_deliverable_service: Arc<WorkspaceDeliverableService>,
    pub task_service: Arc<TaskService>,
    pub project_service: Arc<ProjectService>,
    pub continuation_service: Arc<ContinuationService>,
    pub worktree_cleanup_service: Arc<WorktreeCleanupService>,
    pub local_merge_sync_service: Arc<LocalMergeSyncService>,
    pub team_service: Arc<TeamService>,
    pub pr_sync_service: Arc<PrSyncService>,
    pub watchdog_service: Arc<WatchdogService>,
    pub worker_event_service: Arc<WorkerEventService>,

    // Shared runtime channels & coordination primitives
    pub worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub master_lock: Arc<AsyncMutex<()>>,
    pub master_acp: Arc<AsyncMutex<Option<PersistentMasterAcp>>>,
    pub master_acp_pid: Arc<AtomicU32>,
    pub master_cancel_requested: Arc<AtomicBool>,
    pub shutting_down: Arc<AtomicBool>,
    pub mcp_url: Arc<Mutex<String>>,
    team_mcp_secret: Arc<Mutex<String>>,
    pub stall_alerts: Arc<StallAlertTracker>,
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
            .unwrap_or_else(|_| SystemProfile::current().recommended_max_concurrent_workers);
        let scheduler = Arc::new(TaskScheduler::new(SchedulerConfig::new(
            max_workers,
            max_workers,
        )));

        let worktrees_root = db.worktrees_root().to_path_buf();
        let enable_startup_gc = db.uses_primary_data_dir();

        // Shared Layer-0 primitives
        let workers = Arc::new(WorkerPool::new());
        let approvals = Arc::new(ApprovalBroker::new());
        let continuation = Arc::new(MasterContinuationEngine::with_db(Arc::clone(&db)));
        let provider_registry = Arc::new(ProviderRegistry::with_builtin_providers());
        let stall_alerts = Arc::new(StallAlertTracker::new());
        let master_lock = Arc::new(AsyncMutex::new(()));
        let master_acp = Arc::new(AsyncMutex::new(None));
        let master_acp_pid = Arc::new(AtomicU32::new(0));
        let master_cancel_requested = Arc::new(AtomicBool::new(false));
        let shutting_down = Arc::new(AtomicBool::new(false));
        let mcp_url = Arc::new(Mutex::new(String::new()));
        let team_mcp_secret = Arc::new(Mutex::new(String::new()));
        let project_git_locks = Arc::new(KeyedLockMap::new());
        let team_locks = Arc::new(KeyedLockMap::new());

        // Layer-1: Leaf domain services
        let recovery = Arc::new(StartupRecoveryService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
            worktrees_root.clone(),
        ));
        let approval_service = Arc::new(ApprovalService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
            Arc::clone(&stall_alerts),
        ));
        let attention_service = Arc::new(AttentionService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
        ));
        let backlog_service = Arc::new(BacklogService::new(Arc::clone(&db), Arc::clone(&host)));
        let delivery_service = Arc::new(DeliveryService::new(Arc::clone(&db), Arc::clone(&host)));
        let master_session_service =
            Arc::new(MasterSessionService::new(Arc::clone(&db), Arc::clone(&host)));
        let callback_service = Arc::new(CallbackDispatchService::new(
            Arc::clone(&db),
            system_callback_tx.clone(),
        ));
        let native_swarm_service = Arc::new(NativeSwarmService::new(Arc::clone(&db)));
        let verification_service =
            Arc::new(VerificationService::new(Arc::clone(&db), Arc::clone(&host)));
        let settings_service = Arc::new(SettingsService::new(
            Arc::clone(&db),
            Arc::clone(&host),
            Arc::clone(&provider_registry),
            Arc::clone(&scheduler),
            Arc::clone(&mcp_url),
            Arc::clone(&master_acp_pid),
        ));

        // Layer-2: Mid-level domain services
        let diagnostics_service = Arc::new(DiagnosticsService::new(
            Arc::clone(&db),
            Arc::clone(&host),
            Arc::clone(&scheduler),
            Arc::clone(&settings_service),
            Arc::clone(&master_session_service),
            Arc::clone(&master_lock),
        ));
        let workflow_service = Arc::new(WorkflowService::new(
            Arc::clone(&db),
            Arc::clone(&approvals),
            Arc::clone(&host),
            Arc::clone(&recovery),
            Arc::clone(&diagnostics_service),
        ));
        let git_service = Arc::new(GitService::new(
            Arc::clone(&db),
            Arc::clone(&host),
            Arc::clone(&scheduler),
            Arc::clone(&workers),
            Arc::clone(&approval_service),
            Arc::clone(&backlog_service),
            Arc::clone(&verification_service),
            Arc::clone(&project_git_locks),
            worktrees_root.clone(),
        ));
        let workspace_deliverable_service = Arc::new(WorkspaceDeliverableService::new(
            Arc::clone(&db),
            Arc::clone(&git_service),
        ));

        // Layer-3: Coordination domain services
        let task_service = Arc::new(TaskService::new(TaskServiceDeps {
            db: Arc::clone(&db),
            host: Arc::clone(&host),
            runtime: runtime.clone(),
            workers: Arc::clone(&workers),
            approvals: Arc::clone(&approvals),
            scheduler: Arc::clone(&scheduler),
            continuation: Arc::clone(&continuation),
            provider_registry: Arc::clone(&provider_registry),
            stall_alerts: Arc::clone(&stall_alerts),
            project_git_locks: Arc::clone(&project_git_locks),
            team_locks: Arc::clone(&team_locks),
            mcp_url: Arc::clone(&mcp_url),
            team_mcp_secret: Arc::clone(&team_mcp_secret),
            worker_event_tx: worker_event_tx.clone(),
            worktrees_root: worktrees_root.clone(),
            approval_service: Arc::clone(&approval_service),
            callback_service: Arc::clone(&callback_service),
            settings_service: Arc::clone(&settings_service),
            verification_service: Arc::clone(&verification_service),
            diagnostics_service: Arc::clone(&diagnostics_service),
            git_service: Arc::clone(&git_service),
        }));
        let project_service = Arc::new(ProjectService::new(
            Arc::clone(&db),
            Arc::clone(&host),
            Arc::clone(&scheduler),
            Arc::clone(&backlog_service),
            Arc::clone(&task_service),
            Arc::clone(&project_git_locks),
        ));
        let continuation_service = Arc::new(ContinuationService::new(ContinuationServiceDeps {
            db: Arc::clone(&db),
            host: Arc::clone(&host),
            runtime: runtime.clone(),
            workers: Arc::clone(&workers),
            continuation: Arc::clone(&continuation),
            system_callback_tx: system_callback_tx.clone(),
            team_locks: Arc::clone(&team_locks),
            backlog_service: Arc::clone(&backlog_service),
            workflow_service: Arc::clone(&workflow_service),
            verification_service: Arc::clone(&verification_service),
            task_service: Arc::clone(&task_service),
            delivery_service: Arc::clone(&delivery_service),
        }));
        let worktree_cleanup_service = Arc::new(WorktreeCleanupService::new(
            WorktreeCleanupServiceDeps {
                db: Arc::clone(&db),
                host: Arc::clone(&host),
                project_git_locks: Arc::clone(&project_git_locks),
                team_locks: Arc::clone(&team_locks),
                runtime: runtime.clone(),
                shutting_down: Arc::clone(&shutting_down),
            },
        ));
        let local_merge_sync_service = Arc::new(LocalMergeSyncService::new(
            LocalMergeSyncServiceDeps {
                db: Arc::clone(&db),
                worktree_cleanup_service: Arc::clone(&worktree_cleanup_service),
                attention_service: Arc::clone(&attention_service),
                shutting_down: Arc::clone(&shutting_down),
            },
        ));
        let team_service = Arc::new(TeamService::new(TeamServiceDeps {
            db: Arc::clone(&db),
            host: Arc::clone(&host),
            runtime: runtime.clone(),
            scheduler: Arc::clone(&scheduler),
            continuation: Arc::clone(&continuation),
            stall_alerts: Arc::clone(&stall_alerts),
            mcp_url: Arc::clone(&mcp_url),
            team_mcp_secret: Arc::clone(&team_mcp_secret),
            project_git_locks: Arc::clone(&project_git_locks),
            team_locks: Arc::clone(&team_locks),
            system_callback_tx: system_callback_tx.clone(),
            approval_service: Arc::clone(&approval_service),
            task_service: Arc::clone(&task_service),
            git_service: Arc::clone(&git_service),
            continuation_service: Arc::clone(&continuation_service),
            worktree_cleanup_service: Arc::clone(&worktree_cleanup_service),
        }));
        let pr_sync_service = Arc::new(PrSyncService::new(PrSyncServiceDeps {
            db: Arc::clone(&db),
            host: Arc::clone(&host),
            git_service: Arc::clone(&git_service),
            task_service: Arc::clone(&task_service),
            team_service: Arc::clone(&team_service),
            continuation_service: Arc::clone(&continuation_service),
            shutting_down: Arc::clone(&shutting_down),
        }));
        let watchdog_service = Arc::new(WatchdogService::new(WatchdogServiceDeps {
            db: Arc::clone(&db),
            host: Arc::clone(&host),
            workers: Arc::clone(&workers),
            continuation: Arc::clone(&continuation),
            stall_alerts: Arc::clone(&stall_alerts),
            system_callback_tx: system_callback_tx.clone(),
            approval_service: Arc::clone(&approval_service),
            task_service: Arc::clone(&task_service),
            team_service: Arc::clone(&team_service),
            continuation_service: Arc::clone(&continuation_service),
        }));
        let worker_event_service = Arc::new(WorkerEventService::new(
            Arc::clone(&db),
            Arc::clone(&workers),
            Arc::clone(&host),
            Arc::clone(&stall_alerts),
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
            provider_registry,
            host,
            runtime: runtime.clone(),
            recovery,
            approval_service,
            attention_service,
            backlog_service,
            delivery_service,
            master_session_service,
            callback_service,
            native_swarm_service,
            verification_service,
            settings_service,
            diagnostics_service,
            workflow_service,
            git_service,
            workspace_deliverable_service,
            task_service,
            project_service,
            continuation_service,
            worktree_cleanup_service,
            local_merge_sync_service,
            team_service,
            pr_sync_service,
            watchdog_service,
            worker_event_service,
            worker_event_tx,
            system_callback_tx,
            master_lock,
            master_acp,
            master_acp_pid,
            master_cancel_requested,
            shutting_down,
            mcp_url,
            team_mcp_secret,
            stall_alerts,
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
            let watchdog_svc = Arc::clone(&orch.watchdog_service);
            let delivery_rt: Arc<dyn DeliveryRuntime> = Arc::clone(&orch) as Arc<dyn DeliveryRuntime>;
            runtime.spawn(async move {
                watchdog_svc.run_stall_watchdog(delivery_rt).await;
            });
        }

        // 4. Background worktree cleanup queue, local merge sensing, orphan GC & remote PR patrol
        //    (primary data dir only so isolated unit tests remain deterministic).
        if enable_startup_gc {
            let cleanup_svc = Arc::clone(&orch.worktree_cleanup_service);
            runtime.spawn(async move {
                cleanup_svc.run_background_loop().await;
            });

            let local_merge_svc = Arc::clone(&orch.local_merge_sync_service);
            runtime.spawn(async move {
                local_merge_svc.run_loop().await;
            });

            let pr_sync_svc = Arc::clone(&orch.pr_sync_service);
            runtime.spawn(async move {
                pr_sync_svc.run_pr_sync_loop().await;
            });

            let git_svc = Arc::clone(&orch.git_service);
            runtime.spawn(async move {
                let res =
                    tokio::task::spawn_blocking(move || git_svc.run_worktree_gc(false, 3600)).await;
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

    /// Non-blocking wakeup triggered when the desktop window regains focus:
    /// wakes both zero-subprocess local branch merge sensing and cooldown-guarded PR batch sync.
    pub fn notify_window_focused(&self) {
        self.local_merge_sync_service.notify_focus_wakeup();
        self.pr_sync_service.notify_focus_wakeup();
    }

    // ---------- Approval & Attention Service Facade ----------

    pub fn list_pending_approvals(&self) -> Vec<PendingApproval> {
        self.approval_service.list_pending()
    }

    pub fn get_attention_inbox(&self) -> Result<AttentionInboxSnapshot> {
        self.attention_service.compute_inbox()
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
        overrides: Option<Value>,
    ) -> Result<PendingApproval> {
        self.approval_service.resolve_with_overrides(
            approval_id,
            action,
            reason,
            answers,
            overrides,
            |run_id, step_id, decision| {
                self.workflow_service
                    .apply_workflow_gate_decision(run_id, step_id, decision)
            },
            |run_id| {
                let wf_svc = Arc::clone(&self.workflow_service);
                self.runtime.spawn(async move {
                    if let Err(err) = wf_svc.execute_runbook_commit_step(&run_id, None).await {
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

    // ---------- Backlog Service Facade ----------

    pub fn list_backlog_items(
        &self,
        project_filter: Option<&str>,
        status: Option<BacklogStatus>,
        include_closed: bool,
    ) -> Result<Vec<BacklogItem>> {
        self.backlog_service
            .list_items(project_filter, status, include_closed)
    }

    pub fn create_backlog_item(
        &self,
        req: CreateBacklogRequest,
        source: BacklogCreateSource,
    ) -> Result<BacklogItem> {
        self.backlog_service.create_item(req, source)
    }

    pub fn update_backlog_item(
        &self,
        item_id: &str,
        req: UpdateBacklogRequest,
    ) -> Result<BacklogItem> {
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

    pub fn run_startup_recovery(&self) -> Result<StartupRecoveryReport> {
        let active_ids = self.workers.active_task_ids();
        self.recovery.run_startup_recovery(&active_ids)
    }

    pub fn last_startup_recovery_report(&self) -> Option<StartupRecoveryReport> {
        self.recovery.last_report()
    }

    pub fn get_startup_recovery(&self) -> Option<StartupRecoveryState> {
        self.recovery.get_pending_recovery()
    }

    pub fn dismiss_startup_recovery(&self) {
        self.recovery.dismiss();
    }

    pub fn resume_interrupted_work(&self) -> Result<ResumeInterruptedResult> {
        let res = self.recovery.resume_interrupted_work(
            |task_id, prompt| {
                self.task_service
                    .send_to_task(task_id, prompt.to_string(), None, None, None, false, vec![])
                    .map(|_| ())
            },
            |team_id| self.team_service.resume_team(team_id),
            |wf_id| self.workflow_service.resume_workflow_run(wf_id),
        )?;
        self.emit_tasks_changed();
        self.emit_teams_changed();
        Ok(res)
    }

    pub fn maybe_auto_resume_interrupted(&self) {
        let resumed = self.recovery.maybe_auto_resume_interrupted(
            |task_id, prompt| {
                self.task_service
                    .send_to_task(task_id, prompt.to_string(), None, None, None, false, vec![])
                    .map(|_| ())
            },
            |team_id| self.team_service.resume_team(team_id),
            |wf_id| self.workflow_service.resume_workflow_run(wf_id),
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

    pub fn record_turn_ui_card(&self, card: Value) {
        self.master_session_service.record_turn_ui_card(card);
    }

    pub fn take_turn_ui_cards(&self) -> Vec<Value> {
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
    ) -> Result<(MasterSession, i64)> {
        self.master_session_service
            .restore_past_session_from_mcp(self, session_id)
    }

    pub async fn restore_past_session(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<(MasterSession, i64)> {
        self.master_session_service
            .restore_past_session(self, session_id)
            .await
    }

    pub async fn compact_master_context(self: &Arc<Self>) -> Result<MasterMessage> {
        self.master_session_service.compact_context(self).await
    }

    // ---------- Settings & Provider Detection Facade ----------

    pub fn check_health(&self) -> HealthStatus {
        self.settings_service.check_health()
    }

    pub fn emit_health_changed(&self) {
        self.settings_service.emit_health_changed();
    }

    pub fn set_default_worker_mode(
        &self,
        mode: &str,
        apply_to_existing_projects: bool,
    ) -> Result<AppSettings> {
        self.settings_service
            .set_default_worker_mode(mode, apply_to_existing_projects)
    }

    pub fn set_default_autonomy_level(&self, level: AutonomyLevel) -> Result<AppSettings> {
        self.settings_service.set_default_autonomy_level(level)
    }

    pub async fn set_master_model(self: &Arc<Self>, model: &str) -> Result<AppSettings> {
        self.settings_service.set_master_model(self, model).await
    }

    pub(crate) fn effective_provider_paths(&self, settings: &AppSettings) -> HashMap<String, String> {
        self.settings_service.effective_provider_paths(settings)
    }

    pub fn resolve_agy_binary_path(&self, settings: &AppSettings) -> String {
        self.settings_service.resolve_agy_binary_path(settings)
    }

    pub fn detect_providers(&self) -> Vec<ProviderBinaryStatus> {
        self.settings_service.detect_providers()
    }

    pub fn get_installed_provider_ids(&self) -> Vec<String> {
        self.settings_service.get_installed_provider_ids()
    }

    pub fn list_models_for_provider(
        &self,
        provider_id: Option<&str>,
        force_refresh: bool,
    ) -> Vec<ModelInfo> {
        self.settings_service
            .list_models_for_provider(provider_id, force_refresh)
    }

    pub fn update_settings(&self, settings: AppSettings) -> Result<AppSettings> {
        self.settings_service
            .update_settings(settings, |task_id| {
                self.task_service.launch_promoted_task(task_id);
            })
    }

    // ---------- Diagnostics, Guardrails & Session Switch Facade ----------

    pub fn export_diagnostics(&self) -> Result<DiagnosticExportResult> {
        self.diagnostics_service.export_diagnostics()
    }

    pub fn get_telemetry_summary(&self, since_ms: Option<i64>) -> Result<TelemetrySummary> {
        self.diagnostics_service.get_telemetry_summary(since_ms)
    }

    pub fn get_scheduler_snapshot(&self) -> SchedulerSnapshot {
        self.diagnostics_service.get_scheduler_snapshot()
    }

    pub fn get_system_profile(&self) -> SystemProfile {
        self.diagnostics_service.get_system_profile()
    }

    pub fn list_master_sessions(&self, include_archived: bool) -> Result<Vec<MasterSession>> {
        self.diagnostics_service
            .list_master_sessions(include_archived)
    }

    pub async fn create_master_session(
        self: &Arc<Self>,
        title: Option<String>,
    ) -> Result<MasterSession> {
        self.diagnostics_service
            .create_master_session(self, title)
            .await
    }

    pub async fn switch_master_session(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<MasterSession> {
        self.diagnostics_service
            .switch_master_session(self, session_id)
            .await
    }

    pub fn evaluate_command_guardrail(
        &self,
        task_id: Option<&str>,
        project_id: Option<&str>,
        action: &str,
        command: &str,
        workdir: &Path,
    ) -> GuardrailDecision {
        self.diagnostics_service
            .evaluate_command_guardrail(task_id, project_id, action, command, workdir)
    }

    // ---------- Native Swarm Inspector Facade ----------

    pub fn get_task_native_swarm(&self, task_id: &str) -> Result<Option<NativeMultiAgentSnapshot>> {
        self.native_swarm_service.get_task_native_swarm(task_id)
    }

    // ---------- Verification Gate Facade ----------

    pub async fn run_task_verification(
        &self,
        task_id: &str,
    ) -> std::result::Result<VerificationReceipt, String> {
        self.verification_service.run_task_verification(task_id).await
    }

    pub async fn run_task_verification_with_timeout(
        &self,
        task_id: &str,
        timeout: Duration,
    ) -> std::result::Result<VerificationReceipt, String> {
        self.verification_service
            .run_task_verification_with_timeout(task_id, timeout)
            .await
    }

    pub fn list_task_verifications(
        &self,
        task_id: &str,
    ) -> std::result::Result<Vec<VerificationReceipt>, String> {
        self.verification_service.list_task_verifications(task_id)
    }

    pub fn check_verification_freshness(
        &self,
        task_id: &str,
    ) -> std::result::Result<(bool, Option<VerificationReceipt>, Option<String>), String> {
        self.verification_service
            .check_verification_freshness(task_id)
    }

    // ---------- Git & Worktree Operations Facade ----------

    pub fn get_task_git_context(&self, task_id: &str) -> Result<TaskGitContext> {
        self.git_service.get_task_git_context(task_id)
    }

    pub fn get_task_diff(&self, task_id: &str) -> Result<DiffResult> {
        self.git_service.get_task_diff(task_id)
    }

    pub fn create_task_pr(
        &self,
        task_id: &str,
        title: Option<&str>,
        body: Option<&str>,
        draft: bool,
        base_branch: Option<&str>,
    ) -> Result<CreatePrResult> {
        let res = self
            .git_service
            .create_task_pr(task_id, title, body, draft, base_branch)?;
        self.attention_service.emit_inbox_updated();
        Ok(res)
    }

    pub fn update_task_pr(
        &self,
        task_id: &str,
        commit_message: Option<&str>,
    ) -> Result<PushBranchResult> {
        self.git_service.update_task_pr(task_id, commit_message)
    }

    pub fn merge_task_worktree(&self, task_id: &str) -> Result<MergeResult> {
        let res = self.git_service.merge_task_worktree(task_id)?;
        if res.success {
            self.attention_service.emit_inbox_updated();
        }
        Ok(res)
    }

    pub fn push_task_branch(&self, task_id: &str) -> Result<PushBranchResult> {
        self.git_service.push_task_branch(task_id)
    }

    pub fn cleanup_task_worktree(&self, task_id: &str, delete_branch: bool) -> Result<String> {
        let msg = self
            .git_service
            .cleanup_task_worktree(task_id, delete_branch, |promoted_id| {
                self.task_service.launch_promoted_task(promoted_id);
            })?;
        self.attention_service.emit_inbox_updated();
        Ok(msg)
    }

    pub fn cleanup_merged_worktrees(
        &self,
        project_filter: Option<&str>,
        dry_run: bool,
    ) -> Result<CleanupMergedWorktreesReport> {
        let report = self
            .git_service
            .cleanup_merged_worktrees(project_filter, dry_run, |promoted_id| {
                self.task_service.launch_promoted_task(promoted_id);
            })?;
        if !dry_run && !report.cleaned.is_empty() {
            self.attention_service.emit_inbox_updated();
        }
        Ok(report)
    }

    pub fn sync_merged_prs(&self) -> Result<PrMergeSyncReport> {
        self.pr_sync_service.sync_merged_prs_once()
    }

    pub fn run_worktree_gc(&self, dry_run: bool, min_age_secs: u64) -> Result<WorktreeGcReport> {
        self.git_service.run_worktree_gc(dry_run, min_age_secs)
    }

    pub fn run_build_cache_gc(
        &self,
        dry_run: bool,
        min_age_secs: u64,
    ) -> Result<crate::git::BuildCacheGcReport> {
        self.git_service.run_build_cache_gc(dry_run, min_age_secs)
    }

    // ---------- Project, File Preview & Attachment Facade ----------

    pub fn validate_authorized_path(&self, raw_path: &str) -> Result<PathBuf> {
        self.project_service.validate_authorized_path(raw_path)
    }

    pub fn read_authorized_file_preview(
        &self,
        raw_ref: &str,
        base_dir: Option<&str>,
    ) -> Result<LocalFilePreview> {
        self.project_service
            .read_authorized_file_preview(raw_ref, base_dir)
    }

    pub fn read_authorized_image_data_url(
        &self,
        raw_ref: &str,
        base_dir: Option<&str>,
    ) -> Result<String> {
        self.project_service
            .read_authorized_image_data_url(raw_ref, base_dir)
    }

    pub fn open_path_in_terminal(&self, raw_path: &str) -> Result<()> {
        self.project_service.open_path_in_terminal(raw_path)
    }

    pub fn open_path_in_ide(&self, raw_path: &str) -> Result<()> {
        self.project_service.open_path_in_ide(raw_path)
    }

    pub fn scan_local_repos(&self, root: Option<&str>, max_depth: usize) -> Result<Vec<Value>> {
        self.project_service.scan_local_repos(root, max_depth)
    }

    pub fn save_attachment_bytes(
        &self,
        bytes: Vec<u8>,
        file_name: Option<String>,
    ) -> Result<Attachment> {
        self.project_service.save_attachment_bytes(bytes, file_name)
    }

    pub fn save_attachment_path(&self, path: String) -> Result<Attachment> {
        self.project_service.save_attachment_path(path)
    }

    pub fn read_attachment_data_url(&self, attachment_id: &str) -> Result<String> {
        self.project_service.read_attachment_data_url(attachment_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_project(
        &self,
        id: Option<String>,
        name: String,
        path: String,
        description: String,
        default_mode: String,
        init_script: Option<String>,
        default_instructions: String,
    ) -> Result<Project> {
        self.project_service.register_project(
            id,
            name,
            path,
            description,
            default_mode,
            init_script,
            default_instructions,
        )
    }

    pub fn update_project_autonomy_settings(
        &self,
        project_id: &str,
        verify_command: Option<String>,
        delivery_policy: DeliveryPolicy,
        autonomy_override: Option<AutonomyLevel>,
    ) -> Result<Project> {
        self.project_service.update_project_autonomy_settings(
            project_id,
            verify_command,
            delivery_policy,
            autonomy_override,
        )
    }

    pub fn detect_project_verify_command(&self, repo_path: &str) -> Option<String> {
        self.project_service.detect_project_verify_command(repo_path)
    }

    pub fn detect_verify_command_for_project(&self, project_id: &str) -> Result<Option<String>> {
        self.project_service
            .detect_verify_command_for_project(project_id)
    }

    pub fn delete_project(&self, id: &str) -> Result<()> {
        self.project_service.delete_project(id)
    }

    pub fn project_summary_map(&self) -> HashMap<String, i64> {
        self.project_service.project_summary_map()
    }

    // ---------- Task Lifecycle & Queued Follow-ups Facade ----------

    pub fn rename_task(&self, task_id: &str, title: &str) -> Result<Task> {
        self.task_service.rename_task(task_id, title)
    }

    pub fn update_task_mode(&self, task_id: &str, mode: &str) -> Result<Task> {
        self.task_service.update_task_mode(task_id, mode)
    }

    pub fn update_task_model(&self, task_id: &str, model: &str) -> Result<Task> {
        self.task_service.update_task_model(task_id, model)
    }

    pub fn update_task_provider(&self, task_id: &str, provider: &str) -> Result<Task> {
        self.task_service.update_task_provider(task_id, provider)
    }

    pub fn get_task_events(&self, task_id: &str) -> Result<Vec<TaskEvent>> {
        self.task_service.get_task_events(task_id)
    }

    pub fn dispatch_task(&self, input: DispatchTaskInput) -> Result<Task> {
        self.task_service.dispatch_task(input)
    }

    pub fn dispatch_task_with_options(
        &self,
        input: DispatchTaskInput,
        options: TaskDispatchOptions,
    ) -> Result<Task> {
        self.task_service.dispatch_task_with_options(input, options)
    }

    pub fn link_task_to_workflow(
        &self,
        task_id: &str,
        workflow_run_id: Option<&str>,
        workflow_step_id: Option<&str>,
    ) -> Result<Task> {
        self.task_service
            .link_task_to_workflow(task_id, workflow_run_id, workflow_step_id)
    }

    pub(crate) fn on_task_terminal_state(
        &self,
        task_opt: Option<&Task>,
        task_id: &str,
        terminal_status: &str,
        total_tokens: Option<i64>,
        record_telemetry: bool,
    ) -> bool {
        self.task_service.on_task_terminal_state(
            task_opt,
            task_id,
            terminal_status,
            total_tokens,
            record_telemetry,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_to_task(
        &self,
        task_id: &str,
        message: String,
        override_mode: Option<String>,
        override_model: Option<String>,
        override_provider: Option<String>,
        force_skip_permissions: bool,
        attachment_ids: Vec<String>,
    ) -> Result<Task> {
        self.task_service.send_to_task(
            task_id,
            message,
            override_mode,
            override_model,
            override_provider,
            force_skip_permissions,
            attachment_ids,
        )
    }

    pub fn list_queued_task_followups(&self, task_id: &str) -> Vec<QueuedTaskFollowup> {
        self.task_service.list_queued_task_followups(task_id)
    }

    pub fn queue_task_followup(
        &self,
        task_id: &str,
        message: String,
        attachment_ids: Vec<String>,
    ) -> Result<Vec<QueuedTaskFollowup>> {
        self.task_service
            .queue_task_followup(task_id, message, attachment_ids)
    }

    pub fn cancel_queued_task_followup(
        &self,
        task_id: &str,
        followup_id: &str,
    ) -> Vec<QueuedTaskFollowup> {
        self.task_service
            .cancel_queued_task_followup(task_id, followup_id)
    }

    pub fn send_queued_task_followup_now(
        &self,
        task_id: &str,
        followup_id: Option<&str>,
    ) -> Result<Task> {
        self.task_service
            .send_queued_task_followup_now(task_id, followup_id)
    }

    pub(crate) fn drain_queued_followups_if_any(&self, task_id: &str) -> bool {
        self.task_service.drain_queued_followups_if_any(task_id)
    }

    pub fn wake_task_for_team_handoff(
        &self,
        task_id: &str,
        clean_board_markdown: String,
        cli_prompt_with_xml: String,
    ) -> Result<Task> {
        self.task_service
            .wake_task_for_team_handoff(task_id, clean_board_markdown, cli_prompt_with_xml)
    }

    pub fn resume_task(
        &self,
        task_id: &str,
        message: Option<String>,
        override_provider: Option<String>,
        override_model: Option<String>,
    ) -> Result<Task> {
        self.task_service
            .resume_task(task_id, message, override_provider, override_model)
    }

    pub fn stop_task(&self, task_id: &str) -> Result<()> {
        self.task_service.stop_task(task_id)
    }

    pub fn archive_task(&self, task_id: &str) -> Result<()> {
        self.task_service.archive_task(task_id)
    }

    pub fn preflight_archive_task(&self, task_id: &str) -> Result<TaskArchivePreflight> {
        self.task_service.preflight_archive_task(task_id)
    }

    pub fn preflight_archive_tasks(
        &self,
        task_ids: Option<&[String]>,
    ) -> Result<Vec<TaskArchivePreflight>> {
        self.task_service.preflight_archive_tasks(task_ids)
    }

    pub fn archive_task_safe(&self, task_id: &str, force: bool) -> Result<ArchiveTaskOutcome> {
        self.task_service.archive_task_safe(task_id, force)
    }

    pub fn archive_completed_tasks(
        &self,
        task_ids: Option<&[String]>,
        project_filter: Option<&str>,
        include_unmerged: bool,
    ) -> Result<BatchArchiveReport> {
        self.task_service
            .archive_completed_tasks(task_ids, project_filter, include_unmerged)
    }

    pub fn unarchive_task(&self, task_id: &str) -> Result<()> {
        self.task_service.unarchive_task(task_id)
    }

    pub fn delete_task(&self, task_id: &str) -> Result<()> {
        self.task_service.delete_task(task_id)
    }

    // ---------- Team Collaboration Facade ----------

    pub fn emit_teams_changed(&self) {
        self.team_service.emit_teams_changed();
    }

    pub fn team_mcp_url_for_task(&self, team_id: &str, task_id: &str) -> Option<String> {
        self.team_service.team_mcp_url_for_task(team_id, task_id)
    }

    pub fn build_team_peer_extra_dirs(
        &self,
        team_id: &str,
        self_task_id: &str,
        self_workdir: &str,
    ) -> Vec<String> {
        self.team_service
            .build_team_peer_extra_dirs(team_id, self_task_id, self_workdir)
    }

    pub fn build_team_member_preamble(
        &self,
        team_id: &str,
        self_task_id: &str,
        member_name: &str,
    ) -> String {
        self.team_service
            .build_team_member_preamble(team_id, self_task_id, member_name)
    }

    pub fn list_team_details(&self) -> Result<Vec<TeamDetail>> {
        self.team_service.list_team_details()
    }

    pub fn list_disbanded_team_details(
        &self,
        limit: i64,
        offset: i64,
        search: Option<&str>,
    ) -> Result<crate::models::TeamPage> {
        self.team_service
            .list_disbanded_team_details(limit, offset, search)
    }

    pub fn get_team_detail(&self, team_id: &str) -> Result<TeamDetail> {
        self.team_service.get_team_detail(team_id)
    }

    pub fn create_team(&self, input: CreateTeamInput) -> Result<TeamDetail> {
        self.team_service.create_team(input)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn post_team_message(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        explicit_mentions: &[String],
        content: &str,
        include_diff: bool,
        attachment_ids: &[String],
    ) -> Result<TeamMessage> {
        self.team_service.post_team_message(
            team_id,
            sender_task_id,
            sender_name,
            explicit_mentions,
            content,
            include_diff,
            attachment_ids,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn post_team_message_with_conclusion(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        explicit_mentions: &[String],
        content: &str,
        include_diff: bool,
        attachment_ids: &[String],
        is_conclusion: bool,
    ) -> Result<TeamMessage> {
        self.team_service.post_team_message_with_conclusion(
            team_id,
            sender_task_id,
            sender_name,
            explicit_mentions,
            content,
            include_diff,
            attachment_ids,
            is_conclusion,
        )
    }

    pub fn disband_team(&self, team_id: &str) -> Result<Team> {
        self.team_service.disband_team(team_id)
    }

    pub fn preflight_disband_team(&self, team_id: &str) -> Result<TeamDisbandPreflight> {
        self.team_service.preflight_disband_team(team_id)
    }

    pub fn disband_team_safe(&self, team_id: &str, force: bool) -> Result<DisbandTeamOutcome> {
        self.team_service.disband_team_safe(team_id, force)
    }

    pub fn disband_completed_teams(
        &self,
        team_ids: Option<&[String]>,
        project_filter: Option<&str>,
    ) -> Result<BatchDisbandTeamsReport> {
        self.team_service
            .disband_completed_teams(team_ids, project_filter)
    }

    pub fn resume_team(&self, team_id: &str) -> Result<TeamDetail> {
        self.team_service.resume_team(team_id)
    }

    pub fn restore_team(&self, team_id: &str) -> Result<TeamDetail> {
        self.team_service.restore_team(team_id)
    }

    pub fn reconcile_team_lifecycle(self: &Arc<Self>, team_id: &str) {
        self.team_service
            .reconcile_team_lifecycle(team_id, Arc::clone(self) as Arc<dyn DeliveryRuntime>);
    }

    pub fn check_pending_team_mentions_on_idle(&self, task_id: &str) {
        self.team_service
            .check_pending_team_mentions_on_idle(task_id);
    }

    // ---------- Workflow & Runbook Facade ----------

    pub fn start_workflow_run(
        &self,
        project_id: &str,
        session_id: Option<&str>,
        goal: &str,
        steps: Vec<WorkflowStepSpec>,
        runbook_id: Option<&str>,
    ) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service
            .start_workflow_run(project_id, session_id, goal, steps, runbook_id)
    }

    pub fn get_workflow_run(
        &self,
        run_id: &str,
    ) -> std::result::Result<Option<WorkflowRun>, String> {
        self.workflow_service.get_workflow_run(run_id)
    }

    pub fn list_workflow_runs(
        &self,
        project_id: Option<&str>,
    ) -> std::result::Result<Vec<WorkflowRun>, String> {
        self.workflow_service.list_workflow_runs(project_id)
    }

    pub fn pause_workflow_run(&self, run_id: &str) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service.pause_workflow_run(run_id)
    }

    pub fn resume_workflow_run(&self, run_id: &str) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service.resume_workflow_run(run_id)
    }

    pub fn cancel_workflow_run(&self, run_id: &str) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service.cancel_workflow_run(run_id)
    }

    pub fn advance_workflow_step(
        &self,
        run_id: &str,
        step_index: usize,
        outcome: WorkflowStepOutcome,
    ) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service
            .advance_workflow_step(run_id, step_index, outcome)
    }

    pub async fn request_workflow_gate(
        &self,
        run_id: &str,
        step_id: &str,
        summary: &str,
        metadata: Value,
    ) -> std::result::Result<WorkflowGateDecision, String> {
        self.workflow_service
            .request_workflow_gate(run_id, step_id, summary, metadata)
            .await
    }

    pub fn apply_workflow_gate_decision(
        &self,
        run_id: &str,
        step_id: &str,
        decision: &WorkflowGateDecision,
    ) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service
            .apply_workflow_gate_decision(run_id, step_id, decision)
    }

    pub fn recover_interrupted_workflows(&self) -> std::result::Result<Vec<WorkflowRun>, String> {
        self.workflow_service.recover_interrupted_workflows()
    }

    pub fn discover_project_runbooks(
        &self,
        project_id: &str,
    ) -> std::result::Result<Vec<ProjectRunbook>, String> {
        self.workflow_service.discover_project_runbooks(project_id)
    }

    pub fn list_project_runbooks(
        &self,
        project_id: &str,
    ) -> std::result::Result<Vec<ProjectRunbook>, String> {
        self.workflow_service.list_project_runbooks(project_id)
    }

    pub fn authorize_project_runbook(
        &self,
        runbook_id: &str,
        authorized: bool,
    ) -> std::result::Result<ProjectRunbook, String> {
        self.workflow_service
            .authorize_project_runbook(runbook_id, authorized)
    }

    pub async fn execute_runbook_prepare_phase(
        &self,
        project_id: &str,
        runbook_id: &str,
        params: Option<Value>,
    ) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service
            .execute_runbook_prepare_phase(project_id, runbook_id, params)
            .await
    }

    pub async fn execute_runbook_commit_step(
        &self,
        run_id: &str,
        overrides: Option<Value>,
    ) -> std::result::Result<WorkflowRun, String> {
        self.workflow_service
            .execute_runbook_commit_step(run_id, overrides)
            .await
    }

    // ---------- Continuation & Post-Task Governance Facade ----------

    pub fn active_master_session_key(&self) -> String {
        self.continuation_service.active_master_session_key()
    }

    pub fn resolve_callback_batch_plan(&self, batch: &[SystemCallbackEvent]) -> CallbackBatchPlan {
        self.continuation_service.resolve_callback_batch_plan(batch)
    }

    pub(crate) fn spawn_post_task_governance_and_notify(
        self: &Arc<Self>,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
    ) {
        self.continuation_service
            .spawn_post_task_governance_and_notify(
                Arc::clone(self) as Arc<dyn DeliveryRuntime>,
                task,
                base_detail,
                has_auto_promoted_downstream,
            );
    }

    pub async fn run_post_task_governance_and_notify(
        self: &Arc<Self>,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
    ) {
        self.continuation_service
            .run_post_task_governance_and_notify(
                Arc::clone(self) as Arc<dyn DeliveryRuntime>,
                task,
                base_detail,
                has_auto_promoted_downstream,
            )
            .await;
    }

    pub async fn run_team_post_completion_governance_and_notify(
        self: &Arc<Self>,
        team: Team,
        members: Vec<Task>,
        base_detail: String,
    ) {
        self.continuation_service
            .run_team_post_completion_governance_and_notify(
                Arc::clone(self) as Arc<dyn DeliveryRuntime>,
                team,
                members,
                base_detail,
            )
            .await;
    }

    pub fn list_pending_continuations(&self) -> Vec<PendingContinuation> {
        self.continuation_service.list_pending_continuations()
    }

    pub fn get_task_ci_state(&self, task_id: &str) -> std::result::Result<Option<TaskCiState>, String> {
        self.db
            .get_task_ci_state(task_id)
            .map_err(|e| e.to_string())
    }

    pub fn list_task_ci_states(&self) -> std::result::Result<Vec<TaskCiState>, String> {
        self.db.list_task_ci_states().map_err(|e| e.to_string())
    }

    pub fn get_team_workspaces(&self, team_id: &str) -> Result<Vec<WorkspaceDeliverable>> {
        self.workspace_deliverable_service
            .build_team_deliverables(team_id)
    }

    pub fn get_task_workspaces(&self, task_id: &str) -> Result<Vec<WorkspaceDeliverable>> {
        self.workspace_deliverable_service
            .build_task_deliverables(task_id)
    }

    pub fn emit_continuations_changed(&self) {
        self.continuation_service.emit_continuations_changed();
    }

    pub fn attach_continuation_goal(
        &self,
        raw_targets: Vec<String>,
        goal: String,
        mode: ContinuationUpdateMode,
        backlog_item_id: Option<String>,
        wake_if_already_settled: bool,
    ) -> Result<AttachContinuationResult> {
        self.continuation_service.attach_continuation_goal(
            raw_targets,
            goal,
            mode,
            backlog_item_id,
            wake_if_already_settled,
        )
    }

    pub fn clear_continuation_goal(
        &self,
        continuation_id: Option<&str>,
        target: Option<&str>,
    ) -> Result<usize> {
        self.continuation_service
            .clear_continuation_goal(continuation_id, target)
    }

    // ---------- Watchdog Facade ----------

    pub fn try_auto_settle_stalled_tool(
        self: &Arc<Self>,
        task_id: &str,
        finding: &StallFinding,
    ) -> std::result::Result<bool, String> {
        self.watchdog_service.try_auto_settle_stalled_tool(
            task_id,
            finding,
            Arc::clone(self) as Arc<dyn DeliveryRuntime>,
        )
    }

    // ---------- MCP Config, Skills & Host Event Helpers ----------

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
        self.task_service.emit_tasks_changed();
    }

    pub fn emit_task_updated(&self, task_id: &str) {
        self.task_service.emit_task_updated(task_id);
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

    pub fn emit_ui_action(&self, kind: &str, payload: Value) {
        self.emit_event(
            "ui-action",
            UiActionEvent {
                kind: kind.to_string(),
                payload,
            },
        );
    }

    pub fn emit_event<T: serde::Serialize>(&self, event: &str, payload: T) {
        emit_serialized(self.host.as_ref(), event, &payload);
    }

    pub(crate) fn send_native_notification(&self, title: &str, body: &str) {
        crate::services::send_native_notification_if_enabled(
            &self.db,
            self.host.as_ref(),
            title,
            body,
        );
    }

    pub fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.worktree_cleanup_service.notify();
        self.local_merge_sync_service.notify_focus_wakeup();
        self.pr_sync_service.notify_shutdown();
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
        logging::flush();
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
        self.verification_service
            .enforce_verification_gate(task_id, project)
    }

    fn check_verification_freshness(
        &self,
        task_id: &str,
    ) -> std::result::Result<(bool, Option<VerificationReceipt>, Option<String>), String> {
        self.verification_service
            .check_verification_freshness(task_id)
    }

    fn merge_task_worktree(&self, task_id: &str) -> Result<MergeResult> {
        Orchestrator::merge_task_worktree(self, task_id)
    }

    fn cleanup_task_worktree(&self, task_id: &str, delete_branch: bool) -> Result<String> {
        Orchestrator::cleanup_task_worktree(self, task_id, delete_branch)
    }

    fn archive_task(&self, task_id: &str) -> Result<()> {
        self.task_service.archive_task(task_id)
    }

    fn disband_team(&self, team_id: &str) -> Result<()> {
        self.team_service.disband_team(team_id).map(|_| ())
    }

    fn create_task_pr(&self, task_id: &str, draft: bool) -> Result<CreatePrResult> {
        Orchestrator::create_task_pr(self, task_id, None, None, draft, None)
    }
}
