//! Core task lifecycle, DAG promotion, queued follow-up, and async worktree materialization
//! service (`TaskService`).

mod archive_guard;
mod dag_scheduler;
mod dispatch;
mod followups;
mod lifecycle;
mod messaging;
mod worker_launch;
mod worktree_prep;

pub use archive_guard::{
    evaluate_task_archive_preflight, format_task_risk_reason_label, TaskArchiveEvalContext,
};
pub use dispatch::TaskDispatchOptions;
pub use lifecycle::{normalize_task_title, MAX_TASK_TITLE_CHARS};
#[allow(unused_imports)]
pub(crate) use worker_launch::resolve_effective_worker_model;

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::master::TaskStreamEvent;
use crate::models::QueuedTaskFollowup;
use crate::scheduler::TaskScheduler;
use crate::services::approval_service::ApprovalService;
use crate::services::callback_service::CallbackDispatchService;
use crate::services::continuation_service::MasterContinuationEngine;
use crate::services::diagnostics_service::DiagnosticsService;
use crate::services::git_service::GitService;
use crate::services::settings_service::SettingsService;
use crate::services::task_context_service::TaskContextService;
use crate::services::team_service::{derive_team_mcp_url, emit_teams_changed_for_db};
use crate::services::verification_service::VerificationService;
use crate::services::watchdog::StallAlertTracker;
use crate::services::KeyedLockMap;
use crate::worker::approval::ApprovalBroker;
use crate::worker::registry::ProviderRegistry;
use crate::worker::{WorkerEvent, WorkerPool};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use worktree_prep::WorktreePrepTracker;

#[derive(Debug, Clone)]
pub(crate) struct QueuedLaunchSpec {
    pub prompt: String,
    pub force_skip_permissions: bool,
    pub attachment_paths: Vec<String>,
    pub native_team: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TaskRunMetrics {
    pub started_at: Option<i64>,
    pub stall_count: i64,
    pub retry_count: i64,
    pub auto_settled: bool,
}

/// Explicit dependency bundle for constructing [`TaskService`].
pub struct TaskServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub runtime: tokio::runtime::Handle,
    pub workers: Arc<WorkerPool>,
    pub approvals: Arc<ApprovalBroker>,
    pub scheduler: Arc<TaskScheduler>,
    pub continuation: Arc<MasterContinuationEngine>,
    pub provider_registry: Arc<ProviderRegistry>,
    pub stall_alerts: Arc<StallAlertTracker>,
    pub project_git_locks: Arc<KeyedLockMap>,
    pub team_locks: Arc<KeyedLockMap>,
    pub mcp_url: Arc<Mutex<String>>,
    pub team_mcp_secret: Arc<Mutex<String>>,
    pub worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    pub worktrees_root: PathBuf,
    pub approval_service: Arc<ApprovalService>,
    pub callback_service: Arc<CallbackDispatchService>,
    pub settings_service: Arc<SettingsService>,
    pub verification_service: Arc<VerificationService>,
    pub diagnostics_service: Arc<DiagnosticsService>,
    pub git_service: Arc<GitService>,
    pub task_context_service: Arc<TaskContextService>,
}

/// Core task lifecycle, DAG promotion, queued follow-up, and async worktree materialization
/// service (`TaskService`).
pub struct TaskService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    runtime: tokio::runtime::Handle,
    workers: Arc<WorkerPool>,
    approvals: Arc<ApprovalBroker>,
    scheduler: Arc<TaskScheduler>,
    continuation: Arc<MasterContinuationEngine>,
    provider_registry: Arc<ProviderRegistry>,
    stall_alerts: Arc<StallAlertTracker>,
    project_git_locks: Arc<KeyedLockMap>,
    team_locks: Arc<KeyedLockMap>,
    mcp_url: Arc<Mutex<String>>,
    team_mcp_secret: Arc<Mutex<String>>,
    worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    worktrees_root: PathBuf,
    approval_service: Arc<ApprovalService>,
    callback_service: Arc<CallbackDispatchService>,
    settings_service: Arc<SettingsService>,
    verification_service: Arc<VerificationService>,
    diagnostics_service: Arc<DiagnosticsService>,
    git_service: Arc<GitService>,
    task_context_service: Arc<TaskContextService>,
    worktree_prep: Arc<WorktreePrepTracker>,
    task_run_metrics: Mutex<HashMap<String, TaskRunMetrics>>,
    queued_launches: Mutex<HashMap<String, QueuedLaunchSpec>>,
    queued_followups: Mutex<HashMap<String, Vec<QueuedTaskFollowup>>>,
}

impl TaskService {
    pub fn new(deps: TaskServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            runtime: deps.runtime,
            workers: deps.workers,
            approvals: deps.approvals,
            scheduler: deps.scheduler,
            continuation: deps.continuation,
            provider_registry: deps.provider_registry,
            stall_alerts: deps.stall_alerts,
            project_git_locks: deps.project_git_locks,
            team_locks: deps.team_locks,
            mcp_url: deps.mcp_url,
            team_mcp_secret: deps.team_mcp_secret,
            worker_event_tx: deps.worker_event_tx,
            worktrees_root: deps.worktrees_root,
            approval_service: deps.approval_service,
            callback_service: deps.callback_service,
            settings_service: deps.settings_service,
            verification_service: deps.verification_service,
            diagnostics_service: deps.diagnostics_service,
            git_service: deps.git_service,
            task_context_service: deps.task_context_service,
            worktree_prep: Arc::new(WorktreePrepTracker::default()),
            task_run_metrics: Mutex::new(HashMap::new()),
            queued_launches: Mutex::new(HashMap::new()),
            queued_followups: Mutex::new(HashMap::new()),
        }
    }

    fn emit_event<T: serde::Serialize>(&self, event: &str, payload: T) {
        emit_serialized(self.host.as_ref(), event, &payload);
    }

    pub(crate) fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            self.emit_event("tasks-updated", tasks);
        }
    }

    pub(crate) fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            self.emit_event("task-updated", task);
        }
    }

    fn emit_teams_changed(&self) {
        emit_teams_changed_for_db(&self.db, self.host.as_ref());
    }

    pub(crate) fn detach_and_stop_task_worker(&self, task_id: &str) -> bool {
        let had_active = self.workers.detach_and_stop(task_id);
        self.emit_event(
            "task-stream",
            TaskStreamEvent {
                task_id: task_id.to_string(),
                active: false,
                text: String::new(),
            },
        );
        had_active
    }

    /// Non-blocking worker detach + immediate `SIGTERM` (returns OS PID for async `SIGKILL` fallback).
    pub(crate) fn detach_and_stop_task_worker_nonblocking(&self, task_id: &str) -> Option<u32> {
        let pid = self.workers.detach_and_send_sigterm(task_id);
        self.emit_event(
            "task-stream",
            TaskStreamEvent {
                task_id: task_id.to_string(),
                active: false,
                text: String::new(),
            },
        );
        pid
    }

    pub(crate) fn remove_queued_launch(&self, task_id: &str) {
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
    }

    pub(crate) fn record_task_run_started(&self, task_id: &str) {
        let now = chrono::Utc::now().timestamp_millis();
        let mut guard = self
            .task_run_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(task_id.to_string()).or_default();
        entry.started_at = Some(now);
        entry.stall_count = 0;
        entry.auto_settled = false;
    }

    pub(crate) fn mark_task_next_run_retry(&self, task_id: &str) {
        let mut guard = self
            .task_run_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(task_id.to_string()).or_default();
        entry.retry_count = entry.retry_count.saturating_add(1);
    }

    pub(crate) fn record_task_stall(&self, task_id: &str, auto_settled: bool) {
        let mut guard = self
            .task_run_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(task_id.to_string()).or_default();
        entry.stall_count = entry.stall_count.saturating_add(1);
        if auto_settled {
            entry.auto_settled = true;
        }
    }

    pub(crate) fn take_task_run_metrics(&self, task_id: &str) -> Option<TaskRunMetrics> {
        self.task_run_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id)
    }

    pub(crate) fn clear_task_run_metrics(&self, task_id: &str) {
        self.task_run_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
    }

    pub(crate) fn cleanup_task_runtime_for_removal(&self, task_id: &str) {
        self.approval_service.cancel_for_task(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.remove_queued_launch(task_id);
        self.clear_task_run_metrics(task_id);
        self.clear_queued_task_followups(task_id);
        self.stall_alerts.clear(task_id);
        self.clear_worktree_tracking(task_id);
    }

    fn worktrees_root(&self) -> &Path {
        &self.worktrees_root
    }

    fn project_git_lock(&self, project_id: &str) -> Arc<Mutex<()>> {
        self.project_git_locks.get(project_id)
    }

    fn team_lock(&self, team_id: &str) -> Arc<Mutex<()>> {
        self.team_locks.get(team_id)
    }

    fn team_mcp_url_for_task(&self, team_id: &str, task_id: &str) -> Option<String> {
        let base = self
            .mcp_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let secret = self
            .team_mcp_secret
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        derive_team_mcp_url(&base, &secret, team_id, task_id)
    }

    fn cancel_task_approvals(&self, task_id: &str) {
        self.approval_service.cancel_for_task(task_id);
    }

    fn notify_callback_batches_changed(&self) {
        self.callback_service.notify_batches_changed();
    }

    pub(crate) fn clear_worktree_tracking(&self, task_id: &str) {
        self.worktree_prep.cleanup_task(task_id);
    }
}
