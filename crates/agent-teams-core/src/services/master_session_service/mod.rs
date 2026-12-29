//! Master console session & turn coordinator (`MasterSessionService`).
//!
//! Owns Master runtime state & context telemetry, turn-scoped touched tasks and UI card
//! deduplication/merging, in-flight idempotent message deduplication, zero-LLM `/status`
//! fast path, session archival/restoration, and manual/automatic context compaction.

mod compaction;
mod fast_status;
mod turn;
mod ui_cards;

#[allow(unused_imports)]
pub(crate) use compaction::derive_archived_session_title;
#[allow(unused_imports)]
pub(crate) use fast_status::{build_fast_status_reply, is_pure_status_fast_path};
pub(crate) use ui_cards::record_ui_card_into;

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::master::{
    self, MasterBusyEvent, MasterContextUsage, MasterRuntimeState, MasterStreamEvent,
    MasterTraceEvent,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use turn::InFlightMasterSend;

pub struct MasterSessionService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    master_runtime: Mutex<MasterRuntimeState>,
    in_flight_master_sends: Arc<Mutex<Vec<InFlightMasterSend>>>,
    in_flight_send_seq: AtomicU64,
    master_auto_compacting: Arc<AtomicBool>,
    master_session_switched_in_turn: Arc<AtomicBool>,
    turn_touched_task_ids: Mutex<Vec<String>>,
    turn_ui_cards: Mutex<Vec<serde_json::Value>>,
}

impl MasterSessionService {
    pub fn new(db: Arc<Database>, host: Arc<dyn HostBridge>) -> Self {
        let svc = Self {
            db,
            host,
            master_runtime: Mutex::new(MasterRuntimeState::default()),
            in_flight_master_sends: Arc::new(Mutex::new(Vec::new())),
            in_flight_send_seq: AtomicU64::new(1),
            master_auto_compacting: Arc::new(AtomicBool::new(false)),
            master_session_switched_in_turn: Arc::new(AtomicBool::new(false)),
            turn_touched_task_ids: Mutex::new(Vec::new()),
            turn_ui_cards: Mutex::new(Vec::new()),
        };
        let _ = svc.compute_context_usage();
        svc
    }

    // ---------- Runtime State & Context Telemetry ----------

    pub fn get_runtime_state(&self) -> MasterRuntimeState {
        let _ = self.compute_context_usage();
        self.master_runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn compute_context_usage(&self) -> MasterContextUsage {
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

    pub fn emit_context_usage(&self) -> MasterContextUsage {
        let usage = self.compute_context_usage();
        emit_serialized(self.host.as_ref(), "master-context-usage", &usage);
        usage
    }

    pub fn record_turn_usage(&self, used_tokens: Option<i64>, context_window: Option<i64>) {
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
        let _ = self.emit_context_usage();
    }

    pub fn clear_context_usage(&self) {
        let _ = self
            .db
            .set_setting(master::MASTER_CONTEXT_USED_TOKENS_KEY, "");
        let _ = self.db.set_setting(master::MASTER_CONTEXT_WINDOW_KEY, "");
        let _ = self.emit_context_usage();
    }

    pub fn is_busy(&self) -> bool {
        self.master_runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .busy
    }

    pub fn emit_busy(&self, busy: bool, status_text: &str) {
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
        emit_serialized(
            self.host.as_ref(),
            "master-busy",
            &MasterBusyEvent {
                busy,
                status_text: status_text.to_string(),
            },
        );
    }

    pub fn emit_stream(&self, stream: MasterStreamEvent) {
        {
            let mut rt = self
                .master_runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.stream = stream.clone();
        }
        emit_serialized(self.host.as_ref(), "master-stream", &stream);
    }

    pub fn emit_trace(&self, trace: MasterTraceEvent) {
        {
            let mut rt = self
                .master_runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.trace = trace.clone();
        }
        emit_serialized(self.host.as_ref(), "master-trace", &trace);
    }

    pub fn clear_session_switched_flag(&self) {
        self.master_session_switched_in_turn
            .store(false, Ordering::SeqCst);
    }

    pub fn take_session_switched_flag(&self) -> bool {
        self.master_session_switched_in_turn
            .swap(false, Ordering::SeqCst)
    }

    pub fn mark_session_switched(&self) {
        self.master_session_switched_in_turn
            .store(true, Ordering::SeqCst);
    }

    // ---------- Turn Accumulators (Touched Tasks & UI Cards) ----------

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

    fn emit_master_messages_changed(&self) {
        if let Ok(msgs) = self.db.list_master_messages(200) {
            emit_serialized(self.host.as_ref(), "master-messages-updated", &msgs);
        }
    }

    fn emit_settings_changed(&self) {
        if let Ok(settings) = self.db.load_settings() {
            emit_serialized(self.host.as_ref(), "settings-updated", &settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoopHostBridge;
    use crate::i18n;
    use crate::models::MasterMessage;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn test_master_session_service_standalone_runtime_and_turn_accumulators() {
        let db_path = std::env::temp_dir().join(format!(
            "baton-master-session-svc-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let svc = MasterSessionService::new(Arc::clone(&db), Arc::new(NoopHostBridge));

        assert!(!svc.is_busy());
        svc.emit_busy(true, "planning");
        assert!(svc.is_busy());
        svc.record_turn_touched_task("t-1");
        svc.record_turn_touched_task("t-1");
        svc.record_turn_touched_task("t-2");
        assert_eq!(svc.take_turn_touched_tasks(), vec!["t-1", "t-2"]);
        assert!(svc.take_turn_touched_tasks().is_empty());

        svc.record_turn_ui_card(json!({"type": "tasks", "filter": "all"}));
        svc.record_turn_ui_card(json!({"type": "tasks", "filter": "active"}));
        let cards = svc.take_turn_ui_cards();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["filter"], "active");

        svc.record_turn_usage(Some(100_000), Some(200_000));
        let state = svc.get_runtime_state();
        assert_eq!(state.context_usage.used_tokens, Some(100_000));
        assert_eq!(state.context_usage.context_window, Some(200_000));

        svc.clear_context_usage();
        assert_eq!(svc.get_runtime_state().context_usage.used_tokens, None);

        let title = derive_archived_session_title(
            &[MasterMessage {
                id: "m1".into(),
                role: "user".into(),
                content: "[/status] 帮我巡检所有仓库状态".into(),
                related_task_ids: vec![],
                attachments: vec![],
                ui_cards: vec![],
                next_actions: vec![],
                quoted_message_id: None,
                created_at: 1,
            }],
            i18n::Locale::ZhCn,
        );
        assert_eq!(title, "帮我巡检所有仓库状态");

        let _ = std::fs::remove_file(&db_path);
    }
}
