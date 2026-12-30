//! Local UI action click telemetry storage (`ui_action_stats`).

use super::Database;
use crate::migrations::UiActionStat;
use anyhow::Result;
use chrono::Utc;
use rusqlite::params;

const MAX_TELEMETRY_KEY_CHARS: usize = 96;
/// Soft row cap preventing unbounded table growth if a dynamic ID is ever passed by mistake.
/// Existing `(action_id, surface)` keys continue to increment even when the table is at capacity.
pub const MAX_UI_ACTION_STAT_ROWS: i64 = 512;

fn sanitize_key(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_TELEMETRY_KEY_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

impl Database {
    /// Atomically increments the local click count for `(action_id, surface)`.
    /// Empty keys are silently ignored, and new distinct keys beyond `MAX_UI_ACTION_STAT_ROWS`
    /// are dropped while existing keys continue updating cleanly.
    pub fn record_ui_action_click(&self, action_id: &str, surface: &str) -> Result<()> {
        let Some(action_id) = sanitize_key(action_id) else {
            return Ok(());
        };
        let surface = sanitize_key(surface).unwrap_or_else(|| "unknown".to_string());
        let now = Utc::now().timestamp_millis();
        let conn = self.lock_conn();
        let updated = conn.execute(
            "UPDATE ui_action_stats
             SET click_count = click_count + 1,
                 last_clicked_at = ?3
             WHERE action_id = ?1 AND surface = ?2",
            params![action_id, surface, now],
        )?;
        if updated > 0 {
            return Ok(());
        }
        let existing_rows: i64 =
            conn.query_row("SELECT COUNT(*) FROM ui_action_stats", [], |row| row.get(0))?;
        if existing_rows >= MAX_UI_ACTION_STAT_ROWS {
            return Ok(());
        }
        conn.execute(
            "INSERT INTO ui_action_stats (action_id, surface, click_count, last_clicked_at)
             VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(action_id, surface) DO UPDATE SET
                 click_count = ui_action_stats.click_count + 1,
                 last_clicked_at = excluded.last_clicked_at",
            params![action_id, surface, now],
        )?;
        Ok(())
    }

    /// Lists all recorded UI action click stats ordered by `click_count DESC`, then most recent.
    pub fn list_ui_action_stats(&self) -> Result<Vec<UiActionStat>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT action_id, surface, click_count, last_clicked_at
             FROM ui_action_stats
             ORDER BY click_count DESC, last_clicked_at DESC, action_id ASC, surface ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(UiActionStat {
                action_id: row.get(0)?,
                surface: row.get(1)?,
                click_count: row.get(2)?,
                last_clicked_at: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Clears all local UI action click stats and returns the number of deleted rows.
    pub fn clear_ui_action_stats(&self) -> Result<usize> {
        let conn = self.lock_conn();
        let affected = conn.execute("DELETE FROM ui_action_stats", [])?;
        Ok(affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn test_ui_action_stats_record_list_and_clear() {
        let dir = std::env::temp_dir().join(format!("agent-teams-ui-stats-{}", Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        // Empty action_id is ignored safely
        db.record_ui_action_click("   ", "top_bar").unwrap();
        assert!(db.list_ui_action_stats().unwrap().is_empty());

        db.record_ui_action_click("topbar.settings", "top_bar")
            .unwrap();
        db.record_ui_action_click("composer.send", "composer")
            .unwrap();
        db.record_ui_action_click("composer.send", "composer")
            .unwrap();
        db.record_ui_action_click("composer.send", "composer")
            .unwrap();
        db.record_ui_action_click("task.open_ide", "task_drawer")
            .unwrap();
        db.record_ui_action_click("task.open_ide", "inline_task_card")
            .unwrap();

        let stats = db.list_ui_action_stats().unwrap();
        assert_eq!(stats.len(), 4);
        assert_eq!(stats[0].action_id, "composer.send");
        assert_eq!(stats[0].surface, "composer");
        assert_eq!(stats[0].click_count, 3);
        assert!(stats[0].last_clicked_at > 0);

        let cleared = db.clear_ui_action_stats().unwrap();
        assert_eq!(cleared, 4);
        assert!(db.list_ui_action_stats().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_ui_action_stats_enforces_cardinality_cap_while_updating_existing_keys() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-ui-stats-cap-{}", Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        for i in 0..MAX_UI_ACTION_STAT_ROWS {
            db.record_ui_action_click(&format!("action.{i}"), "top_bar")
                .unwrap();
        }
        assert_eq!(
            db.list_ui_action_stats().unwrap().len() as i64,
            MAX_UI_ACTION_STAT_ROWS
        );

        // New distinct key beyond cap is safely ignored
        db.record_ui_action_click("action.overflow", "top_bar")
            .unwrap();
        let stats = db.list_ui_action_stats().unwrap();
        assert_eq!(stats.len() as i64, MAX_UI_ACTION_STAT_ROWS);
        assert!(!stats.iter().any(|s| s.action_id == "action.overflow"));

        // Existing key still increments at capacity
        db.record_ui_action_click("action.0", "top_bar").unwrap();
        let updated = db
            .list_ui_action_stats()
            .unwrap()
            .into_iter()
            .find(|s| s.action_id == "action.0")
            .unwrap();
        assert_eq!(updated.click_count, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
