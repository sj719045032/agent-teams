use crate::attachments;
use crate::db::Database;
use crate::git;
use crate::i18n;
use crate::logging;
use crate::master::{
    self, MasterBusyEvent, MasterStreamEvent, MasterTraceEvent, PersistentMasterAcp,
    TaskStreamEvent,
};
use crate::models::{MasterMessage, ModelInfo, UiActionEvent};
use crate::scheduler::{SchedulerConfig, TaskScheduler};
use crate::worker::approval::{ApprovalBroker, ApprovalDecision, PendingApproval};
use crate::worker::registry::ProviderRegistry;
use crate::worker::{kill_process_group, WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use uuid::Uuid;

pub use crate::services::project_service::parse_ide_command;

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
    pub provider_registry: Arc<ProviderRegistry>,
    pub app: AppHandle,
    pub worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub master_lock: Arc<AsyncMutex<()>>,
    pub master_acp: Arc<AsyncMutex<Option<PersistentMasterAcp>>>,
    pub master_acp_pid: Arc<AtomicU32>,
    pub master_cancel_requested: Arc<AtomicBool>,
    pub mcp_url: Mutex<String>,
    pub stalled_notified: Mutex<HashSet<String>>,
    pub cached_models: Mutex<HashMap<String, Vec<ModelInfo>>>,
    pub cached_providers: Mutex<Option<Vec<crate::worker::provider::ProviderBinaryStatus>>>,
    project_git_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    turn_touched_task_ids: Mutex<Vec<String>>,
    turn_ui_cards: Mutex<Vec<serde_json::Value>>,
    report_batches: Mutex<ReportBatchTracker>,
    pub(crate) task_started_at: Mutex<HashMap<String, i64>>,
    pub(crate) queued_launches: Mutex<HashMap<String, QueuedLaunchSpec>>,
}

#[derive(Debug, Clone)]
pub struct SystemCallbackEvent {
    pub task_id: String,
    pub project_name: String,
    pub task_title: String,
    pub kind: String, // done | error | waiting_input | stalled
    pub detail: String,
}

#[derive(Debug, Clone)]
pub enum CallbackSignal {
    Event(SystemCallbackEvent),
    CheckBatches,
}

#[derive(Debug, Clone)]
struct ReportBatch {
    id: u64,
    task_ids: Vec<String>,
    stashed: HashMap<String, SystemCallbackEvent>,
    sealed: bool,
}

/// Coalesces completion reports for tasks dispatched together in the same Master turn:
/// - While sibling tasks in the same batch are still running/queued/waiting, normal
///   `done` events are stashed (inline dispatch rows still update live in place).
/// - Once every task in the batch reaches a terminal state, all stashed events flush
///   together as ONE single consolidated Master summary.
/// - Urgent events (`error`, `stalled`) always flush immediately without waiting.
#[derive(Debug, Default)]
pub(crate) struct ReportBatchTracker {
    next_batch_id: u64,
    open_batch_id: Option<u64>,
    batches: HashMap<u64, ReportBatch>,
    task_to_batch: HashMap<String, u64>,
}

impl ReportBatchTracker {
    pub fn begin_turn_batch(&mut self) -> u64 {
        // Seal any previously left-open batch defensively
        if let Some(prev_id) = self.open_batch_id.take() {
            if let Some(b) = self.batches.get_mut(&prev_id) {
                b.sealed = true;
            }
        }
        self.next_batch_id += 1;
        let id = self.next_batch_id;
        self.batches.insert(
            id,
            ReportBatch {
                id,
                task_ids: Vec::new(),
                stashed: HashMap::new(),
                sealed: false,
            },
        );
        self.open_batch_id = Some(id);
        id
    }

    pub fn record_dispatched_task(&mut self, task_id: &str) {
        if task_id.trim().is_empty() {
            return;
        }
        let Some(batch_id) = self.open_batch_id else {
            return;
        };
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            if !batch.task_ids.iter().any(|x| x == task_id) {
                batch.task_ids.push(task_id.to_string());
            }
            self.task_to_batch.insert(task_id.to_string(), batch_id);
        }
    }

    pub fn seal_turn_batch(&mut self) {
        if let Some(batch_id) = self.open_batch_id.take() {
            if let Some(batch) = self.batches.get_mut(&batch_id) {
                if batch.task_ids.is_empty() {
                    self.batches.remove(&batch_id);
                } else {
                    batch.sealed = true;
                }
            }
        }
    }

    fn is_task_still_active(status: Option<&str>) -> bool {
        matches!(status, Some("running" | "queued" | "waiting_input"))
    }

    fn is_batch_ready(batch: &ReportBatch, live_statuses: &HashMap<String, String>) -> bool {
        if !batch.sealed {
            return false;
        }
        batch.task_ids.iter().all(|tid| {
            batch.stashed.contains_key(tid)
                || !Self::is_task_still_active(live_statuses.get(tid).map(|s| s.as_str()))
        })
    }

    fn remove_and_drain_batch(&mut self, batch_id: u64) -> Vec<SystemCallbackEvent> {
        let Some(mut batch) = self.batches.remove(&batch_id) else {
            return Vec::new();
        };
        for tid in &batch.task_ids {
            if self.task_to_batch.get(tid) == Some(&batch_id) {
                self.task_to_batch.remove(tid);
            }
        }
        let mut out = Vec::new();
        for tid in &batch.task_ids {
            if let Some(ev) = batch.stashed.remove(tid) {
                out.push(ev);
            }
        }
        // Any remaining stashed events (defensive)
        out.extend(batch.stashed.into_values());
        out
    }

    pub fn ingest(
        &mut self,
        event: SystemCallbackEvent,
        live_statuses: &HashMap<String, String>,
    ) -> Vec<SystemCallbackEvent> {
        let is_urgent = matches!(event.kind.as_str(), "error" | "stalled");
        let batch_id_opt = self.task_to_batch.get(&event.task_id).copied();

        let Some(batch_id) = batch_id_opt else {
            return vec![event];
        };

        if is_urgent {
            if let Some(batch) = self.batches.get_mut(&batch_id) {
                batch.stashed.insert(event.task_id.clone(), event.clone());
                if Self::is_batch_ready(batch, live_statuses) {
                    return self.remove_and_drain_batch(batch_id);
                }
                // Remove urgent task from stashed so it isn't reported twice when siblings finish
                batch.stashed.remove(&event.task_id);
            }
            return vec![event];
        }

        if let Some(batch) = self.batches.get_mut(&batch_id) {
            batch.stashed.insert(event.task_id.clone(), event);
            if Self::is_batch_ready(batch, live_statuses) {
                return self.remove_and_drain_batch(batch_id);
            }
            return Vec::new();
        }

        vec![event]
    }

    pub fn drain_ready_batches(
        &mut self,
        live_statuses: &HashMap<String, String>,
    ) -> Vec<Vec<SystemCallbackEvent>> {
        let mut ready_ids: Vec<u64> = self
            .batches
            .values()
            .filter(|b| Self::is_batch_ready(b, live_statuses))
            .map(|b| b.id)
            .collect();
        ready_ids.sort_unstable();

        let mut flushed = Vec::new();
        for id in ready_ids {
            let events = self.remove_and_drain_batch(id);
            if !events.is_empty() {
                flushed.push(events);
            }
        }
        flushed
    }
}

impl Orchestrator {
    pub fn new(db: Arc<Database>, app: AppHandle) -> Arc<Self> {
        let (worker_event_tx, worker_event_rx) = mpsc::unbounded_channel();
        let (system_callback_tx, system_callback_rx) = mpsc::unbounded_channel();

        // 1. Crash recovery: converge any leftover running/queued tasks from an unexpected exit
        match db.reconcile_interrupted_tasks(&HashSet::new()) {
            Ok(report) => {
                logging::info("recovery", &report.summary);
            }
            Err(e) => {
                logging::warn("recovery", &format!("启动任务崩溃恢复巡检失败: {}", e));
            }
        }

        // 2. Initialize concurrency scheduler from persisted settings
        let max_workers = db
            .load_settings()
            .map(|s| s.max_concurrent_workers)
            .unwrap_or(crate::scheduler::DEFAULT_MAX_GLOBAL_CONCURRENT);
        let scheduler = Arc::new(TaskScheduler::new(SchedulerConfig::new(
            max_workers,
            max_workers,
        )));

        let orch = Arc::new(Self {
            db,
            workers: Arc::new(WorkerPool::new()),
            approvals: Arc::new(ApprovalBroker::new()),
            scheduler,
            provider_registry: Arc::new(ProviderRegistry::with_builtin_providers()),
            app,
            worker_event_tx,
            system_callback_tx,
            master_lock: Arc::new(AsyncMutex::new(())),
            master_acp: Arc::new(AsyncMutex::new(None)),
            master_acp_pid: Arc::new(AtomicU32::new(0)),
            master_cancel_requested: Arc::new(AtomicBool::new(false)),
            mcp_url: Mutex::new(String::new()),
            stalled_notified: Mutex::new(HashSet::new()),
            cached_models: Mutex::new(HashMap::new()),
            cached_providers: Mutex::new(None),
            project_git_locks: Mutex::new(HashMap::new()),
            turn_touched_task_ids: Mutex::new(Vec::new()),
            turn_ui_cards: Mutex::new(Vec::new()),
            report_batches: Mutex::new(ReportBatchTracker::default()),
            task_started_at: Mutex::new(HashMap::new()),
            queued_launches: Mutex::new(HashMap::new()),
        });

        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                orch_clone.run_worker_event_loop(worker_event_rx).await;
            });
        }

        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                orch_clone
                    .run_system_callback_loop(system_callback_rx)
                    .await;
            });
        }

        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                orch_clone.run_stall_watchdog().await;
            });
        }

        // 3. Background safe orphan worktree GC scan (min_age_secs = 3600)
        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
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
        let _ = self.app.emit(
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

    pub(crate) fn cancel_task_approvals(&self, task_id: &str) {
        for removed in self.approvals.cancel_for_task(task_id) {
            let _ = self.app.emit(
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

    pub fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            let _ = self.app.emit("tasks-updated", tasks);
        }
    }

    /// Lightweight incremental update for a single task (avoids full-table reload + full-board churn).
    pub fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            let _ = self.app.emit("task-updated", task);
        }
    }

    pub fn emit_projects_changed(&self) {
        if let Ok(projects) = self.db.list_projects() {
            let _ = self.app.emit("projects-updated", projects);
        }
    }

    pub fn emit_master_messages_changed(&self) {
        if let Ok(msgs) = self.db.list_master_messages(200) {
            let _ = self.app.emit("master-messages-updated", msgs);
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
        let _ = self.app.emit(
            "ui-action",
            UiActionEvent {
                kind: kind.to_string(),
                payload,
            },
        );
    }

    pub fn emit_health_changed(&self) {
        let status = self.check_health();
        let _ = self.app.emit("health-updated", status);
    }

    pub fn emit_master_busy(&self, busy: bool, status_text: &str) {
        let _ = self.app.emit(
            "master-busy",
            MasterBusyEvent {
                busy,
                status_text: status_text.to_string(),
            },
        );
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
        let _ = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
    }

    // ---------- Lifecycle & Shutdown ----------

    pub fn shutdown_all(&self) {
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
        let pid = self.master_acp_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            logging::info("orchestrator", &format!("用户手动中止总控进程 (pid={})", pid));
            kill_process_group(pid);
            let _ = self.app.emit(
                "master-stream",
                MasterStreamEvent {
                    active: false,
                    role: "assistant".to_string(),
                    text: String::new(),
                },
            );
            let _ = self.app.emit(
                "master-trace",
                MasterTraceEvent {
                    active: false,
                    steps: vec![],
                },
            );
            self.emit_master_busy(false, "");
            return true;
        }
        false
    }

    // ---------- Master Console Coordination ----------

    pub async fn send_master_user_message(
        self: &Arc<Self>,
        content: String,
        attachment_ids: Vec<String>,
    ) -> Result<MasterMessage> {
        let resolved_attachments = self.db.get_attachments_by_ids(
            &attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        let trimmed = content.trim().to_string();
        if trimmed.is_empty() && resolved_attachments.is_empty() {
            return Err(anyhow!("消息不能为空"));
        }
        let display_text = if trimmed.is_empty() {
            "请查看附带的图片".to_string()
        } else {
            trimmed
        };

        let user_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "user".to_string(),
            content: display_text.clone(),
            related_task_ids: vec![],
            attachments: resolved_attachments.clone(),
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.append_master_message(&user_msg)?;
        self.emit_master_messages_changed();

        let _guard = self.master_lock.lock().await;
        self.master_cancel_requested.store(false, Ordering::SeqCst);
        self.clear_turn_touched_tasks();
        self.clear_turn_ui_cards();
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin_turn_batch();
        self.emit_master_busy(true, "总控大管家正在调度...");

        let reply_res =
            master::run_master_turn(self, &display_text, &resolved_attachments, false).await;
        let was_cancelled = self.master_cancel_requested.swap(false, Ordering::SeqCst);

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
        let final_reply_text = merge_turn_ui_cards(&reply_text, turn_cards);
        let assistant_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "assistant".to_string(),
            content: final_reply_text,
            related_task_ids: touched_task_ids,
            attachments: vec![],
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.append_master_message(&assistant_msg)?;
        // Emit persisted message FIRST, then clear stream, trace & busy to prevent UI height-collapse flash
        self.emit_master_messages_changed();
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seal_turn_batch();
        self.notify_callback_batches_changed();
        let _ = self.app.emit(
            "master-stream",
            MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            },
        );
        let _ = self.app.emit(
            "master-trace",
            MasterTraceEvent {
                active: false,
                steps: vec![],
            },
        );
        self.emit_master_busy(false, "");
        self.emit_tasks_changed();
        self.emit_projects_changed();
        Ok(assistant_msg)
    }

    pub async fn reset_master_context(self: &Arc<Self>) -> Result<()> {
        let _guard = self.master_lock.lock().await;
        let mut settings = self.db.load_settings()?;
        settings.master_conversation_id = None;
        self.db.save_settings(&settings)?;
        let _ = master::reset_warm_master(self).await;
        self.db.clear_master_messages()?;
        self.emit_master_messages_changed();
        Ok(())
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
                    let _ = self.db.append_task_event(
                        &task_id,
                        "init",
                        None,
                        None,
                        &format!("会话已建立 ({}){}", conversation_id, model_note),
                    );
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::Preview {
                    task_id,
                    run_id,
                    summary_text,
                    total_tokens,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self
                        .db
                        .update_task_progress(&task_id, &summary_text, total_tokens);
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
                    let _ = self.app.emit(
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
                    let _ = self
                        .db
                        .update_task_progress(&task_id, &summary_text, total_tokens);
                    if let Ok(ev) = self.db.append_task_event(
                        &task_id,
                        "step",
                        step_index,
                        Some(&step_type),
                        &raw_content,
                    ) {
                        let _ = self.app.emit("task-event", ev);
                    }
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::ApprovalRequested { run_id, approval } => {
                    if !self.workers.is_current_run(&approval.task_id, run_id) {
                        self.cancel_task_approvals(&approval.task_id);
                        continue;
                    }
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
                    let _ = self.db.update_task_status(
                        &approval.task_id,
                        "waiting_input",
                        Some(&step_summary),
                        None,
                        Some(&approval.detail),
                        None,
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
                            approval.detail
                        ),
                    ) {
                        let _ = self.app.emit("task-event", ev);
                    }
                    let _ = self.app.emit("approval-requested", &approval);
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
                WorkerEvent::ApprovalResolved {
                    task_id,
                    run_id,
                    approval_id,
                    allowed,
                    allow_task,
                    title,
                } => {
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
                    let _ = self.db.update_task_status(
                        &task_id,
                        "running",
                        Some(&status_text),
                        None,
                        None,
                        None,
                    );
                    let _ = self.app.emit(
                        "approval-resolved",
                        serde_json::json!({
                            "approvalId": approval_id,
                            "taskId": task_id,
                            "allowed": allowed,
                            "allowTask": allow_task,
                        }),
                    );
                    self.emit_task_updated(&task_id);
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
                    self.workers.finish_run(&task_id, run_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);

                    let task_opt = self.db.get_task(&task_id).ok().flatten();
                    let mode = task_opt
                        .as_ref()
                        .map(|t| t.mode.as_str())
                        .unwrap_or("turbo");

                    if let Some(tok) = total_tokens {
                        let _ = self.db.update_task_progress(&task_id, "处理完成", Some(tok));
                    }

                    // Run git diff on blocking pool so worker event loop stays responsive
                    if let Some(ref t) = task_opt {
                        let workdir = t.workdir.clone();
                        let base_branch = t.base_branch.clone();
                        let isolation_type = t.isolation_type.clone();
                        if let Ok(Ok(diff)) = tokio::task::spawn_blocking(move || {
                            git::get_diff(&workdir, base_branch.as_deref(), &isolation_type)
                        })
                        .await
                        {
                            let _ = self.db.update_task_diff_stats(
                                &task_id,
                                diff.files.len() as i64,
                                diff.total_additions,
                                diff.total_deletions,
                            );
                        }
                    }

                    let short_summary: String = response.trim().chars().take(1800).collect();

                    let (new_status, step_text, waiting_reason, cb_kind) =
                        if !denied_actions.is_empty() {
                            let reason = format!(
                                "部分操作未获授权：{}",
                                denied_actions.join("、")
                            );
                            ("waiting_input", "部分操作待处理", Some(reason), "waiting_input")
                        } else if mode == "plan" {
                            ("done", "已完成（只读）", None, "done")
                        } else {
                            ("done", "已完成，待验收", None, "done")
                        };

                    let _ = self.db.update_task_status(
                        &task_id,
                        new_status,
                        Some(step_text),
                        Some(&short_summary),
                        None,
                        waiting_reason.as_deref(),
                    );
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
                        let _ = self.app.emit("task-event", ev);
                    }
                    // Clear stream AFTER persisting done event to prevent UI collapse flash
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    self.emit_tasks_changed();

                    let updated_task = self.db.get_task(&task_id).ok().flatten();
                    self.on_task_terminal_state(
                        updated_task.as_ref().or(task_opt.as_ref()),
                        &task_id,
                        new_status,
                        total_tokens,
                        true,
                    );
                    if let Some(tid) = updated_task
                        .as_ref()
                        .and_then(|t| t.team_id.as_deref())
                    {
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

                        let _ = self.system_callback_tx.send(CallbackSignal::Event(
                            SystemCallbackEvent {
                                task_id: t.id,
                                project_name: t.project_name,
                                task_title: t.title,
                                kind: cb_kind.to_string(),
                                detail: format!(
                                    "状态: {}\n权限模式: {}\n变更: {} 个文件 (+{} -{})\n等待原因: {}\n子 Agent 输出摘要:\n{}",
                                    cb_kind,
                                    t.mode,
                                    t.diff_files_count,
                                    t.diff_additions,
                                    t.diff_deletions,
                                    waiting_reason.unwrap_or_else(|| "无".to_string()),
                                    short_summary
                                ),
                            },
                        ));
                    }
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
                    self.workers.finish_run(&task_id, run_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    let _ = self.db.update_task_status(
                        &task_id,
                        "error",
                        Some("执行出错，请查看详情"),
                        None,
                        Some(&message),
                        None,
                    );
                    if let Ok(ev) =
                        self.db
                            .append_task_event(&task_id, "error", None, None, &message)
                    {
                        let _ = self.app.emit("task-event", ev);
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
                            SystemCallbackEvent {
                                task_id: t.id,
                                project_name: t.project_name,
                                task_title: t.title,
                                kind: "error".to_string(),
                                detail: message,
                            },
                        ));
                    }
                }
                WorkerEvent::Stopped { task_id, run_id } => {
                    // Crucial: ignore Stopped emitted by an old run superseded by send_to_task!
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.cancel_task_approvals(&task_id);
                    self.workers.finish_run(&task_id, run_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    let _ = self.db.update_task_status(
                        &task_id,
                        "stopped",
                        Some("已停止（可随时续跑）"),
                        None,
                        None,
                        None,
                    );
                    let _ = self
                        .db
                        .append_task_event(&task_id, "stopped", None, None, "进程已中止");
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

            let live_statuses = self.db.list_task_status_map().unwrap_or_default();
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
            let mut prompt = if batch.len() > 1 {
                String::from(
                    "[同批后台任务全部完成汇总 — 请直接向用户做极简合并汇报（无需调用任何工具）：用 1 句总览 + 每个任务 1 行精炼结论（≤40字/条，不要贴大段原始命令输出或冗余代码框），严禁附带 <ui_cards>；末尾附 <next_actions>[...]</next_actions> 给出 2~3 个一键下一步动作]\n\n",
                )
            } else {
                String::from(
                    "[系统事件自动回调 — 请直接向用户做极简汇报（无需调用任何工具）：用 2~3 句说清结果或报错原因及建议下一步（不要贴冗长日志墙，严禁附带 <ui_cards>）；末尾附 <next_actions>[...]</next_actions> 给出 2~3 个一键下一步动作]\n\n",
                )
            };
            for (idx, ev) in batch.iter().enumerate() {
                prompt.push_str(&format!(
                    "{}. [{}] 任务《{}》(task_id: {}) — 事件类型: {}\n{}\n\n",
                    idx + 1,
                    ev.project_name,
                    ev.task_title,
                    ev.task_id,
                    ev.kind,
                    ev.detail
                ));
            }

            let _guard = self.master_lock.lock().await;
            self.master_cancel_requested.store(false, Ordering::SeqCst);
            self.emit_master_busy(true, "总控正在汇总子 Agent 进展...");
            let summary = match master::run_master_turn(&self, &prompt, &[], true).await {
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

            let msg = MasterMessage {
                id: Uuid::new_v4().to_string(),
                role: "system_event".to_string(),
                content: summary,
                related_task_ids: related_ids,
                attachments: vec![],
                created_at: Utc::now().timestamp_millis(),
            };
            let _ = self.db.upsert_or_append_system_event(&msg);
            self.emit_master_messages_changed();
            let _ = self.app.emit(
                "master-stream",
                MasterStreamEvent {
                    active: false,
                    role: "system_event".to_string(),
                    text: String::new(),
                },
            );
            let _ = self.app.emit(
                "master-trace",
                MasterTraceEvent {
                    active: false,
                    steps: vec![],
                },
            );
            self.emit_master_busy(false, "");
        }
    }

    async fn run_stall_watchdog(self: Arc<Self>) {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            let timeout_mins = self
                .db
                .load_settings()
                .map(|s| s.stall_timeout_minutes)
                .unwrap_or(8)
                .max(1);
            let threshold_ms = timeout_mins * 60 * 1000;
            let now = Utc::now().timestamp_millis();

            if let Ok(tasks) = self.db.list_tasks(false) {
                let mut to_notify = Vec::new();
                {
                    let mut notified = self
                        .stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let active_ids: HashSet<String> = tasks
                        .iter()
                        .filter(|t| t.status == "running")
                        .map(|t| t.id.clone())
                        .collect();
                    notified.retain(|id| active_ids.contains(id));

                    for t in tasks {
                        if t.status == "running" && !notified.contains(&t.id) {
                            let is_swarm_wait = t.latest_step_text.contains("等待团队")
                                || t.latest_step_text.contains("Swarm")
                                || t.latest_step_text.contains("swarm_wait");
                            let effective_threshold = if is_swarm_wait {
                                threshold_ms.saturating_mul(3)
                            } else {
                                threshold_ms
                            };
                            if now - t.last_activity_at >= effective_threshold {
                                notified.insert(t.id.clone());
                                to_notify.push(t);
                            }
                        }
                    }
                }

                for t in to_notify {
                    let mins = (now - t.last_activity_at) / 60_000;
                    let detail = format!(
                        "该任务已连续 {} 分钟没有新步骤输出（最后状态：{}），可能卡在长命令或外部依赖上。",
                        mins, t.latest_step_text
                    );
                    let loc = i18n::normalize_locale(
                        &self
                            .db
                            .load_settings()
                            .map(|s| s.language)
                            .unwrap_or_default(),
                    );
                    let stall_detail = match loc {
                        i18n::Locale::ZhCn => format!("已 {} 分钟无新进展", mins),
                        i18n::Locale::EnUs => format!("No output for {}m", mins),
                    };
                    let notif = i18n::notification_text_with_detail(
                        "stalled",
                        &t.project_name,
                        &t.title,
                        Some(&stall_detail),
                        loc,
                    );
                    self.send_native_notification(&notif.title, &notif.body);
                    let _ = self.system_callback_tx.send(CallbackSignal::Event(
                        SystemCallbackEvent {
                            task_id: t.id,
                            project_name: t.project_name,
                            task_title: t.title,
                            kind: "stalled".to_string(),
                            detail,
                        },
                    ));
                }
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
    for source in [
        existing.get("root").and_then(|v| v.as_str()),
        incoming.get("root").and_then(|v| v.as_str()),
    ] {
        if let Some(raw_root) = source {
            for part in raw_root.split(',') {
                let cleaned = part.trim();
                if !cleaned.is_empty() && seen_roots.insert(cleaned.to_string()) {
                    roots.push(cleaned.to_string());
                }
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

fn extract_existing_ui_card_types(text: &str) -> HashSet<String> {
    let mut existing = HashSet::new();
    let lower = text.to_ascii_lowercase();
    let open_tag = "<ui_cards>";
    let close_tag = "</ui_cards>";
    let mut search_from = 0usize;

    while let Some(rel_start) = lower[search_from..].find(open_tag) {
        let content_start = search_from + rel_start + open_tag.len();
        let Some(rel_end) = lower[content_start..].find(close_tag) else {
            break;
        };
        let content_end = content_start + rel_end;
        let json_slice = text[content_start..content_end].trim();
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(json_slice) {
            if let Some(arr) = parsed.as_array() {
                for item in arr {
                    if let Some(t) = item.get("type").and_then(|v| v.as_str()) {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            existing.insert(trimmed.to_string());
                        }
                    }
                }
            } else if let Some(t) = parsed.get("type").and_then(|v| v.as_str()) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    existing.insert(trimmed.to_string());
                }
            }
        }
        search_from = content_end + close_tag.len();
    }
    existing
}

/// Safely merges backend-recorded structured UI cards into the master assistant's reply text
/// as `\n<ui_cards>[...]</ui_cards>`, skipping any card type that the LLM already included
/// in its own `<ui_cards>` block.
pub fn merge_turn_ui_cards(reply_text: &str, auto_cards: Vec<serde_json::Value>) -> String {
    if auto_cards.is_empty() {
        return reply_text.to_string();
    }
    let existing_types = extract_existing_ui_card_types(reply_text);
    let filtered: Vec<serde_json::Value> = auto_cards
        .into_iter()
        .filter(|card| {
            card.get("type")
                .and_then(|v| v.as_str())
                .map(|t| !t.trim().is_empty() && !existing_types.contains(t.trim()))
                .unwrap_or(false)
        })
        .collect();

    if filtered.is_empty() {
        return reply_text.to_string();
    }

    match serde_json::to_string(&filtered) {
        Ok(json_str) => format!(
            "{}\n<ui_cards>{}</ui_cards>",
            reply_text.trim_end(),
            json_str
        ),
        Err(_) => reply_text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_merge_turn_ui_cards_appends_when_absent() {
        let out = merge_turn_ui_cards(
            "已打开最新 Diff。",
            vec![json!({ "type": "diff", "projectName": "demo" })],
        );
        assert_eq!(
            out,
            "已打开最新 Diff。\n<ui_cards>[{\"projectName\":\"demo\",\"type\":\"diff\"}]</ui_cards>"
        );
    }

    #[test]
    fn test_merge_turn_ui_cards_skips_duplicate_types_from_llm() {
        let reply = "当前配置如下：\n<ui_cards>[{\"type\":\"settings\"}]</ui_cards>";
        let out = merge_turn_ui_cards(
            reply,
            vec![
                json!({ "type": "settings" }),
                json!({ "type": "diff", "projectName": "demo" }),
            ],
        );
        assert!(out.starts_with(reply));
        assert!(out.ends_with("\n<ui_cards>[{\"projectName\":\"demo\",\"type\":\"diff\"}]</ui_cards>"));
    }

    #[test]
    fn test_merge_turn_ui_cards_all_duplicated_returns_original() {
        let reply = "任务状态：\n<UI_CARDS>[{\"type\":\"tasks\",\"filter\":\"active\"}]</UI_CARDS>";
        let out = merge_turn_ui_cards(reply, vec![json!({ "type": "tasks" })]);
        assert_eq!(out, reply);
    }

    #[test]
    fn test_merge_turn_ui_cards_handles_malformed_existing_json() {
        let reply = "内容\n<ui_cards>{broken json</ui_cards>";
        let out = merge_turn_ui_cards(reply, vec![json!({ "type": "projects" })]);
        assert!(out.ends_with("\n<ui_cards>[{\"type\":\"projects\"}]</ui_cards>"));
    }

    #[test]
    fn test_merge_turn_ui_cards_empty_auto_cards() {
        let reply = "纯文本回复";
        assert_eq!(merge_turn_ui_cards(reply, vec![]), reply);
    }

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
    fn test_report_batch_tracker_coalesces_parallel_done_and_flushes_urgent_immediately() {
        let mut tracker = ReportBatchTracker::default();
        tracker.begin_turn_batch();
        tracker.record_dispatched_task("t1");
        tracker.record_dispatched_task("t2");
        tracker.seal_turn_batch();

        let mk_ev = |id: &str, kind: &str| SystemCallbackEvent {
            task_id: id.to_string(),
            project_name: "demo".to_string(),
            task_title: format!("Task {}", id),
            kind: kind.to_string(),
            detail: "ok".to_string(),
        };

        // t1 finishes while t2 is still running -> stashed, no spam!
        let mut statuses = HashMap::new();
        statuses.insert("t1".to_string(), "done".to_string());
        statuses.insert("t2".to_string(), "running".to_string());
        assert!(tracker.ingest(mk_ev("t1", "done"), &statuses).is_empty());

        // t2 finishes -> both t1 & t2 flush together in ONE consolidated batch in dispatch order!
        statuses.insert("t2".to_string(), "done".to_string());
        let flushed = tracker.ingest(mk_ev("t2", "done"), &statuses);
        assert_eq!(flushed.len(), 2);
        assert_eq!(flushed[0].task_id, "t1");
        assert_eq!(flushed[1].task_id, "t2");

        // Second batch: t3 done, t4 errors while t5 still running -> t4 flushes immediately,
        // then when t5 stops manually, drain_ready_batches flushes stashed t3.
        tracker.begin_turn_batch();
        tracker.record_dispatched_task("t3");
        tracker.record_dispatched_task("t4");
        tracker.record_dispatched_task("t5");
        tracker.seal_turn_batch();

        let mut st2 = HashMap::new();
        st2.insert("t3".to_string(), "done".to_string());
        st2.insert("t4".to_string(), "running".to_string());
        st2.insert("t5".to_string(), "running".to_string());
        assert!(tracker.ingest(mk_ev("t3", "done"), &st2).is_empty());

        st2.insert("t4".to_string(), "error".to_string());
        let urgent = tracker.ingest(mk_ev("t4", "error"), &st2);
        assert_eq!(urgent.len(), 1);
        assert_eq!(urgent[0].task_id, "t4");

        // User stops t5 -> batch now has no active siblings -> drain_ready_batches flushes t3
        st2.insert("t5".to_string(), "stopped".to_string());
        let drained = tracker.drain_ready_batches(&st2);
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].len(), 1);
        assert_eq!(drained[0][0].task_id, "t3");
    }
}
