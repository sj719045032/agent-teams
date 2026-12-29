//! Master conversation message persistence, idempotency, and deduplication on `Database`.

use super::Database;
use crate::models::{Attachment, MasterMessage};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

/// Result of attempting to persist a Master user message with idempotency & dedup guards.
#[derive(Debug, Clone)]
pub enum MasterUserMessageInsertOutcome {
    /// Inserted a brand-new user message row.
    Inserted(MasterMessage),
    /// An identical `client_message_id` was already persisted; returns the existing assistant
    /// reply (if present) or existing user message so callers skip duplicate execution.
    DuplicateByClientId(MasterMessage),
    /// Identical content & attachments were already sent within the dedup window (or while
    /// Master is currently busy processing the same message); returns the existing message.
    DuplicateRecent(MasterMessage),
    /// Master is idle and the trailing message in the active session is already an unanswered
    /// `user` message with identical content & attachments (e.g. interrupted by a dev restart);
    /// reuses that user row without inserting a duplicate so the caller can execute the turn.
    ReusedPendingUser(MasterMessage),
}

fn normalized_attachment_id_list(attachments: &[Attachment]) -> Vec<String> {
    let mut ids: Vec<String> = attachments
        .iter()
        .map(|a| a.id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn master_user_payload_matches(existing: &MasterMessage, content: &str, att_ids: &[String]) -> bool {
    existing.role == "user"
        && existing.content.trim() == content.trim()
        && normalized_attachment_id_list(&existing.attachments) == att_ids
}

impl Database {
    fn map_master_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MasterMessage> {
        let related_raw: String = row.get(3)?;
        let related: Vec<String> = serde_json::from_str(&related_raw).unwrap_or_default();
        let att_raw: String = row.get(4).unwrap_or_else(|_| "[]".to_string());
        let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
        let cards_raw: String = row.get(5).unwrap_or_else(|_| "[]".to_string());
        let ui_cards: Vec<serde_json::Value> = serde_json::from_str(&cards_raw).unwrap_or_default();
        let actions_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
        let next_actions: Vec<crate::directives::NextActionChip> =
            serde_json::from_str(&actions_raw).unwrap_or_default();
        Ok(MasterMessage {
            id: row.get(0)?,
            role: row.get(1)?,
            content: row.get(2)?,
            related_task_ids: related,
            attachments,
            ui_cards,
            next_actions,
            quoted_message_id: row.get(7)?,
            created_at: row.get(8)?,
        })
    }

    pub fn append_master_message(&self, msg: &MasterMessage) -> Result<()> {
        let active_session_id = self.get_setting("active_master_session_id")?;
        let conn = self.lock_conn();
        let related_json = serde_json::to_string(&msg.related_task_ids)?;
        let att_json = serde_json::to_string(&msg.attachments)?;
        let cards_json = serde_json::to_string(&msg.ui_cards)?;
        let actions_json = serde_json::to_string(&msg.next_actions)?;
        let quoted_id = msg
            .quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, session_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                msg.id,
                msg.role,
                msg.content,
                related_json,
                att_json,
                cards_json,
                actions_json,
                quoted_id,
                active_session_id,
                msg.created_at
            ],
        )?;
        Ok(())
    }

    /// Atomically persists a `user` Master message with:
    /// 1. Hard `client_message_id` idempotency (returns existing assistant reply or user message).
    /// 2. Trailing unanswered duplicate user message handling:
    ///    - If `master_is_busy`, returns `DuplicateRecent` without inserting or re-running.
    ///    - If idle (e.g. after a dev restart interrupted the previous turn), returns
    ///      `ReusedPendingUser` without inserting a second identical user bubble.
    /// 3. Short-window double-submit protection against an already-answered identical turn
    ///    within `recent_dedup_window_ms`.
    pub fn append_master_user_message_idempotent(
        &self,
        msg: &MasterMessage,
        client_message_id: Option<&str>,
        master_is_busy: bool,
        recent_dedup_window_ms: i64,
    ) -> Result<MasterUserMessageInsertOutcome> {
        let conn = self.lock_conn();
        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let active_sid_clean = active_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let clean_client_id = client_message_id
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // 1. Exact client_message_id idempotency check
        if let Some(cid) = clean_client_id {
            let existing_opt: Option<(i64, Option<String>, MasterMessage)> = conn
                .query_row(
                    "SELECT rowid, session_id, id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                     FROM master_messages
                     WHERE client_message_id = ?1
                     LIMIT 1",
                    params![cid],
                    |row| {
                        let related_raw: String = row.get(5)?;
                        let related: Vec<String> =
                            serde_json::from_str(&related_raw).unwrap_or_default();
                        let att_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
                        let attachments: Vec<Attachment> =
                            serde_json::from_str(&att_raw).unwrap_or_default();
                        let cards_raw: String = row.get(7).unwrap_or_else(|_| "[]".to_string());
                        let ui_cards: Vec<serde_json::Value> =
                            serde_json::from_str(&cards_raw).unwrap_or_default();
                        let actions_raw: String = row.get(8).unwrap_or_else(|_| "[]".to_string());
                        let next_actions: Vec<crate::directives::NextActionChip> =
                            serde_json::from_str(&actions_raw).unwrap_or_default();
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            MasterMessage {
                                id: row.get(2)?,
                                role: row.get(3)?,
                                content: row.get(4)?,
                                related_task_ids: related,
                                attachments,
                                ui_cards,
                                next_actions,
                                quoted_message_id: row.get(9)?,
                                created_at: row.get(10)?,
                            },
                        ))
                    },
                )
                .optional()?;

            if let Some((user_rowid, user_sid, existing_user)) = existing_opt {
                let next_msg: Option<MasterMessage> = if let Some(sid) =
                    user_sid.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    conn.query_row(
                        "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                         FROM master_messages
                         WHERE session_id = ?1 AND rowid > ?2
                         ORDER BY rowid ASC
                         LIMIT 1",
                        params![sid, user_rowid],
                        Self::map_master_message_row,
                    )
                    .optional()?
                } else {
                    conn.query_row(
                        "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                         FROM master_messages
                         WHERE session_id IS NULL AND rowid > ?1
                         ORDER BY rowid ASC
                         LIMIT 1",
                        params![user_rowid],
                        Self::map_master_message_row,
                    )
                    .optional()?
                };

                if let Some(reply) = next_msg.filter(|m| m.role == "assistant") {
                    return Ok(MasterUserMessageInsertOutcome::DuplicateByClientId(reply));
                }
                return Ok(MasterUserMessageInsertOutcome::DuplicateByClientId(
                    existing_user,
                ));
            }
        }

        // 2. Inspect latest 2 messages in active session for content/attachment dedup
        let target_att_ids = normalized_attachment_id_list(&msg.attachments);
        let recent_msgs: Vec<MasterMessage> = if let Some(sid) = active_sid_clean {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 WHERE session_id = ?1
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 2",
            )?;
            let rows = stmt.query_map(params![sid], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 2",
            )?;
            let rows = stmt.query_map([], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        if let Some(latest) = recent_msgs.first() {
            // Case 2A: trailing unanswered identical user message
            if master_user_payload_matches(latest, &msg.content, &target_att_ids) {
                if master_is_busy {
                    return Ok(MasterUserMessageInsertOutcome::DuplicateRecent(
                        latest.clone(),
                    ));
                }
                if let Some(cid) = clean_client_id {
                    let _ = conn.execute(
                        "UPDATE master_messages
                         SET client_message_id = ?1
                         WHERE id = ?2 AND (client_message_id IS NULL OR TRIM(client_message_id) = '')",
                        params![cid, latest.id],
                    );
                }
                return Ok(MasterUserMessageInsertOutcome::ReusedPendingUser(
                    latest.clone(),
                ));
            }

            // Case 2B: just-answered identical turn within short double-submit window
            if latest.role == "assistant" {
                if let Some(prev) = recent_msgs.get(1) {
                    if master_user_payload_matches(prev, &msg.content, &target_att_ids)
                        && (msg.created_at - prev.created_at).abs() <= recent_dedup_window_ms
                    {
                        return Ok(MasterUserMessageInsertOutcome::DuplicateRecent(
                            latest.clone(),
                        ));
                    }
                }
            }
        }

        // 3. Insert fresh user message
        let related_json = serde_json::to_string(&msg.related_task_ids)?;
        let att_json = serde_json::to_string(&msg.attachments)?;
        let cards_json = serde_json::to_string(&msg.ui_cards)?;
        let actions_json = serde_json::to_string(&msg.next_actions)?;
        let quoted_id = msg
            .quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, session_id, client_message_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                msg.id,
                msg.role,
                msg.content,
                related_json,
                att_json,
                cards_json,
                actions_json,
                quoted_id,
                active_session_id,
                clean_client_id,
                msg.created_at
            ],
        )?;
        Ok(MasterUserMessageInsertOutcome::Inserted(msg.clone()))
    }

    pub fn find_latest_matching_master_user_message(
        &self,
        content: &str,
        attachments: &[Attachment],
        client_message_id: Option<&str>,
    ) -> Result<Option<MasterMessage>> {
        let conn = self.lock_conn();
        if let Some(cid) = client_message_id.map(str::trim).filter(|s| !s.is_empty()) {
            let found = conn
                .query_row(
                    "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                     FROM master_messages
                     WHERE client_message_id = ?1
                     LIMIT 1",
                    params![cid],
                    Self::map_master_message_row,
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }

        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let active_sid_clean = active_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let target_att_ids = normalized_attachment_id_list(attachments);

        let recent: Vec<MasterMessage> = if let Some(sid) = active_sid_clean {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 WHERE session_id = ?1 AND role = 'user'
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 5",
            )?;
            let rows = stmt.query_map(params![sid], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 WHERE role = 'user'
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 5",
            )?;
            let rows = stmt.query_map([], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        Ok(recent
            .into_iter()
            .find(|m| master_user_payload_matches(m, content, &target_att_ids)))
    }

    /// Updates the latest message in place if it is already a `system_event` covering the same
    /// task(s), avoiding stacked duplicate background reports when a task is retried repeatedly.
    /// Executes atomically under a single DB lock.
    /// Returns `Ok(true)` when updated in place, `Ok(false)` when appended as a new message.
    pub fn upsert_or_append_system_event(&self, msg: &MasterMessage) -> Result<bool> {
        let conn = self.lock_conn();
        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let active_sid_clean = active_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if msg.role == "system_event" && !msg.related_task_ids.is_empty() {
            let latest_opt: Option<(String, String, String)> = if let Some(sid) = active_sid_clean {
                conn.query_row(
                    "SELECT id, role, related_task_ids
                     FROM master_messages
                     WHERE session_id = ?1
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 1",
                    params![sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            } else {
                conn.query_row(
                    "SELECT id, role, related_task_ids
                     FROM master_messages
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            };

            if let Some((latest_id, latest_role, related_raw)) = latest_opt {
                let latest_related: Vec<String> =
                    serde_json::from_str(&related_raw).unwrap_or_default();
                let all_covered = latest_role == "system_event"
                    && msg
                        .related_task_ids
                        .iter()
                        .all(|id| latest_related.contains(id));
                if all_covered {
                    let cards_json = serde_json::to_string(&msg.ui_cards)?;
                    let actions_json = serde_json::to_string(&msg.next_actions)?;
                    conn.execute(
                        "UPDATE master_messages
                         SET content = ?1, ui_cards_json = ?2, next_actions_json = ?3, created_at = ?4
                         WHERE id = ?5",
                        params![msg.content, cards_json, actions_json, msg.created_at, latest_id],
                    )?;
                    return Ok(true);
                }
            }
        }

        let related_json = serde_json::to_string(&msg.related_task_ids)?;
        let att_json = serde_json::to_string(&msg.attachments)?;
        let cards_json = serde_json::to_string(&msg.ui_cards)?;
        let actions_json = serde_json::to_string(&msg.next_actions)?;
        let quoted_id = msg
            .quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, session_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                msg.id,
                msg.role,
                msg.content,
                related_json,
                att_json,
                cards_json,
                actions_json,
                quoted_id,
                active_session_id,
                msg.created_at
            ],
        )?;
        Ok(false)
    }

    pub fn list_master_messages(&self, limit: i64) -> Result<Vec<MasterMessage>> {
        let conn = self.lock_conn();
        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(sid) = active_session_id.filter(|s| !s.trim().is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM (
                   SELECT rowid AS _rid, id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                   FROM master_messages
                   WHERE session_id = ?1
                   ORDER BY created_at DESC, rowid DESC
                   LIMIT ?2
                 )
                 ORDER BY created_at ASC, _rid ASC",
            )?;
            let rows = stmt.query_map(params![sid, limit], Self::map_master_message_row)?;
            return Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?);
        }

        let mut stmt = conn.prepare(
            "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
             FROM (
               SELECT rowid AS _rid, id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
               FROM master_messages
               ORDER BY created_at DESC, rowid DESC
               LIMIT ?1
             )
             ORDER BY created_at ASC, _rid ASC",
        )?;
        let rows = stmt.query_map(params![limit], Self::map_master_message_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn clear_master_messages(&self) -> Result<()> {
        let active_session_id = self.get_setting("active_master_session_id")?;
        let conn = self.lock_conn();
        if let Some(sid) = active_session_id.filter(|s| !s.trim().is_empty()) {
            conn.execute(
                "DELETE FROM master_messages WHERE session_id = ?1",
                params![sid],
            )?;
        } else {
            conn.execute("DELETE FROM master_messages", [])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_upsert_or_append_system_event_deduplicates_consecutive_reports() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-sysevt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("test.db")).unwrap();

        let make_msg =
            |id: &str, role: &str, content: &str, task_ids: Vec<&str>, ts: i64| MasterMessage {
                id: id.to_string(),
                role: role.to_string(),
                content: content.to_string(),
                related_task_ids: task_ids.into_iter().map(String::from).collect(),
                attachments: vec![],
                ui_cards: vec![],
                next_actions: vec![],
                quoted_message_id: None,
                created_at: ts,
            };

        // 1st report appends
        assert!(!db
            .upsert_or_append_system_event(&make_msg(
                "m1",
                "system_event",
                "First err",
                vec!["t1"],
                100
            ))
            .unwrap());
        // 2nd consecutive report for same task updates in place instead of duplicating!
        assert!(db
            .upsert_or_append_system_event(&make_msg(
                "m2",
                "system_event",
                "Retry done",
                vec!["t1"],
                200
            ))
            .unwrap());
        let msgs = db.list_master_messages(10).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].id, "m1");
        assert_eq!(msgs[0].content, "Retry done");

        // Intervening user message breaks consecutive streak -> next system_event appends
        db.append_master_message(&make_msg("u1", "user", "hi", vec![], 300))
            .unwrap();
        assert!(!db
            .upsert_or_append_system_event(&make_msg(
                "m3",
                "system_event",
                "New update",
                vec!["t1"],
                400
            ))
            .unwrap());
        assert_eq!(db.list_master_messages(10).unwrap().len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_append_master_user_message_idempotent_dedup_and_restart_reuse() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-db-idempotent-{}",
            uuid::Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        let mk = |id: &str, role: &str, content: &str, ts: i64| MasterMessage {
            id: id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: ts,
        };

        // 1. Fresh insert succeeds
        let res1 = db
            .append_master_user_message_idempotent(
                &mk("u1", "user", "检查当前状态", 10_000),
                Some("cmid-1"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res1, MasterUserMessageInsertOutcome::Inserted(m) if m.id == "u1"));

        // 2. Duplicate while Master is busy (even with a different client_message_id) -> DuplicateRecent
        let res2 = db
            .append_master_user_message_idempotent(
                &mk("u2", "user", "检查当前状态", 10_500),
                Some("cmid-2"),
                true,
                5_000,
            )
            .unwrap();
        assert!(matches!(res2, MasterUserMessageInsertOutcome::DuplicateRecent(m) if m.id == "u1"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 1);

        // 3. Simulated dev restart: Master is idle, trailing user message has no reply -> ReusedPendingUser
        let res3 = db
            .append_master_user_message_idempotent(
                &mk("u3", "user", "检查当前状态", 25_000),
                Some("cmid-3"),
                false,
                5_000,
            )
            .unwrap();
        assert!(
            matches!(res3, MasterUserMessageInsertOutcome::ReusedPendingUser(m) if m.id == "u1")
        );
        assert_eq!(db.list_master_messages(10).unwrap().len(), 1);

        // 4. Assistant reply lands
        db.append_master_message(&mk("a1", "assistant", "当前工作台空闲。", 25_100))
            .unwrap();

        // 5. Retry with exact same client_message_id returns existing assistant reply idempotently
        let res4 = db
            .append_master_user_message_idempotent(
                &mk("u4", "user", "检查当前状态", 99_000),
                Some("cmid-1"),
                false,
                5_000,
            )
            .unwrap();
        assert!(
            matches!(res4, MasterUserMessageInsertOutcome::DuplicateByClientId(m) if m.id == "a1")
        );
        assert_eq!(db.list_master_messages(10).unwrap().len(), 2);

        // 6. Fast double-submit with different client_message_id within dedup window -> DuplicateRecent(a1)
        let res5 = db
            .append_master_user_message_idempotent(
                &mk("u5", "user", "检查当前状态", 12_000),
                Some("cmid-5"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res5, MasterUserMessageInsertOutcome::DuplicateRecent(m) if m.id == "a1"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 2);

        // 7. Intentional resend after dedup window with new client_message_id inserts cleanly
        let res6 = db
            .append_master_user_message_idempotent(
                &mk("u6", "user", "检查当前状态", 30_000),
                Some("cmid-6"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res6, MasterUserMessageInsertOutcome::Inserted(m) if m.id == "u6"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
