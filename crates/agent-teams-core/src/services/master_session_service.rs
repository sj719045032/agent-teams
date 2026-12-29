//! Master console session & turn coordinator (`MasterSessionService`).
//!
//! Owns Master runtime state & context telemetry, turn-scoped touched tasks and UI card
//! deduplication/merging, in-flight idempotent message deduplication, zero-LLM `/status`
//! fast path, session archival/restoration, and manual/automatic context compaction.

use crate::attachments;
use crate::db::{Database, MasterUserMessageInsertOutcome};
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::master::{
    self, MasterBusyEvent, MasterContextUsage, MasterRuntimeState, MasterStreamEvent,
    MasterTraceEvent,
};
use crate::models::{Attachment, MasterMessage, Project, Task, TaskStatus, Team, TeamStatus};
use crate::orchestrator::Orchestrator;
use crate::worker::kill_process_group;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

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
        let teams = self.db.list_teams(50).unwrap_or_default();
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

    // ---------- Session Lifecycle: Auto-Compact, Reset, Restore, Manual Compact ----------

    /// Spawns a single non-overlapping background auto-compaction pass during the idle gap
    /// right after a Master turn finishes, serializing cleanly on `master_lock`.
    pub fn maybe_spawn_auto_compact(&self, orch: &Arc<Orchestrator>) {
        if self
            .master_auto_compacting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let runtime = orch.runtime.clone();
        let orch = Arc::clone(orch);
        let flag = Arc::clone(&self.master_auto_compacting);
        runtime.spawn(async move {
            struct AutoCompactGuard(Arc<AtomicBool>);
            impl Drop for AutoCompactGuard {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _flag_guard = AutoCompactGuard(flag);

            let guard = orch.master_lock.lock().await;
            let current = orch.master_session_service.compute_context_usage();
            if !current.should_auto_compact {
                drop(guard);
                return;
            }
            let res = orch
                .master_session_service
                .compact_context_locked(&orch, true)
                .await;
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
                            &format!(
                                "自动压缩后预热常驻总控失败（将在下次对话时按需拉起）: {}",
                                e
                            ),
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

    pub async fn reset_context(&self, orch: &Arc<Orchestrator>) -> Result<()> {
        let _guard = orch.master_lock.lock().await;
        let prev_session_key = orch.active_master_session_key();
        orch.continuation.reset_session(&prev_session_key);
        orch.emit_continuations_changed();
        let mut settings = self.db.load_settings()?;
        let prev_conv_id = settings.master_conversation_id.clone();
        let locale = i18n::normalize_locale(&settings.language);

        let recent_msgs = self.db.list_master_messages(100).unwrap_or_default();
        if !recent_msgs.is_empty() {
            let derived_title = derive_archived_session_title(&recent_msgs, locale);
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
        self.clear_context_usage();
        let _ = master::reset_warm_master(orch).await;
        self.emit_settings_changed();
        self.emit_master_messages_changed();
        Ok(())
    }

    /// Restores an archived Master session from the MCP orchestration plane without deadlocking
    /// on `master_lock` (the active Master turn already holds `master_lock`).
    pub fn restore_past_session_from_mcp(
        &self,
        orch: &Orchestrator,
        session_id: &str,
    ) -> Result<(crate::migrations::MasterSession, i64)> {
        let prev_session_key = orch.active_master_session_key();
        let mut settings = self.db.load_settings()?;
        let prev_conv_id = settings.master_conversation_id.clone();
        let locale = i18n::normalize_locale(&settings.language);

        let recent_msgs = self.db.list_master_messages(100).unwrap_or_default();
        let outgoing_title = derive_archived_session_title(&recent_msgs, locale);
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

        if prev_session_key != restored.id {
            orch.continuation.reset_session(&prev_session_key);
        }
        settings.master_conversation_id = restored.conversation_id.clone();
        self.db.save_settings(&settings)?;
        let _ = self.db.set_setting(master::MASTER_COMPACTED_SUMMARY_KEY, "");
        let _ = self.db.set_setting(master::MASTER_SESSION_BINDING_KEY, "");
        self.mark_session_switched();
        self.clear_context_usage();
        self.emit_settings_changed();
        self.emit_master_messages_changed();
        orch.emit_continuations_changed();
        Ok((restored, msg_count))
    }

    /// Direct UI command entry point to restore an archived Master session immediately.
    pub async fn restore_past_session(
        &self,
        orch: &Arc<Orchestrator>,
        session_id: &str,
    ) -> Result<(crate::migrations::MasterSession, i64)> {
        let _guard = orch.master_lock.lock().await;
        let res = self.restore_past_session_from_mcp(orch, session_id)?;
        self.clear_session_switched_flag();
        master::drop_warm_master(orch).await;
        Ok(res)
    }

    pub async fn compact_context(&self, orch: &Arc<Orchestrator>) -> Result<MasterMessage> {
        let _guard = orch.master_lock.lock().await;
        self.compact_context_locked(orch, false).await
    }

    async fn compact_context_locked(
        &self,
        orch: &Arc<Orchestrator>,
        is_auto: bool,
    ) -> Result<MasterMessage> {
        orch.master_cancel_requested.store(false, Ordering::SeqCst);

        let locale = i18n::normalize_locale(
            &self
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let pre_usage = self.compute_context_usage();
        let busy_text = match (is_auto, locale) {
            (true, i18n::Locale::ZhCn) => "正在自动优化总控会话上下文...",
            (true, i18n::Locale::EnUs) => "Auto-compacting Master context...",
            (false, i18n::Locale::ZhCn) => "正在压缩总控会话上下文...",
            (false, i18n::Locale::EnUs) => "Compacting Master context...",
        };
        self.emit_busy(true, busy_text);

        struct BusyResetGuard<'a>(&'a MasterSessionService);
        impl Drop for BusyResetGuard<'_> {
            fn drop(&mut self) {
                self.0.emit_busy(false, "");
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
            orch,
            uncompacted,
            prior_summary.as_deref(),
            locale,
            is_auto,
        )
        .await;

        let mut settings = self.db.load_settings()?;
        settings.master_conversation_id = None;
        self.db.save_settings(&settings)?;
        let _ = master::reset_warm_master(orch).await;

        self.db
            .set_setting(master::MASTER_COMPACTED_SUMMARY_KEY, &summary)?;

        let header = format_compaction_header(is_auto, locale, &pre_usage);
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
        self.clear_context_usage();
        self.emit_settings_changed();
        self.emit_master_messages_changed();

        Ok(divider_msg)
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

fn format_compaction_header(
    is_auto: bool,
    locale: i18n::Locale,
    pre_usage: &MasterContextUsage,
) -> String {
    match (is_auto, locale) {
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
    }
}

pub(crate) fn derive_archived_session_title(
    messages: &[MasterMessage],
    locale: i18n::Locale,
) -> String {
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
    ]
    .into_iter()
    .flatten()
    {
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
            obj.insert(
                "root".to_string(),
                serde_json::Value::String(roots.join(", ")),
            );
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
        .filter(|t| t.team_id.is_none() && t.status_enum() != Some(TaskStatus::Archived))
        .collect();
    let active_teams: Vec<&Team> = teams
        .iter()
        .filter(|t| t.status_enum() != Some(TeamStatus::Disbanded))
        .collect();

    let standalone_count = standalone.len();
    let active_teams_count = active_teams.len();

    let running_count = standalone
        .iter()
        .filter(|t| matches!(t.status_enum(), Some(TaskStatus::Running | TaskStatus::Queued)))
        .count();
    let waiting_count = standalone
        .iter()
        .filter(|t| t.status_enum() == Some(TaskStatus::WaitingInput))
        .count()
        .max(pending_approvals_count);
    let error_tasks: Vec<&Task> = standalone
        .iter()
        .copied()
        .filter(|t| t.status_enum() == Some(TaskStatus::Error))
        .collect();
    let error_count = error_tasks.len();
    let done_count = standalone
        .iter()
        .filter(|t| t.status_enum() == Some(TaskStatus::Done))
        .count();
    let completed_teams_count = active_teams
        .iter()
        .filter(|t| t.status_enum() == Some(TeamStatus::Completed))
        .count();

    let summary = format_status_summary(
        locale,
        projects_count,
        standalone_count,
        active_teams_count,
        running_count,
        waiting_count,
        error_count,
        done_count,
    );
    let actions = build_status_next_actions(
        locale,
        projects_count,
        done_count,
        completed_teams_count,
        error_tasks.first().copied(),
    );

    crate::directives::ExtractedMasterDirectives {
        clean_text: summary,
        ui_cards: vec![serde_json::json!({ "type": "tasks", "filter": "active" })],
        next_actions: actions,
    }
}

#[allow(clippy::too_many_arguments)]
fn format_status_summary(
    locale: i18n::Locale,
    projects_count: usize,
    standalone_count: usize,
    active_teams_count: usize,
    running_count: usize,
    waiting_count: usize,
    error_count: usize,
    done_count: usize,
) -> String {
    match locale {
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
    }
}

fn build_status_next_actions(
    locale: i18n::Locale,
    projects_count: usize,
    done_count: usize,
    completed_teams_count: usize,
    first_error_task: Option<&Task>,
) -> Vec<crate::directives::NextActionChip> {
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
            if let Some(err_task) = first_error_task {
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
            if let Some(err_task) = first_error_task {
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
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoopHostBridge;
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
        let make_t = |id: &str, status: TaskStatus, team_id: Option<&str>| Task {
            id: id.to_string(),
            project_id: proj_uuid.to_string(),
            project_name: "alpha".to_string(),
            title: format!("任务{}", id),
            prompt: String::new(),
            status: status.as_str().to_string(),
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
            make_t(task_uuid, TaskStatus::Running, None),
            make_t("t-err", TaskStatus::Error, None),
            make_t("t-done", TaskStatus::Done, None),
            make_t("t-team-member", TaskStatus::Running, Some(team_uuid)),
        ];
        let teams = vec![
            Team {
                id: team_uuid.to_string(),
                title: "写审小队".to_string(),
                goal: String::new(),
                status: TeamStatus::Active.as_str().to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 1,
                created_at: 1,
                updated_at: 1,
            },
            Team {
                id: "t-disbanded".to_string(),
                title: "旧小队".to_string(),
                goal: String::new(),
                status: TeamStatus::Disbanded.as_str().to_string(),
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

        let en = build_fast_status_reply(i18n::Locale::EnUs, &projects, &tasks, &teams, 0);
        assert!(en.clean_text.contains("1 project"));
        assert!(en.clean_text.contains("3 standalone tasks"));
        assert!(en.clean_text.contains("1 active team"));
        assert_eq!(en.ui_cards, vec![json!({"type": "tasks", "filter": "active"})]);
        assert!(!en.next_actions.is_empty());
    }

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

        let persisted = db.list_master_messages(20).unwrap();
        assert_eq!(persisted.len(), 3);
        assert_eq!(persisted[2].id, divider.id);

        let settings = db.load_settings().unwrap();
        assert!(settings.master_conversation_id.is_none());
        let saved_summary = db
            .get_setting(master::MASTER_COMPACTED_SUMMARY_KEY)
            .unwrap()
            .unwrap_or_default();
        assert!(!saved_summary.is_empty());
        assert!(!saved_summary.contains("<COMPACTED_SESSION_SUMMARY>"));

        let events = host.0.lock().unwrap().clone();
        assert!(events
            .iter()
            .any(|(e, p)| e == "master-busy" && p["busy"] == true));
        assert!(events
            .iter()
            .any(|(e, p)| e == "master-busy" && p["busy"] == false));
        assert!(events.iter().any(|(e, _)| e == "settings-updated"));
        assert!(events.iter().any(|(e, _)| e == "master-messages-updated"));

        let err = orch.compact_master_context().await.unwrap_err();
        assert!(err.to_string().contains("没有需要压缩"));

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

    #[tokio::test]
    async fn test_auto_compaction_triggers_from_real_context_usage_and_resets_telemetry() {
        #[derive(Default)]
        struct CaptureHost(Mutex<Vec<(String, serde_json::Value)>>);
        impl HostBridge for CaptureHost {
            fn emit_event(&self, event: &str, payload: serde_json::Value) {
                self.0.lock().unwrap().push((event.to_string(), payload));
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
        db.set_setting("master_conversation_id", "conv-heavy-1")
            .unwrap();

        orch.record_master_turn_usage(Some(140_000), Some(200_000));
        let rt_before = orch.get_master_runtime_state();
        assert!(rt_before.context_usage.is_exact);
        assert_eq!(rt_before.context_usage.used_tokens, Some(140_000));
        assert_eq!(rt_before.context_usage.context_window, Some(200_000));
        assert!(rt_before.context_usage.should_auto_compact);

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
