//! Task event timeline and attachment persistence methods on `Database`.

use super::Database;
use crate::models::{Attachment, TaskEvent};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};

impl Database {
    // ---------- Task Events ----------

    pub fn append_task_event(
        &self,
        task_id: &str,
        event_type: &str,
        step_index: Option<i64>,
        step_type: Option<&str>,
        content: &str,
    ) -> Result<TaskEvent> {
        self.append_task_event_with_attachments(
            task_id,
            event_type,
            step_index,
            step_type,
            content,
            &[],
        )
    }

    pub fn append_task_event_with_attachments(
        &self,
        task_id: &str,
        event_type: &str,
        step_index: Option<i64>,
        step_type: Option<&str>,
        content: &str,
        attachments: &[Attachment],
    ) -> Result<TaskEvent> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let att_json = serde_json::to_string(attachments)?;
        conn.execute(
            "INSERT INTO task_events (task_id, event_type, step_index, step_type, content, attachments_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![task_id, event_type, step_index, step_type, content, att_json, now],
        )?;
        let id = conn.last_insert_rowid();
        Ok(TaskEvent {
            id,
            task_id: task_id.to_string(),
            event_type: event_type.to_string(),
            step_index,
            step_type: step_type.map(|s| s.to_string()),
            content: content.to_string(),
            attachments: attachments.to_vec(),
            created_at: now,
        })
    }

    pub fn list_task_events(&self, task_id: &str, limit: i64) -> Result<Vec<TaskEvent>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, event_type, step_index, step_type, content, attachments_json, created_at
             FROM (
                SELECT id, task_id, event_type, step_index, step_type, content, attachments_json, created_at
                FROM task_events
                WHERE task_id = ?1
                ORDER BY id DESC
                LIMIT ?2
             )
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![task_id, limit], |row| {
            let att_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
            let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
            Ok(TaskEvent {
                id: row.get(0)?,
                task_id: row.get(1)?,
                event_type: row.get(2)?,
                step_index: row.get(3)?,
                step_type: row.get(4)?,
                content: row.get(5)?,
                attachments,
                created_at: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------- Attachments ----------

    pub fn insert_attachment(&self, att: &Attachment) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT OR REPLACE INTO attachments (id, file_name, mime_type, storage_path, byte_size, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                att.id,
                att.file_name,
                att.mime_type,
                att.storage_path,
                att.byte_size,
                att.created_at
            ],
        )?;
        Ok(())
    }

    pub fn get_attachment(&self, id: &str) -> Result<Option<Attachment>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, file_name, mime_type, storage_path, byte_size, created_at
             FROM attachments WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], |row| {
                Ok(Attachment {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    mime_type: row.get(2)?,
                    storage_path: row.get(3)?,
                    byte_size: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .optional()?)
    }

    pub fn get_attachments_by_ids(&self, ids: &[String]) -> Result<Vec<Attachment>> {
        let mut out = Vec::new();
        for id in ids {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(att) = self.get_attachment(trimmed)? {
                out.push(att);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MasterMessage;

    #[test]
    fn test_db_attachments_and_message_event_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-db-test-{}", uuid::Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        let att = Attachment {
            id: "att_test123".to_string(),
            file_name: "screenshot.png".to_string(),
            mime_type: "image/png".to_string(),
            storage_path: "/tmp/att_test123.png".to_string(),
            byte_size: 2048,
            created_at: 1000,
        };
        db.insert_attachment(&att).unwrap();
        let fetched = db
            .get_attachments_by_ids(&["att_test123".to_string()])
            .unwrap();
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0].file_name, "screenshot.png");

        let msg = MasterMessage {
            id: "msg-1".to_string(),
            role: "user".to_string(),
            content: "看下这张截图".to_string(),
            related_task_ids: vec![],
            attachments: vec![att.clone()],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: Some("msg-src-0".to_string()),
            created_at: 2000,
        };
        db.append_master_message(&msg).unwrap();
        let msgs = db.list_master_messages(10).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].attachments.len(), 1);
        assert_eq!(msgs[0].attachments[0].id, "att_test123");
        assert_eq!(msgs[0].quoted_message_id.as_deref(), Some("msg-src-0"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
