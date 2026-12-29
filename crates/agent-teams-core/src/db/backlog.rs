//! Project backlog ledger and persisted pending continuation goals on `Database`.

use super::Database;
use crate::models::{BacklogItem, BacklogPriority, BacklogStatus, PendingContinuation};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

impl Database {
    // ---------- Project Backlog Ledger (schema v16) ----------

    fn map_backlog_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BacklogItem> {
        let status_raw: String = row.get(5)?;
        let priority_raw: String = row.get(6)?;
        Ok(BacklogItem {
            id: row.get(0)?,
            project_id: row.get(1)?,
            project_name: row.get(2)?,
            title: row.get(3)?,
            description: row.get(4)?,
            status: BacklogStatus::from_str_opt(&status_raw).unwrap_or(BacklogStatus::Pending),
            priority: BacklogPriority::from_str_opt(&priority_raw)
                .unwrap_or(BacklogPriority::P1),
            user_commitment: row.get(7)?,
            linked_task_id: row.get(8)?,
            linked_team_id: row.get(9)?,
            linked_workflow_run_id: row.get(10)?,
            sort_order: row.get(11)?,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
            completed_at: row.get(14)?,
        })
    }

    pub fn insert_backlog_item(&self, item: &BacklogItem) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO project_backlog_items (
                id, project_id, title, description, status, priority, user_commitment,
                linked_task_id, linked_team_id, linked_workflow_run_id,
                sort_order, created_at, updated_at, completed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                item.id,
                item.project_id,
                item.title,
                item.description,
                item.status.as_str(),
                item.priority.as_str(),
                item.user_commitment,
                item.linked_task_id,
                item.linked_team_id,
                item.linked_workflow_run_id,
                item.sort_order,
                item.created_at,
                item.updated_at,
                item.completed_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_backlog_item(&self, id: &str) -> Result<Option<BacklogItem>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT b.id, b.project_id, COALESCE(p.name, b.project_id), b.title, b.description,
                    b.status, b.priority, b.user_commitment,
                    b.linked_task_id, b.linked_team_id, b.linked_workflow_run_id,
                    b.sort_order, b.created_at, b.updated_at, b.completed_at
             FROM project_backlog_items b
             LEFT JOIN projects p ON p.id = b.project_id
             WHERE b.id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], Self::map_backlog_item_row)
            .optional()?)
    }

    pub fn list_backlog_items(
        &self,
        project_id: Option<&str>,
        status: Option<BacklogStatus>,
        include_closed: bool,
    ) -> Result<Vec<BacklogItem>> {
        let conn = self.lock_conn();
        let status_str = status.map(|s| s.as_str().to_string());
        let include_closed_int: i64 = if include_closed || status.is_some() { 1 } else { 0 };
        let mut stmt = conn.prepare(
            "SELECT b.id, b.project_id, COALESCE(p.name, b.project_id), b.title, b.description,
                    b.status, b.priority, b.user_commitment,
                    b.linked_task_id, b.linked_team_id, b.linked_workflow_run_id,
                    b.sort_order, b.created_at, b.updated_at, b.completed_at
             FROM project_backlog_items b
             LEFT JOIN projects p ON p.id = b.project_id
             WHERE (?1 IS NULL OR b.project_id = ?1)
               AND (?2 IS NULL OR b.status = ?2)
               AND (?3 = 1 OR b.status IN ('pending', 'in_progress', 'blocked'))
             ORDER BY
               CASE WHEN b.status IN ('pending', 'in_progress', 'blocked') THEN 0 ELSE 1 END ASC,
               CASE b.priority WHEN 'p0' THEN 0 WHEN 'p1' THEN 1 ELSE 2 END ASC,
               b.sort_order ASC,
               b.created_at ASC",
        )?;
        let rows = stmt.query_map(
            params![project_id, status_str, include_closed_int],
            Self::map_backlog_item_row,
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn find_open_backlog_item_by_title(
        &self,
        project_id: &str,
        title: &str,
    ) -> Result<Option<BacklogItem>> {
        let normalized = title.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Ok(None);
        }
        let items = self.list_backlog_items(Some(project_id), None, false)?;
        Ok(items
            .into_iter()
            .find(|item| item.title.trim().to_ascii_lowercase() == normalized))
    }

    pub fn update_backlog_item(&self, item: &BacklogItem) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "UPDATE project_backlog_items
             SET title = ?1, description = ?2, status = ?3, priority = ?4,
                 user_commitment = ?5, linked_task_id = ?6, linked_team_id = ?7,
                 linked_workflow_run_id = ?8, sort_order = ?9,
                 updated_at = ?10, completed_at = ?11
             WHERE id = ?12",
            params![
                item.title,
                item.description,
                item.status.as_str(),
                item.priority.as_str(),
                item.user_commitment,
                item.linked_task_id,
                item.linked_team_id,
                item.linked_workflow_run_id,
                item.sort_order,
                item.updated_at,
                item.completed_at,
                item.id,
            ],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_backlog_item(&self, id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM project_backlog_items WHERE id = ?1",
            params![id],
        )?;
        Ok(affected > 0)
    }

    pub fn list_backlog_items_by_linked_entity(
        &self,
        task_id: Option<&str>,
        team_id: Option<&str>,
    ) -> Result<Vec<BacklogItem>> {
        if task_id.is_none() && team_id.is_none() {
            return Ok(Vec::new());
        }
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT b.id, b.project_id, COALESCE(p.name, b.project_id), b.title, b.description,
                    b.status, b.priority, b.user_commitment,
                    b.linked_task_id, b.linked_team_id, b.linked_workflow_run_id,
                    b.sort_order, b.created_at, b.updated_at, b.completed_at
             FROM project_backlog_items b
             LEFT JOIN projects p ON p.id = b.project_id
             WHERE (?1 IS NOT NULL AND b.linked_task_id = ?1)
                OR (?2 IS NOT NULL AND b.linked_team_id = ?2)
             ORDER BY b.created_at ASC",
        )?;
        let rows = stmt.query_map(params![task_id, team_id], Self::map_backlog_item_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------- Persisted Pending Continuations (schema v16) ----------

    fn map_pending_continuation_row(
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<PendingContinuation> {
        let triggers_raw: String = row.get(2)?;
        let trigger_ids: Vec<String> = serde_json::from_str(&triggers_raw).unwrap_or_default();
        Ok(PendingContinuation {
            id: row.get(0)?,
            session_id: row.get(1)?,
            trigger_ids,
            goal: row.get(3)?,
            backlog_item_id: row.get(4)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }

    pub fn upsert_pending_continuation(&self, entry: &PendingContinuation) -> Result<()> {
        let conn = self.lock_conn();
        let triggers_json = serde_json::to_string(&entry.trigger_ids)?;
        conn.execute(
            "INSERT INTO pending_continuations (
                id, session_id, trigger_ids_json, goal, backlog_item_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                session_id = excluded.session_id,
                trigger_ids_json = excluded.trigger_ids_json,
                goal = excluded.goal,
                backlog_item_id = excluded.backlog_item_id,
                updated_at = excluded.updated_at",
            params![
                entry.id,
                entry.session_id,
                triggers_json,
                entry.goal,
                entry.backlog_item_id,
                entry.created_at,
                entry.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_pending_continuations(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<PendingContinuation>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, trigger_ids_json, goal, backlog_item_id, created_at, updated_at
             FROM pending_continuations
             WHERE (?1 IS NULL OR session_id = ?1)
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![session_id], Self::map_pending_continuation_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn delete_pending_continuation(&self, id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM pending_continuations WHERE id = ?1",
            params![id],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_pending_continuations_for_session(&self, session_id: &str) -> Result<usize> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM pending_continuations WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(affected)
    }
}
