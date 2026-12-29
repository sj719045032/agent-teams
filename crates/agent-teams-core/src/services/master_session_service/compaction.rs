//! Master session lifecycle: auto-compaction, context reset, session restore, and manual compaction.

use super::MasterSessionService;
use crate::i18n;
use crate::logging;
use crate::master::{self, MasterContextUsage};
use crate::models::MasterMessage;
use crate::orchestrator::Orchestrator;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use uuid::Uuid;

impl MasterSessionService {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use std::sync::Mutex;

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
