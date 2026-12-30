//! System callback coalescing & autonomous continuation dispatch service (`CallbackDispatchService`).
//!
//! Owns `ReportBatchTracker` batching, 1200ms callback coalescing windows, and dispatching
//! settled task/team callback batches through `MasterContinuationEngine` to either passive
//! reporting or bounded autonomous Master continuation turns.

use crate::db::Database;
use crate::master::{self, MasterStreamEvent, MasterTraceEvent};
use crate::models::MasterMessage;
use crate::orchestrator::Orchestrator;
use crate::services::report_batch::{CallbackSignal, ReportBatchTracker, SystemCallbackEvent};
use chrono::Utc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use uuid::Uuid;

pub struct CallbackDispatchService {
    db: Arc<Database>,
    report_batches: Mutex<ReportBatchTracker>,
    system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
}

impl CallbackDispatchService {
    pub fn new(
        db: Arc<Database>,
        system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    ) -> Self {
        Self {
            db,
            report_batches: Mutex::new(ReportBatchTracker::default()),
            system_callback_tx,
        }
    }

    pub fn begin_turn_batch(&self) {
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin_turn_batch();
    }

    pub fn seal_turn_batch(&self) {
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seal_turn_batch();
    }

    pub fn record_dispatched_task(&self, task_id: &str) {
        self.report_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_dispatched_task(task_id);
    }

    pub fn notify_batches_changed(&self) {
        let _ = self.system_callback_tx.send(CallbackSignal::CheckBatches);
    }

    pub fn send_event(&self, event: SystemCallbackEvent) {
        let _ = self.system_callback_tx.send(CallbackSignal::Event(event));
    }

    /// Ingests incoming callback events into `ReportBatchTracker`, drains any batches whose
    /// sibling tasks have all settled against live DB statuses, and merges into one deduplicated
    /// batch (latest event per `task_id` wins).
    pub fn coalesce_ready_batch(
        &self,
        incoming_events: Vec<SystemCallbackEvent>,
        check_batches: bool,
    ) -> Vec<SystemCallbackEvent> {
        let mut live_statuses = self.db.list_task_status_map().unwrap_or_default();
        if let Ok(teams) = self.db.list_teams_tiered(48) {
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

        let mut batch: Vec<SystemCallbackEvent> = Vec::new();
        for group in flush_groups {
            for ev in group {
                if let Some(existing) = batch.iter_mut().find(|e| e.task_id == ev.task_id) {
                    existing.replace_accumulating_refs(ev);
                } else {
                    batch.push(ev);
                }
            }
        }
        batch
    }

    pub async fn run_loop(
        self: Arc<Self>,
        orch: Arc<Orchestrator>,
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
                            existing.replace_accumulating_refs(ev);
                        } else {
                            incoming_events.push(ev);
                        }
                    }
                    CallbackSignal::CheckBatches => check_batches = true,
                }
            }

            let batch = self.coalesce_ready_batch(incoming_events, check_batches);
            if batch.is_empty() {
                continue;
            }

            self.dispatch_batch(&orch, batch).await;
        }
    }

    async fn dispatch_batch(&self, orch: &Arc<Orchestrator>, batch: Vec<SystemCallbackEvent>) {
        let related_ids: Vec<String> = batch.iter().map(|e| e.task_id.clone()).collect();
        let _guard = orch.master_lock.lock().await;
        let plan = orch.resolve_callback_batch_plan(&batch);
        let is_autonomous = plan.directive.is_autonomous();
        orch.master_cancel_requested.store(false, Ordering::SeqCst);
        orch.master_session_service.clear_session_switched_flag();

        if is_autonomous {
            orch.clear_turn_touched_tasks();
            orch.clear_turn_ui_cards();
            self.begin_turn_batch();
            orch.emit_master_busy(true, "总控正在自主衔接下一阶段...");
        } else {
            orch.emit_master_busy(true, "总控正在汇总子 Agent 进展...");
        }

        let turn_res = master::run_master_turn(orch, &plan.prompt, &[], true, None).await;
        let was_cancelled = orch.master_cancel_requested.swap(false, Ordering::SeqCst);
        let turn_ok = turn_res.is_ok();
        let summary = match turn_res {
            Ok(text) if !text.trim().is_empty() => text,
            _ => format_fallback_callback_summary(&batch),
        };

        let (touched_in_turn, turn_cards) = if is_autonomous {
            let touched = orch.take_turn_touched_tasks();
            let cards = orch.take_turn_ui_cards();
            self.seal_turn_batch();
            self.notify_batches_changed();
            (touched, cards)
        } else {
            (Vec::new(), Vec::new())
        };

        let extracted = crate::directives::extract_master_directives(&summary);
        if orch.shutting_down.load(Ordering::SeqCst) {
            return;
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

        orch.emit_master_messages_changed();
        let latest_context_usage = orch.emit_master_context_usage();
        orch.emit_master_stream(MasterStreamEvent {
            active: false,
            role: "system_event".to_string(),
            text: String::new(),
        });
        orch.emit_master_trace(MasterTraceEvent {
            active: false,
            steps: vec![],
        });
        orch.emit_master_busy(false, "");
        if is_autonomous {
            orch.emit_tasks_changed();
            orch.emit_teams_changed();
            orch.emit_projects_changed();
        }
        let session_switched = orch.master_session_service.take_session_switched_flag();
        if session_switched {
            master::drop_warm_master(orch).await;
        }
        drop(_guard);

        if turn_ok && !was_cancelled && !session_switched && latest_context_usage.should_auto_compact
        {
            orch.maybe_spawn_auto_compact();
        }
    }
}

pub(crate) fn format_fallback_callback_summary(batch: &[SystemCallbackEvent]) -> String {
    batch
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
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project, Task, TaskStatus};

    fn seed_task(db: &Database, id: &str, status: TaskStatus) {
        let now = Utc::now().timestamp_millis();
        let _ = db.upsert_project(&Project {
            id: "proj-cb".into(),
            name: "cb-repo".into(),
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
        });
        db.insert_task(&Task {
            id: id.into(),
            project_id: "proj-cb".into(),
            project_name: "cb-repo".into(),
            title: format!("Task {}", id),
            prompt: "work".into(),
            status: status.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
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
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    }

    #[test]
    fn test_callback_dispatch_service_coalesces_batches_and_deduplicates_by_task_id() {
        let db_path = std::env::temp_dir().join(format!(
            "baton-callback-svc-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let (tx, _rx) = mpsc::unbounded_channel();
        let svc = CallbackDispatchService::new(Arc::clone(&db), tx);

        seed_task(&db, "t-a", TaskStatus::Done);
        seed_task(&db, "t-b", TaskStatus::Running);

        // Register a 2-task turn batch; t-a finishing alone should wait for running t-b
        svc.begin_turn_batch();
        svc.record_dispatched_task("t-a");
        svc.record_dispatched_task("t-b");
        svc.seal_turn_batch();

        let held = svc.coalesce_ready_batch(
            vec![SystemCallbackEvent::new(
                "t-a",
                "cb-repo",
                "Task t-a",
                "done",
                "first line\nsecond line",
            )],
            false,
        );
        assert!(held.is_empty(), "batch must wait while sibling t-b is running");

        // Once t-b settles to done, both events flush together in one merged batch
        db.update_task_status_if(
            "t-b",
            &[TaskStatus::Running.as_str()],
            TaskStatus::Done.as_str(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let flushed = svc.coalesce_ready_batch(
            vec![SystemCallbackEvent::new(
                "t-b",
                "cb-repo",
                "Task t-b",
                "done",
                "finished b",
            )],
            true,
        );
        assert_eq!(flushed.len(), 2);

        let fallback = format_fallback_callback_summary(&flushed);
        assert!(fallback.contains("Task t-a"));
        assert!(fallback.contains("Task t-b"));

        let _ = std::fs::remove_file(&db_path);
    }
}
