//! Master user turn execution, cancellation, and idempotent in-flight deduplication.

use super::fast_status::{build_fast_status_reply, is_pure_status_fast_path};
use super::MasterSessionService;
use crate::attachments;
use crate::db::MasterUserMessageInsertOutcome;
use crate::i18n;
use crate::logging;
use crate::master::{self, MasterStreamEvent, MasterTraceEvent};
use crate::models::{Attachment, MasterMessage, Project};
use crate::orchestrator::Orchestrator;
use crate::worker::kill_process_group;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const MASTER_USER_DEDUP_WINDOW_MS: i64 = 5_000;

#[derive(Debug, Clone)]
pub(super) struct InFlightMasterSend {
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

struct PreparedUserSend {
    display_text: String,
    resolved_attachments: Vec<Attachment>,
    resolved_playbook: Option<crate::skills::ResolvedSkillPlaybook>,
    normalized_skill_id: Option<String>,
    locale: i18n::Locale,
    projects: Vec<Project>,
    clean_client_id: Option<String>,
    fingerprint: String,
    user_msg: MasterMessage,
}

enum DedupAcquireOutcome {
    Proceed(InFlightMasterSendGuard),
    Duplicate(MasterMessage),
}

impl MasterSessionService {
    // ---------- Turn Cancellation ----------

    pub fn cancel_master_turn(&self, orch: &Orchestrator) -> bool {
        orch.master_cancel_requested.store(true, Ordering::SeqCst);
        let session_key = orch.active_master_session_key();
        orch.continuation.mark_user_cancelled(&session_key);
        orch.emit_continuations_changed();
        let pid = orch.master_acp_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            logging::info("orchestrator", &format!("用户手动中止总控进程 (pid={})", pid));
            kill_process_group(pid);
            self.emit_stream(MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            });
            self.emit_trace(MasterTraceEvent {
                active: false,
                steps: vec![],
            });
            self.emit_busy(false, "");
            return true;
        }
        false
    }

    // ---------- Master User Turn Entrypoint ----------

    pub async fn send_user_message(
        &self,
        orch: &Arc<Orchestrator>,
        content: String,
        attachment_ids: Vec<String>,
        skill_id: Option<String>,
        client_message_id: Option<String>,
        quoted_message_id: Option<String>,
        related_task_ids: Vec<String>,
    ) -> Result<MasterMessage> {
        let prepared = self.prepare_user_send(
            &content,
            attachment_ids,
            skill_id,
            client_message_id,
            quoted_message_id,
            related_task_ids,
        )?;

        let _in_flight_guard = match self.acquire_dedup_guard(&prepared)? {
            DedupAcquireOutcome::Proceed(guard) => guard,
            DedupAcquireOutcome::Duplicate(existing) => return Ok(existing),
        };

        if let Some(fast_reply) = self.try_fast_status_reply(orch, &content, &prepared)? {
            return Ok(fast_reply);
        }

        self.execute_master_turn(orch, prepared).await
    }

    fn prepare_user_send(
        &self,
        content: &str,
        attachment_ids: Vec<String>,
        skill_id: Option<String>,
        client_message_id: Option<String>,
        quoted_message_id: Option<String>,
        related_task_ids: Vec<String>,
    ) -> Result<PreparedUserSend> {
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
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let formatted_text = crate::skills::format_user_display_text(
            normalized_skill_id.as_deref(),
            content,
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
            normalized_skill_id.as_deref(),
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

        Ok(PreparedUserSend {
            display_text,
            resolved_attachments,
            resolved_playbook,
            normalized_skill_id,
            locale,
            projects,
            clean_client_id,
            fingerprint,
            user_msg,
        })
    }

    /// Atomic in-flight + DB idempotent dedup check (never held across `.await`).
    fn acquire_dedup_guard(&self, prepared: &PreparedUserSend) -> Result<DedupAcquireOutcome> {
        let mut in_flight = self
            .in_flight_master_sends
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let dup_in_flight = in_flight.iter().any(|entry| {
            entry.fingerprint == prepared.fingerprint
                || (prepared.clean_client_id.is_some()
                    && entry.client_message_id == prepared.clean_client_id)
        });
        if dup_in_flight {
            logging::info(
                "orchestrator",
                "忽略并发重复的总控用户消息（相同请求正在处理中）",
            );
            let existing = self
                .db
                .find_latest_matching_master_user_message(
                    &prepared.display_text,
                    &prepared.resolved_attachments,
                    prepared.clean_client_id.as_deref(),
                )
                .ok()
                .flatten()
                .unwrap_or_else(|| prepared.user_msg.clone());
            return Ok(DedupAcquireOutcome::Duplicate(existing));
        }

        let master_is_busy = !in_flight.is_empty() || self.is_busy();
        match self.db.append_master_user_message_idempotent(
            &prepared.user_msg,
            prepared.clean_client_id.as_deref(),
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
                return Ok(DedupAcquireOutcome::Duplicate(existing));
            }
        }

        let token = self.in_flight_send_seq.fetch_add(1, Ordering::Relaxed);
        in_flight.push(InFlightMasterSend {
            token,
            fingerprint: prepared.fingerprint.clone(),
            client_message_id: prepared.clean_client_id.clone(),
        });
        Ok(DedupAcquireOutcome::Proceed(InFlightMasterSendGuard {
            in_flight: Arc::clone(&self.in_flight_master_sends),
            token,
        }))
    }

    fn try_fast_status_reply(
        &self,
        orch: &Orchestrator,
        raw_content: &str,
        prepared: &PreparedUserSend,
    ) -> Result<Option<MasterMessage>> {
        if !is_pure_status_fast_path(
            prepared.normalized_skill_id.as_deref(),
            raw_content,
            !prepared.resolved_attachments.is_empty(),
            prepared.locale,
            &prepared.projects,
        ) {
            return Ok(None);
        }

        let tasks = self.db.list_tasks(false).unwrap_or_default();
        let teams = self.db.list_active_teams().unwrap_or_default();
        let pending_approvals = orch.list_pending_approvals();
        let fast = build_fast_status_reply(
            prepared.locale,
            &prepared.projects,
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
        orch.emit_tasks_changed();
        orch.emit_teams_changed();
        Ok(Some(assistant_msg))
    }

    async fn execute_master_turn(
        &self,
        orch: &Arc<Orchestrator>,
        prepared: PreparedUserSend,
    ) -> Result<MasterMessage> {
        let _guard = orch.master_lock.lock().await;
        orch.master_cancel_requested.store(false, Ordering::SeqCst);
        let active_session_key = orch.active_master_session_key();
        orch.continuation.on_new_user_turn(&active_session_key);
        self.clear_session_switched_flag();
        self.clear_turn_touched_tasks();
        self.clear_turn_ui_cards();
        orch.callback_service.begin_turn_batch();
        self.emit_busy(true, "总控大管家正在调度...");

        let reply_res = master::run_master_turn(
            orch,
            &prepared.display_text,
            &prepared.resolved_attachments,
            false,
            prepared.resolved_playbook.as_ref(),
        )
        .await;
        let was_cancelled = orch.master_cancel_requested.swap(false, Ordering::SeqCst);

        // If the app is shutting down / restarting, NEVER persist a truncated, empty,
        // or bogus reply. Leaving the user's message cleanly unanswered allows seamless
        // idempotent retry after restart.
        if orch.shutting_down.load(Ordering::SeqCst) {
            self.clear_live_master_indicators();
            return Ok(prepared.user_msg);
        }

        let reply_ok = reply_res.is_ok();
        let reply_text = match reply_res {
            Ok(text) => text,
            Err(_) if was_cancelled => {
                let loc = i18n::normalize_locale(
                    &self
                        .db
                        .load_settings()
                        .map(|s| s.language)
                        .unwrap_or_default(),
                );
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
        let latest_context_usage = self.emit_context_usage();
        orch.callback_service.seal_turn_batch();
        orch.notify_callback_batches_changed();
        self.clear_live_master_indicators();
        orch.emit_tasks_changed();
        orch.emit_projects_changed();

        let session_switched = self.take_session_switched_flag();
        if session_switched {
            master::drop_warm_master(orch).await;
        }
        drop(_guard);

        if reply_ok
            && !was_cancelled
            && !session_switched
            && latest_context_usage.should_auto_compact
        {
            self.maybe_spawn_auto_compact(orch);
        }
        Ok(assistant_msg)
    }

    fn clear_live_master_indicators(&self) {
        self.emit_stream(MasterStreamEvent {
            active: false,
            role: "assistant".to_string(),
            text: String::new(),
        });
        self.emit_trace(MasterTraceEvent {
            active: false,
            steps: vec![],
        });
        self.emit_busy(false, "");
    }
}

fn build_master_send_fingerprint(content: &str, attachments: &[Attachment]) -> String {
    let mut ids: Vec<&str> = attachments
        .iter()
        .map(|a| a.id.trim())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    format!("{}||{}", content.trim(), ids.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::{HostBridge, NoopHostBridge};
    use serde_json::json;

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
        let reply = orch
            .send_master_user_message(
                String::new(),
                vec![],
                Some("status".to_string()),
                None,
                None,
                vec![],
            )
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

        let emitted = host.0.lock().unwrap().clone();
        assert!(emitted.iter().any(|e| e == "master-messages-updated"));
        assert!(emitted.iter().any(|e| e == "tasks-updated"));

        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_send_master_user_message_idempotent_dedup_and_runtime_backfill() {
        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-idempotent-master-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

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
}
