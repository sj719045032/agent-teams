//! Master session lifecycle, archival, restoration, and keyword recall on `Database`.

use super::Database;
use crate::migrations::{self, MasterSession};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecalledMasterMessageSnippet {
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecalledMasterSession {
    pub session_id: String,
    pub title: String,
    pub summary: String,
    pub message_count: i64,
    pub archived_at: i64,
    pub matched_snippets: Vec<RecalledMasterMessageSnippet>,
}

fn truncate_snippet(raw: &str, max_chars: usize) -> String {
    let cleaned = raw.trim();
    if cleaned.chars().count() <= max_chars {
        return cleaned.to_string();
    }
    let prefix: String = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", prefix)
}

impl Database {
    pub fn list_master_sessions(&self, include_archived: bool) -> Result<Vec<MasterSession>> {
        let conn = self.lock_conn();
        migrations::list_master_sessions(&conn, include_archived)
    }

    pub fn create_master_session(
        &self,
        title: &str,
        conversation_id: Option<&str>,
    ) -> Result<MasterSession> {
        let conn = self.lock_conn();
        migrations::create_master_session(&conn, title, conversation_id)
    }

    pub fn get_master_session(&self, id: &str) -> Result<Option<MasterSession>> {
        let conn = self.lock_conn();
        migrations::get_master_session(&conn, id)
    }

    pub fn assign_unscoped_messages_to_session(&self, session_id: &str) -> Result<usize> {
        let conn = self.lock_conn();
        migrations::assign_unscoped_messages_to_session(&conn, session_id)
    }

    pub fn update_master_session_conversation_id(
        &self,
        session_id: &str,
        conversation_id: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE master_sessions SET conversation_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![conversation_id, now, session_id],
        )?;
        Ok(())
    }

    /// Archives the current active Master session (with an auto-derived title and distilled
    /// summary) WITHOUT deleting its messages, and atomically switches `active_master_session_id`
    /// to a brand-new empty session so the UI canvas clears cleanly while history remains
    /// recallable on demand.
    ///
    /// Returns `Ok(None)` when the active session has zero messages (idempotent no-op).
    pub fn archive_active_master_session(
        &self,
        title: &str,
        summary: &str,
        conversation_id: Option<&str>,
    ) -> Result<Option<MasterSession>> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();

        let active_sid: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let msg_count: i64 = if let Some(ref sid) = active_sid {
            conn.query_row(
                "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
                params![sid],
                |r| r.get(0),
            )?
        } else {
            conn.query_row(
                "SELECT COUNT(*) FROM master_messages WHERE session_id IS NULL OR TRIM(session_id) = ''",
                [],
                |r| r.get(0),
            )?
        };

        if msg_count == 0 {
            return Ok(None);
        }

        let clean_title = title.trim();
        let effective_title = if clean_title.is_empty() {
            "历史会话"
        } else {
            clean_title
        };
        let clean_summary = summary.trim();

        let archived_session_id = if let Some(ref sid) = active_sid {
            if migrations::get_master_session(&conn, sid)?.is_some() {
                conn.execute(
                    "UPDATE master_sessions
                     SET title = ?1, summary = ?2, conversation_id = COALESCE(?3, conversation_id), archived = 1, updated_at = ?4
                     WHERE id = ?5",
                    params![effective_title, clean_summary, conversation_id, now, sid],
                )?;
                sid.clone()
            } else {
                let created =
                    migrations::create_master_session(&conn, effective_title, conversation_id)?;
                conn.execute(
                    "UPDATE master_messages SET session_id = ?1 WHERE session_id = ?2 OR session_id IS NULL",
                    params![created.id, sid],
                )?;
                conn.execute(
                    "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                    params![clean_summary, now, created.id],
                )?;
                created.id
            }
        } else {
            let created =
                migrations::create_master_session(&conn, effective_title, conversation_id)?;
            migrations::assign_unscoped_messages_to_session(&conn, &created.id)?;
            conn.execute(
                "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                params![clean_summary, now, created.id],
            )?;
            created.id
        };

        // Create a fresh active session and point `active_master_session_id` to it
        let next_active = migrations::create_master_session(&conn, "当前会话", None)?;
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('active_master_session_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![next_active.id],
        )?;

        migrations::get_master_session(&conn, &archived_session_id)
    }

    /// Restores a previously archived Master session back onto the active single-canvas UI
    /// without losing the outgoing session's messages (archives the outgoing session if non-empty).
    /// Supports exact session ID or unique prefix (>= 6 chars).
    pub fn restore_archived_master_session(
        &self,
        session_id: &str,
        outgoing_title: &str,
        outgoing_summary: &str,
        outgoing_conversation_id: Option<&str>,
    ) -> Result<(MasterSession, i64)> {
        let trimmed = session_id.trim();
        if trimmed.is_empty() {
            return Err(anyhow::anyhow!("请提供要恢复的历史会话 ID"));
        }

        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();

        // Resolve exact session ID or unique prefix (>= 6 chars)
        let target_session = if let Some(exact) = migrations::get_master_session(&conn, trimmed)? {
            exact
        } else if trimmed.len() >= 6 {
            let mut stmt = conn.prepare(
                "SELECT id, title, summary, conversation_id, archived, created_at, updated_at
                 FROM master_sessions
                 WHERE id LIKE ?1
                 ORDER BY updated_at DESC
                 LIMIT 5",
            )?;
            let prefix_pat = format!("{}%", trimmed);
            let matches: Vec<MasterSession> = stmt
                .query_map(params![prefix_pat], |row| {
                    Ok(MasterSession {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        summary: row.get(2)?,
                        conversation_id: row.get(3)?,
                        archived: row.get::<_, i64>(4)? != 0,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            match matches.len() {
                0 => return Err(anyhow::anyhow!("找不到历史会话: {}", trimmed)),
                1 => matches.into_iter().next().unwrap(),
                _ => {
                    return Err(anyhow::anyhow!(
                        "历史会话 ID 前缀 '{}' 匹配多条记录，请使用完整 ID",
                        trimmed
                    ))
                }
            }
        } else {
            return Err(anyhow::anyhow!("找不到历史会话: {}", trimmed));
        };

        let active_sid: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // Archive the outgoing active session if it differs from target and has messages
        if active_sid.as_deref() != Some(target_session.id.as_str()) {
            let out_msg_count: i64 = if let Some(ref sid) = active_sid {
                conn.query_row(
                    "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
                    params![sid],
                    |r| r.get(0),
                )?
            } else {
                conn.query_row(
                    "SELECT COUNT(*) FROM master_messages WHERE session_id IS NULL OR TRIM(session_id) = ''",
                    [],
                    |r| r.get(0),
                )?
            };

            if out_msg_count > 0 {
                let clean_title = outgoing_title.trim();
                let effective_title = if clean_title.is_empty() {
                    "历史会话"
                } else {
                    clean_title
                };
                let clean_summary = outgoing_summary.trim();
                if let Some(ref sid) = active_sid {
                    if migrations::get_master_session(&conn, sid)?.is_some() {
                        conn.execute(
                            "UPDATE master_sessions
                             SET title = ?1, summary = ?2, conversation_id = COALESCE(?3, conversation_id), archived = 1, updated_at = ?4
                             WHERE id = ?5",
                            params![
                                effective_title,
                                clean_summary,
                                outgoing_conversation_id,
                                now,
                                sid
                            ],
                        )?;
                    } else {
                        let created = migrations::create_master_session(
                            &conn,
                            effective_title,
                            outgoing_conversation_id,
                        )?;
                        conn.execute(
                            "UPDATE master_messages SET session_id = ?1 WHERE session_id = ?2 OR session_id IS NULL",
                            params![created.id, sid],
                        )?;
                        conn.execute(
                            "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                            params![clean_summary, now, created.id],
                        )?;
                    }
                } else {
                    let created = migrations::create_master_session(
                        &conn,
                        effective_title,
                        outgoing_conversation_id,
                    )?;
                    migrations::assign_unscoped_messages_to_session(&conn, &created.id)?;
                    conn.execute(
                        "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                        params![clean_summary, now, created.id],
                    )?;
                }
            }
        }

        // Unarchive & activate target session
        conn.execute(
            "UPDATE master_sessions SET archived = 0, updated_at = ?1 WHERE id = ?2",
            params![now, target_session.id],
        )?;
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('active_master_session_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![target_session.id],
        )?;

        let msg_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
            params![target_session.id],
            |r| r.get(0),
        )?;
        let restored = migrations::get_master_session(&conn, &target_session.id)?
            .ok_or_else(|| anyhow::anyhow!("恢复会话后读取失败: {}", target_session.id))?;
        Ok((restored, msg_count))
    }

    /// Recalls archived Master sessions on demand by optional keyword query (supports
    /// space-separated multi-term case-insensitive search across title, summary, and
    /// archived message content). When `query` is omitted/empty, returns the most recently
    /// archived sessions with their distilled summaries.
    pub fn recall_archived_master_sessions(
        &self,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RecalledMasterSession>> {
        let cap = limit.clamp(1, 10);
        let terms: Vec<String> = query
            .unwrap_or("")
            .split_whitespace()
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .take(8)
            .collect();

        let conn = self.lock_conn();
        let active_sid: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut stmt = conn.prepare(
            "SELECT id, title, summary, updated_at
             FROM master_sessions
             WHERE archived = 1
             ORDER BY updated_at DESC, id ASC
             LIMIT 60",
        )?;
        let raw_sessions: Vec<(String, String, String, i64)> = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut scored: Vec<(usize, i64, RecalledMasterSession)> = Vec::new();

        for (sid, title, summary, archived_at) in raw_sessions {
            if active_sid.as_deref() == Some(sid.as_str()) {
                continue;
            }
            let message_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
                params![sid],
                |r| r.get(0),
            )?;
            if message_count == 0 && summary.trim().is_empty() {
                continue;
            }

            let mut msg_stmt = conn.prepare(
                "SELECT role, content, created_at
                 FROM master_messages
                 WHERE session_id = ?1
                 ORDER BY created_at ASC, rowid ASC
                 LIMIT 200",
            )?;
            let msgs: Vec<(String, String, i64)> = msg_stmt
                .query_map(params![sid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;

            if terms.is_empty() {
                // Recent overview mode: attach up to 2 concise user/assistant highlights
                let snippets: Vec<RecalledMasterMessageSnippet> = msgs
                    .iter()
                    .rev()
                    .filter(|(role, content, _)| {
                        role != "system_event" && !content.trim().is_empty()
                    })
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .map(|(role, content, ts)| RecalledMasterMessageSnippet {
                        role: role.clone(),
                        content: truncate_snippet(content, 240),
                        created_at: *ts,
                    })
                    .collect();

                scored.push((
                    1,
                    archived_at,
                    RecalledMasterSession {
                        session_id: sid,
                        title,
                        summary: truncate_snippet(&summary, 600),
                        message_count,
                        archived_at,
                        matched_snippets: snippets,
                    },
                ));
                continue;
            }

            let title_lower = title.to_ascii_lowercase();
            let summary_lower = summary.to_ascii_lowercase();
            let mut session_score = 0usize;
            for term in &terms {
                if title_lower.contains(term) {
                    session_score += 4;
                }
                if summary_lower.contains(term) {
                    session_score += 2;
                }
            }

            let mut matched_msgs: Vec<(usize, RecalledMasterMessageSnippet)> = Vec::new();
            for (role, content, ts) in &msgs {
                let c_lower = content.to_ascii_lowercase();
                let mut hits = 0usize;
                for term in &terms {
                    if c_lower.contains(term) {
                        hits += 1;
                    }
                }
                if hits > 0 {
                    session_score += hits;
                    matched_msgs.push((
                        hits,
                        RecalledMasterMessageSnippet {
                            role: role.clone(),
                            content: truncate_snippet(content, 360),
                            created_at: *ts,
                        },
                    ));
                }
            }

            if session_score == 0 {
                continue;
            }

            // Keep up to 4 most relevant (then most recent) snippets in chronological order
            matched_msgs.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.created_at.cmp(&a.1.created_at))
            });
            let mut top_snippets: Vec<RecalledMasterMessageSnippet> = matched_msgs
                .into_iter()
                .take(4)
                .map(|(_, s)| s)
                .collect();
            top_snippets.sort_by_key(|s| s.created_at);

            scored.push((
                session_score,
                archived_at,
                RecalledMasterSession {
                    session_id: sid,
                    title,
                    summary: truncate_snippet(&summary, 600),
                    message_count,
                    archived_at,
                    matched_snippets: top_snippets,
                },
            ));
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        Ok(scored.into_iter().take(cap).map(|(_, _, s)| s).collect())
    }
}
