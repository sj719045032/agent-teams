//! Team lifecycle and team collaboration board message persistence on `Database`.

use super::worktree_cleanups::enqueue_worktree_cleanup_jobs_in_tx;
use super::Database;
use crate::models::{
    Attachment, PendingWorktreeCleanupJob, Task, TaskStatus, Team, TeamConclusionSource,
    TeamDetail, TeamMessage, TeamStatus,
};
use anyhow::{anyhow, Result};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('%');
    for ch in raw.to_ascii_lowercase().chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('%');
    out
}

fn normalize_search_query(search: Option<&str>) -> Option<String> {
    search
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(escape_like_pattern)
}

impl Database {
    fn map_team_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Team> {
        let conclusion_source_raw: String = row.get(9).unwrap_or_default();
        Ok(Team {
            id: row.get(0)?,
            title: row.get(1)?,
            goal: row.get(2)?,
            status: row.get(3)?,
            max_handoff_rounds: row.get(4)?,
            handoff_rounds_used: row.get(5)?,
            created_at: row.get(6)?,
            updated_at: row.get(7)?,
            conclusion_markdown: row.get(8).unwrap_or_default(),
            conclusion_source: TeamConclusionSource::parse(&conclusion_source_raw),
            conclusion_author: row.get(10).unwrap_or_default(),
            conclusion_updated_at: row.get(11).unwrap_or(None),
        })
    }

    pub fn insert_team(&self, team: &Team) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO teams (
                id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at,
                conclusion_markdown, conclusion_source, conclusion_author, conclusion_updated_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                team.id,
                team.title,
                team.goal,
                team.status,
                team.max_handoff_rounds,
                team.handoff_rounds_used,
                team.created_at,
                team.updated_at,
                team.conclusion_markdown,
                team.conclusion_source.as_str(),
                team.conclusion_author,
                team.conclusion_updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_team_conclusion(
        &self,
        team_id: &str,
        conclusion_markdown: &str,
        source: TeamConclusionSource,
        author: &str,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams
             SET conclusion_markdown = ?1,
                 conclusion_source = ?2,
                 conclusion_author = ?3,
                 conclusion_updated_at = ?4,
                 updated_at = ?4
             WHERE id = ?5",
            params![
                conclusion_markdown,
                source.as_str(),
                author,
                now,
                team_id,
            ],
        )?;
        Ok(())
    }

    pub fn get_team(&self, team_id: &str) -> Result<Option<Team>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at,
                    conclusion_markdown, conclusion_source, conclusion_author, conclusion_updated_at
             FROM teams WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![team_id], Self::map_team_row)
            .optional()?)
    }

    pub fn list_teams(&self, limit: i64) -> Result<Vec<Team>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at,
                    conclusion_markdown, conclusion_source, conclusion_author, conclusion_updated_at
             FROM teams ORDER BY updated_at DESC, id ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.max(1)], Self::map_team_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    fn list_active_teams_on_conn(conn: &rusqlite::Connection) -> Result<Vec<Team>> {
        let mut stmt = conn.prepare(
            "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at,
                    conclusion_markdown, conclusion_source, conclusion_author, conclusion_updated_at
             FROM teams
             WHERE status != ?1
             ORDER BY updated_at DESC, id ASC",
        )?;
        let rows = stmt.query_map(params![TeamStatus::Disbanded.as_str()], Self::map_team_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    fn list_disbanded_teams_on_conn(
        conn: &rusqlite::Connection,
        limit: i64,
        offset: i64,
        search: Option<&str>,
    ) -> Result<Vec<Team>> {
        let lim = limit.clamp(1, 500);
        let off = offset.max(0);
        let disbanded = TeamStatus::Disbanded.as_str();

        if let Some(pattern) = normalize_search_query(search) {
            let mut stmt = conn.prepare(
                "SELECT t.id, t.title, t.goal, t.status, t.max_handoff_rounds, t.handoff_rounds_used, t.created_at, t.updated_at,
                        t.conclusion_markdown, t.conclusion_source, t.conclusion_author, t.conclusion_updated_at
                 FROM teams t
                 WHERE t.status = ?1
                   AND (
                       LOWER(t.title) LIKE ?2 ESCAPE '\\'
                       OR LOWER(t.goal) LIKE ?2 ESCAPE '\\'
                       OR EXISTS (
                           SELECT 1 FROM tasks m
                           WHERE m.team_id = t.id
                             AND LOWER(m.member_name) LIKE ?2 ESCAPE '\\'
                       )
                   )
                 ORDER BY t.updated_at DESC, t.id ASC
                 LIMIT ?3 OFFSET ?4",
            )?;
            let rows = stmt.query_map(params![disbanded, pattern, lim, off], Self::map_team_row)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at,
                        conclusion_markdown, conclusion_source, conclusion_author, conclusion_updated_at
                 FROM teams
                 WHERE status = ?1
                 ORDER BY updated_at DESC, id ASC
                 LIMIT ?2 OFFSET ?3",
            )?;
            let rows = stmt.query_map(params![disbanded, lim, off], Self::map_team_row)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        }
    }

    fn count_disbanded_teams_on_conn(
        conn: &rusqlite::Connection,
        search: Option<&str>,
    ) -> Result<i64> {
        let disbanded = TeamStatus::Disbanded.as_str();

        let count: i64 = if let Some(pattern) = normalize_search_query(search) {
            conn.query_row(
                "SELECT COUNT(*)
                 FROM teams t
                 WHERE t.status = ?1
                   AND (
                       LOWER(t.title) LIKE ?2 ESCAPE '\\'
                       OR LOWER(t.goal) LIKE ?2 ESCAPE '\\'
                       OR EXISTS (
                           SELECT 1 FROM tasks m
                           WHERE m.team_id = t.id
                             AND LOWER(m.member_name) LIKE ?2 ESCAPE '\\'
                       )
                   )",
                params![disbanded, pattern],
                |r| r.get(0),
            )?
        } else {
            conn.query_row(
                "SELECT COUNT(*) FROM teams WHERE status = ?1",
                params![disbanded],
                |r| r.get(0),
            )?
        };
        Ok(count)
    }

    /// Returns all non-disbanded teams (`active | paused | completed`) without truncation,
    /// ordered by `updated_at DESC, id ASC`.
    pub fn list_active_teams(&self) -> Result<Vec<Team>> {
        let conn = self.lock_conn();
        Self::list_active_teams_on_conn(&conn)
    }

    /// Returns a page of disbanded teams ordered by `updated_at DESC, id ASC`,
    /// optionally filtered by case-insensitive substring match against team `title`, `goal`,
    /// or member `member_name`.
    pub fn list_disbanded_teams(
        &self,
        limit: i64,
        offset: i64,
        search: Option<&str>,
    ) -> Result<Vec<Team>> {
        let conn = self.lock_conn();
        Self::list_disbanded_teams_on_conn(&conn, limit, offset, search)
    }

    /// Counts disbanded teams matching the optional search query (same filter as `list_disbanded_teams`).
    pub fn count_disbanded_teams(&self, search: Option<&str>) -> Result<i64> {
        let conn = self.lock_conn();
        Self::count_disbanded_teams_on_conn(&conn, search)
    }

    /// Atomically fetches a disbanded-team page and its matching total count under a single
    /// connection lock so concurrent disbandment cannot cause transient `items`/`total` skew.
    pub fn list_disbanded_teams_page(
        &self,
        limit: i64,
        offset: i64,
        search: Option<&str>,
    ) -> Result<(Vec<Team>, i64)> {
        let conn = self.lock_conn();
        let total = Self::count_disbanded_teams_on_conn(&conn, search)?;
        let teams = Self::list_disbanded_teams_on_conn(&conn, limit, offset, search)?;
        Ok((teams, total))
    }

    /// Tiered team listing: returns **all** non-disbanded teams without truncation first,
    /// followed by up to `disbanded_limit` most recently updated disbanded teams.
    /// Executed under a single connection lock so concurrent disbandment cannot yield duplicate IDs.
    pub fn list_teams_tiered(&self, disbanded_limit: i64) -> Result<Vec<Team>> {
        let conn = self.lock_conn();
        let mut teams = Self::list_active_teams_on_conn(&conn)?;
        if disbanded_limit > 0 {
            teams.extend(Self::list_disbanded_teams_on_conn(
                &conn,
                disbanded_limit,
                0,
                None,
            )?);
        }
        Ok(teams)
    }

    pub fn update_team_status(&self, team_id: &str, status: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status, now, team_id],
        )?;
        Ok(())
    }

    /// Compare-and-swap team status transition; returns `true` only if the row was in `expected_status`.
    pub fn update_team_status_if(
        &self,
        team_id: &str,
        expected_status: &str,
        new_status: &str,
    ) -> Result<bool> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let changed = conn.execute(
            "UPDATE teams SET status = ?1, updated_at = ?2 WHERE id = ?3 AND status = ?4",
            params![new_status, now, team_id, expected_status],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_team(&self, team_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let _ = conn.execute(
            "DELETE FROM task_context_refs WHERE source_kind = 'team' AND source_id = ?1",
            params![team_id],
        );
        conn.execute("DELETE FROM team_messages WHERE team_id = ?1", params![team_id])?;
        conn.execute("DELETE FROM teams WHERE id = ?1", params![team_id])?;
        Ok(())
    }

    /// Atomically increments `handoff_rounds_used` only while the team is `active`
    /// and strictly below `max_handoff_rounds`. Returns `Ok(Some((used, max)))` if incremented,
    /// or `Ok(None)` if the fuse was already reached or the team is no longer active.
    pub fn try_increment_team_handoff_rounds(&self, team_id: &str) -> Result<Option<(i64, i64)>> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let changed = conn.execute(
            "UPDATE teams
             SET handoff_rounds_used = handoff_rounds_used + 1, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND handoff_rounds_used < max_handoff_rounds",
            params![now, team_id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let pair: (i64, i64) = conn.query_row(
            "SELECT handoff_rounds_used, max_handoff_rounds FROM teams WHERE id = ?1",
            params![team_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Some(pair))
    }

    pub fn increment_team_handoff_rounds(&self, team_id: &str) -> Result<i64> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams SET handoff_rounds_used = handoff_rounds_used + 1, updated_at = ?1 WHERE id = ?2",
            params![now, team_id],
        )?;
        let used: i64 = conn.query_row(
            "SELECT handoff_rounds_used FROM teams WHERE id = ?1",
            params![team_id],
            |r| r.get(0),
        )?;
        Ok(used)
    }

    pub fn reset_team_handoff_rounds(&self, team_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams SET handoff_rounds_used = 0, status = 'active', updated_at = ?1 WHERE id = ?2",
            params![now, team_id],
        )?;
        Ok(())
    }

    /// Atomically restores a `disbanded` team to `next_status` (`completed` or `paused`)
    /// while resetting `handoff_rounds_used` to `0` for any subsequent collaboration round.
    /// Returns `true` only if the row was in `disbanded` state.
    pub fn restore_disbanded_team_status(&self, team_id: &str, next_status: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let changed = conn.execute(
            "UPDATE teams
             SET status = ?1, handoff_rounds_used = 0, updated_at = ?2
             WHERE id = ?3 AND status = ?4",
            params![next_status, now, team_id, TeamStatus::Disbanded.as_str()],
        )?;
        Ok(changed > 0)
    }

    pub fn append_team_message(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        mentions: &[String],
        content: &str,
        artifact_summary: &str,
    ) -> Result<TeamMessage> {
        self.append_team_message_with_attachments(
            team_id,
            sender_task_id,
            sender_name,
            mentions,
            content,
            artifact_summary,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_team_message_with_attachments(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        mentions: &[String],
        content: &str,
        artifact_summary: &str,
        attachments: &[Attachment],
    ) -> Result<TeamMessage> {
        self.append_team_message_full(
            team_id,
            sender_task_id,
            sender_name,
            mentions,
            content,
            artifact_summary,
            attachments,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_team_message_full(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        mentions: &[String],
        content: &str,
        artifact_summary: &str,
        attachments: &[Attachment],
        is_conclusion: bool,
    ) -> Result<TeamMessage> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let mentions_json = serde_json::to_string(mentions).unwrap_or_else(|_| "[]".to_string());
        let attachments_json = serde_json::to_string(attachments)?;
        conn.execute(
            "INSERT INTO team_messages (team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, is_conclusion, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                team_id,
                sender_task_id,
                sender_name,
                mentions_json,
                content,
                artifact_summary,
                attachments_json,
                if is_conclusion { 1_i64 } else { 0_i64 },
                now,
            ],
        )?;
        let seq = conn.last_insert_rowid();
        conn.execute(
            "UPDATE teams SET updated_at = ?1 WHERE id = ?2",
            params![now, team_id],
        )?;
        Ok(TeamMessage {
            seq,
            team_id: team_id.to_string(),
            sender_task_id: sender_task_id.map(str::to_string),
            sender_name: sender_name.to_string(),
            mentions: mentions.to_vec(),
            content: content.to_string(),
            artifact_summary: artifact_summary.to_string(),
            attachments: attachments.to_vec(),
            is_conclusion,
            created_at: now,
        })
    }

    pub fn list_team_messages(
        &self,
        team_id: &str,
        since_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<TeamMessage>> {
        let conn = self.lock_conn();
        let lim = limit.clamp(1, 500);
        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<TeamMessage> {
            let m_raw: String = row.get(4)?;
            let mentions: Vec<String> = serde_json::from_str(&m_raw).unwrap_or_default();
            let att_raw: String = row.get(7).unwrap_or_else(|_| "[]".to_string());
            let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
            let is_conclusion_int: i64 = row.get(9).unwrap_or(0);
            Ok(TeamMessage {
                seq: row.get(0)?,
                team_id: row.get(1)?,
                sender_task_id: row.get(2)?,
                sender_name: row.get(3)?,
                mentions,
                content: row.get(5)?,
                artifact_summary: row.get(6)?,
                attachments,
                is_conclusion: is_conclusion_int != 0,
                created_at: row.get(8)?,
            })
        };

        if let Some(after) = since_seq {
            let mut stmt = conn.prepare(
                "SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at, is_conclusion
                 FROM team_messages
                 WHERE team_id = ?1 AND seq > ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![team_id, after, lim], map_row)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        } else {
            let mut stmt = conn.prepare(
                "SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at, is_conclusion
                 FROM (
                     SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at, is_conclusion
                     FROM team_messages
                     WHERE team_id = ?1
                     ORDER BY seq DESC
                     LIMIT ?2
                 ) ORDER BY seq ASC",
            )?;
            let rows = stmt.query_map(params![team_id, lim], map_row)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        }
    }

    fn map_team_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TeamMessage> {
        let m_raw: String = row.get(4)?;
        let mentions: Vec<String> = serde_json::from_str(&m_raw).unwrap_or_default();
        let att_raw: String = row.get(7).unwrap_or_else(|_| "[]".to_string());
        let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
        let is_conclusion_int: i64 = row.get(9).unwrap_or(0);
        Ok(TeamMessage {
            seq: row.get(0)?,
            team_id: row.get(1)?,
            sender_task_id: row.get(2)?,
            sender_name: row.get(3)?,
            mentions,
            content: row.get(5)?,
            artifact_summary: row.get(6)?,
            attachments,
            is_conclusion: is_conclusion_int != 0,
            created_at: row.get(8)?,
        })
    }

    fn list_tasks_for_teams_on_conn(
        conn: &Connection,
        team_ids: &[String],
    ) -> Result<HashMap<String, Vec<Task>>> {
        let mut by_team: HashMap<String, Vec<Task>> = HashMap::new();
        if team_ids.is_empty() {
            return Ok(by_team);
        }
        let placeholders = (1..=team_ids.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id,
                    t.access_mode, t.mounted_task_ids_json, t.merged_pr_head_sha
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.team_id IN ({placeholders})
             ORDER BY t.created_at ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(team_ids.iter()), Self::map_task_row)?;
        for row in rows {
            let task = row?;
            if let Some(tid) = task.team_id.clone() {
                by_team.entry(tid).or_default().push(task);
            }
        }
        Ok(by_team)
    }

    fn list_recent_team_messages_for_teams_on_conn(
        conn: &Connection,
        team_ids: &[String],
        per_team_limit: i64,
    ) -> Result<HashMap<String, Vec<TeamMessage>>> {
        let mut by_team: HashMap<String, Vec<TeamMessage>> = HashMap::new();
        if team_ids.is_empty() {
            return Ok(by_team);
        }
        let lim = per_team_limit.clamp(1, 500);
        let placeholders = (1..=team_ids.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let limit_idx = team_ids.len() + 1;
        let sql = format!(
            "SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content,
                    artifact_summary, attachments_json, created_at, is_conclusion
             FROM (
                 SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content,
                        artifact_summary, attachments_json, created_at, is_conclusion,
                        ROW_NUMBER() OVER (PARTITION BY team_id ORDER BY seq DESC) AS rn
                 FROM team_messages
                 WHERE team_id IN ({placeholders})
             )
             WHERE rn <= ?{limit_idx}
             ORDER BY team_id ASC, seq ASC"
        );
        let mut param_values: Vec<rusqlite::types::Value> =
            Vec::with_capacity(team_ids.len() + 1);
        for id in team_ids {
            param_values.push(rusqlite::types::Value::Text(id.clone()));
        }
        param_values.push(rusqlite::types::Value::Integer(lim));

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(param_values),
            Self::map_team_message_row,
        )?;
        for row in rows {
            let msg = row?;
            by_team.entry(msg.team_id.clone()).or_default().push(msg);
        }
        Ok(by_team)
    }

    /// Batch-fetches all member tasks for the given `team_ids` in a single query.
    pub fn list_tasks_for_teams(&self, team_ids: &[String]) -> Result<HashMap<String, Vec<Task>>> {
        let conn = self.lock_conn();
        Self::list_tasks_for_teams_on_conn(&conn, team_ids)
    }

    /// Batch-fetches the most recent `per_team_limit` board messages for every team in `team_ids`
    /// using a single SQLite window-function query (eliminating N+1 queries in `hydrate_team_details`).
    pub fn list_recent_team_messages_for_teams(
        &self,
        team_ids: &[String],
        per_team_limit: i64,
    ) -> Result<HashMap<String, Vec<TeamMessage>>> {
        let conn = self.lock_conn();
        Self::list_recent_team_messages_for_teams_on_conn(&conn, team_ids, per_team_limit)
    }

    /// Hydrates a list of [`Team`]s into [`TeamDetail`]s under a single SQLite connection lock
    /// (2 batched queries total instead of 2N queries).
    pub fn hydrate_team_details_batch(
        &self,
        teams: Vec<Team>,
        per_team_msg_limit: i64,
    ) -> Result<Vec<TeamDetail>> {
        if teams.is_empty() {
            return Ok(Vec::new());
        }
        let team_ids: Vec<String> = teams.iter().map(|t| t.id.clone()).collect();
        let conn = self.lock_conn();
        let mut tasks_by_team = Self::list_tasks_for_teams_on_conn(&conn, &team_ids)?;
        let mut msgs_by_team =
            Self::list_recent_team_messages_for_teams_on_conn(&conn, &team_ids, per_team_msg_limit)?;
        let mut out = Vec::with_capacity(teams.len());
        for team in teams {
            let members = tasks_by_team.remove(&team.id).unwrap_or_default();
            let messages = msgs_by_team.remove(&team.id).unwrap_or_default();
            out.push(TeamDetail {
                team,
                members,
                messages,
            });
        }
        Ok(out)
    }

    /// Single-transaction fast-path disband commit:
    /// - Marks live members `stopped` + appends `stopped` task event;
    /// - Archives non-error, non-archived members;
    /// - Transitions team status to `disbanded`;
    /// - Appends system disband notice to `team_messages`;
    /// - Enqueues `cleanup_jobs` into `pending_worktree_cleanups`.
    pub fn commit_team_disband_tx(
        &self,
        team_id: &str,
        live_member_ids: &[String],
        archive_member_ids: &[String],
        system_note: &str,
        cleanup_jobs: &[PendingWorktreeCleanupJob],
    ) -> Result<Team> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute_batch("SAVEPOINT team_disband_tx;")?;

        let result: Result<Team> = (|| {
            // 1. Mark stopped for live members + record stopped task event
            for mid in live_member_ids {
                let changed = conn.execute(
                    "UPDATE tasks
                     SET status = ?1,
                         latest_step_text = ?2,
                         latest_step_kind = 'step',
                         error_message = NULL,
                         waiting_reason = NULL,
                         last_activity_at = ?3,
                         updated_at = ?3
                     WHERE id = ?4 AND status IN (?5, ?6, ?7)",
                    params![
                        TaskStatus::Stopped.as_str(),
                        "小队解散，已停止成员",
                        now,
                        mid,
                        TaskStatus::Running.as_str(),
                        TaskStatus::Queued.as_str(),
                        TaskStatus::WaitingInput.as_str(),
                    ],
                )?;
                if changed > 0 {
                    conn.execute(
                        "INSERT INTO task_events (task_id, event_type, step_index, step_type, content, attachments_json, created_at)
                         VALUES (?1, ?2, NULL, NULL, ?3, '[]', ?4)",
                        params![mid, TaskStatus::Stopped.as_str(), "小队解散，进程已中止", now],
                    )?;
                }
            }

            // 2. Archive non-error, non-archived members cleanly
            for mid in archive_member_ids {
                conn.execute(
                    "UPDATE tasks
                     SET status = ?1,
                         latest_step_text = ?2,
                         latest_step_kind = 'step',
                         error_message = NULL,
                         waiting_reason = NULL,
                         last_activity_at = ?3,
                         updated_at = ?3
                     WHERE id = ?4 AND status IN (?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        TaskStatus::Archived.as_str(),
                        "小队已解散并归档",
                        now,
                        mid,
                        TaskStatus::Queued.as_str(),
                        TaskStatus::Running.as_str(),
                        TaskStatus::Standby.as_str(),
                        TaskStatus::WaitingInput.as_str(),
                        TaskStatus::Done.as_str(),
                        TaskStatus::Stopped.as_str(),
                    ],
                )?;
            }

            // 3. Transition team status to Disbanded
            conn.execute(
                "UPDATE teams SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![TeamStatus::Disbanded.as_str(), now, team_id],
            )?;

            // 4. Append system notice to team board
            conn.execute(
                "INSERT INTO team_messages (team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, is_conclusion, created_at)
                 VALUES (?1, NULL, 'system', '[]', ?2, '', '[]', 0, ?3)",
                params![team_id, system_note, now],
            )?;

            // 5. Enqueue background worktree cleanup jobs
            enqueue_worktree_cleanup_jobs_in_tx(&conn, cleanup_jobs)?;

            // 6. Read back updated Team
            let team = conn
                .query_row(
                    "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at,
                            conclusion_markdown, conclusion_source, conclusion_author, conclusion_updated_at
                     FROM teams WHERE id = ?1",
                    params![team_id],
                    Self::map_team_row,
                )
                .optional()?
                .ok_or_else(|| anyhow!("读取解散后的小队失败"))?;
            Ok(team)
        })();

        match result {
            Ok(team) => {
                conn.execute_batch("RELEASE SAVEPOINT team_disband_tx;")?;
                Ok(team)
            }
            Err(err) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT team_disband_tx; RELEASE SAVEPOINT team_disband_tx;",
                );
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AppSettings, DeliveryPolicy, MasterMessage, Project, Task};

    #[test]
    fn test_waiting_input_recovery_and_running_count_and_team_cas_and_settings_tx() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-audit-db-{}", uuid::Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        let proj = Project {
            id: "p1".to_string(),
            name: "demo".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();

        let team = Team {
            id: "team-1".to_string(),
            title: "Audit Team".to_string(),
            goal: "Verify CAS".to_string(),
            status: "active".to_string(),
            max_handoff_rounds: 2,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_team(&team).unwrap();

        // P1-5: atomic handoff_rounds CAS respects max_handoff_rounds
        assert_eq!(
            db.try_increment_team_handoff_rounds("team-1").unwrap(),
            Some((1, 2))
        );
        assert_eq!(
            db.try_increment_team_handoff_rounds("team-1").unwrap(),
            Some((2, 2))
        );
        assert_eq!(
            db.try_increment_team_handoff_rounds("team-1").unwrap(),
            None
        );

        // P1-6: waiting_input counts as active running task for project isolation
        let task = Task {
            id: "t-wait".to_string(),
            project_id: "p1".to_string(),
            project_name: "demo".to_string(),
            title: "Waiting task".to_string(),
            prompt: "check".to_string(),
            status: "waiting_input".to_string(),
            mode: "accept-edits".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "waiting approval".to_string(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: Some("approval".to_string()),
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some("team-1".to_string()),
            member_name: "coder".to_string(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&task).unwrap();
        assert_eq!(db.count_running_tasks_for_project("p1").unwrap(), 1);

        // P1-3: crash recovery recovers waiting_input task -> stopped and converges active team -> paused
        let report = db
            .reconcile_interrupted_tasks(&std::collections::HashSet::new())
            .unwrap();
        assert_eq!(report.recovered_task_ids, vec!["t-wait".to_string()]);
        assert_eq!(report.recovered_paused_team_ids, vec!["team-1".to_string()]);
        assert_eq!(db.get_task("t-wait").unwrap().unwrap().status, "stopped");
        assert_eq!(db.get_team("team-1").unwrap().unwrap().status, "paused");

        // P1-5: update_team_status_if CAS rejects mismatched expected_status
        assert!(!db.update_team_status_if("team-1", "active", "completed").unwrap());
        assert!(db.update_team_status_if("team-1", "paused", "active").unwrap());

        // P1-7: save_settings + load_settings atomic roundtrip
        let settings = AppSettings {
            master_provider: "claude".to_string(),
            default_worker_mode: "auto".to_string(),
            max_concurrent_workers_auto: false,
            max_concurrent_workers: 6,
            language: "en-US".to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded.master_provider, "claude");
        assert_eq!(loaded.default_worker_mode, "auto");
        assert!(!loaded.max_concurrent_workers_auto);
        assert_eq!(loaded.max_concurrent_workers, 6);
        assert_eq!(loaded.language, "en-US");

        // P2-7: master_messages deterministic rowid ordering on identical created_at + atomic upsert
        let m1 = MasterMessage {
            id: "m1".to_string(),
            role: "system_event".to_string(),
            content: "first".to_string(),
            related_task_ids: vec!["t-wait".to_string()],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 5000,
        };
        let m2 = MasterMessage {
            id: "m2".to_string(),
            role: "system_event".to_string(),
            content: "updated".to_string(),
            related_task_ids: vec!["t-wait".to_string()],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 5000,
        };
        let m3 = MasterMessage {
            id: "m3".to_string(),
            role: "user".to_string(),
            content: "hello".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 5000,
        };
        assert!(!db.upsert_or_append_system_event(&m1).unwrap());
        assert!(db.upsert_or_append_system_event(&m2).unwrap());
        db.append_master_message(&m3).unwrap();
        let msgs = db.list_master_messages(10).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, "m1");
        assert_eq!(msgs[0].content, "updated");
        assert_eq!(msgs[1].id, "m3");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
