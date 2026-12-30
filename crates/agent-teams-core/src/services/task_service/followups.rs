//! Non-interrupting queued task follow-ups: enqueue while running, cancel, send immediately,
//! and automatic drain on turn completion.

use super::TaskService;
use crate::attachments;
use crate::logging;
use crate::models::{QueuedTaskFollowup, Task, TaskQueuedFollowupsEvent, TaskStatus};
use anyhow::{anyhow, Result};
use chrono::Utc;
use uuid::Uuid;

impl TaskService {
    pub fn list_queued_task_followups(&self, task_id: &str) -> Vec<QueuedTaskFollowup> {
        self.queued_followups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task_id)
            .cloned()
            .unwrap_or_default()
    }

    fn emit_task_queued_followups(&self, task_id: &str, items: Vec<QueuedTaskFollowup>) {
        self.emit_event(
            "task-queued-followups",
            TaskQueuedFollowupsEvent {
                task_id: task_id.to_string(),
                items,
            },
        );
    }

    pub(super) fn clear_queued_task_followups(&self, task_id: &str) {
        let removed = self
            .queued_followups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        if removed.is_some() {
            self.emit_task_queued_followups(task_id, Vec::new());
        }
    }

    /// Queues a follow-up instruction for a running/queued task without interrupting its
    /// active execution turn. If the task has already settled into an idle state (`done`,
    /// `stopped`, `error`, `waiting_input`, `standby`), dispatches immediately via `send_to_task`
    /// so the user's message is never stranded in a queue.
    pub fn queue_task_followup(
        &self,
        task_id: &str,
        message: String,
        attachment_ids: Vec<String>,
    ) -> Result<Vec<QueuedTaskFollowup>> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.has_status(TaskStatus::Archived) {
            return Err(anyhow!("归档任务已封存，请先取消归档后再继续发送指令"));
        }
        let trimmed_msg = message.trim().to_string();
        let capped_attachments: Vec<String> = attachment_ids
            .into_iter()
            .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
            .collect();
        if trimmed_msg.is_empty() && capped_attachments.is_empty() {
            return Err(anyhow!("追问内容不能为空"));
        }

        if !task.is_running_or_queued() {
            let _ = self.send_to_task(
                task_id,
                trimmed_msg,
                None,
                None,
                None,
                false,
                capped_attachments,
            )?;
            return Ok(self.list_queued_task_followups(task_id));
        }

        let item = QueuedTaskFollowup {
            id: Uuid::new_v4().to_string(),
            task_id: task_id.to_string(),
            message: trimmed_msg,
            attachment_ids: capped_attachments,
            created_at: Utc::now().timestamp_millis(),
        };
        let snapshot = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = map.entry(task_id.to_string()).or_default();
            entry.push(item);
            entry.clone()
        };
        self.emit_task_queued_followups(task_id, snapshot.clone());
        Ok(snapshot)
    }

    /// Removes a single queued follow-up item before it executes.
    pub fn cancel_queued_task_followup(
        &self,
        task_id: &str,
        followup_id: &str,
    ) -> Vec<QueuedTaskFollowup> {
        let snapshot = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(items) = map.get_mut(task_id) {
                items.retain(|it| it.id != followup_id);
                if items.is_empty() {
                    map.remove(task_id);
                    Vec::new()
                } else {
                    items.clone()
                }
            } else {
                Vec::new()
            }
        };
        self.emit_task_queued_followups(task_id, snapshot.clone());
        snapshot
    }

    fn merge_queued_items(items: Vec<QueuedTaskFollowup>) -> (String, Vec<String>) {
        let mut msg_parts: Vec<String> = Vec::new();
        let mut att_ids: Vec<String> = Vec::new();
        for item in items {
            let trimmed = item.message.trim();
            if !trimmed.is_empty() {
                msg_parts.push(trimmed.to_string());
            }
            for att in item.attachment_ids {
                if !att_ids.contains(&att)
                    && att_ids.len() < attachments::MAX_ATTACHMENTS_PER_MESSAGE
                {
                    att_ids.push(att);
                }
            }
        }
        (msg_parts.join("\n\n"), att_ids)
    }

    /// Immediately interrupts the task's current run (if active) and dispatches the
    /// selected queued follow-up (or all queued follow-ups when `followup_id` is `None`).
    pub fn send_queued_task_followup_now(
        &self,
        task_id: &str,
        followup_id: Option<&str>,
    ) -> Result<Task> {
        let (to_send, remaining) = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match followup_id {
                Some(target_id) => {
                    let mut picked = Vec::new();
                    let rem = if let Some(items) = map.get_mut(task_id) {
                        if let Some(pos) = items.iter().position(|it| it.id == target_id) {
                            picked.push(items.remove(pos));
                        }
                        if items.is_empty() {
                            map.remove(task_id);
                            Vec::new()
                        } else {
                            items.clone()
                        }
                    } else {
                        Vec::new()
                    };
                    (picked, rem)
                }
                None => {
                    let drained = map.remove(task_id).unwrap_or_default();
                    (drained, Vec::new())
                }
            }
        };

        self.emit_task_queued_followups(task_id, remaining);
        if to_send.is_empty() {
            return Err(anyhow!("未找到可立即发送的待发追问指令"));
        }
        let (merged_message, merged_attachments) = Self::merge_queued_items(to_send);
        self.send_to_task(
            task_id,
            merged_message,
            None,
            None,
            None,
            false,
            merged_attachments,
        )
    }

    /// Atomically drains any queued follow-ups for `task_id` upon turn completion and
    /// launches the next turn seamlessly in the same CLI session.
    /// Returns `true` when a follow-up turn was launched (so the caller skips intermediate
    /// completion notifications/callbacks).
    pub(crate) fn drain_queued_followups_if_any(&self, task_id: &str) -> bool {
        let drained = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(task_id).unwrap_or_default()
        };
        if drained.is_empty() {
            return false;
        }
        self.emit_task_queued_followups(task_id, Vec::new());
        let (merged_message, merged_attachments) = Self::merge_queued_items(drained);
        match self.send_to_task(
            task_id,
            merged_message,
            None,
            None,
            None,
            false,
            merged_attachments,
        ) {
            Ok(_) => {
                logging::info(
                    "task-queue",
                    &format!("任务 {} 本轮完成后已自动续跑排队追问", task_id),
                );
                true
            }
            Err(e) => {
                logging::warn(
                    "task-queue",
                    &format!("任务 {} 自动续跑排队追问失败: {}", task_id, e),
                );
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::models::{Project, Task};
    use crate::orchestrator::Orchestrator;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_queued_task_followups_queue_cancel_merge_and_archive_cleanup() {
        let dir = std::env::temp_dir().join(format!("baton-qf-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let host = Arc::new(crate::host::NoopHostBridge);
        let orch = Orchestrator::new(Arc::clone(&db), host, tokio::runtime::Handle::current());

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p-qf".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        db.insert_task(&Task {
            id: "t-qf".into(),
            project_id: "p-qf".into(),
            project_name: "demo".into(),
            title: "long deployment".into(),
            prompt: "deploy".into(),
            status: "running".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "running".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        // Empty message without attachments is rejected
        assert!(orch
            .queue_task_followup("t-qf", "   ".into(), vec![])
            .is_err());

        // Queue 3 follow-ups while running (task status remains untouched `running`)
        let q1 = orch
            .queue_task_followup("t-qf", "第一步：查日志".into(), vec!["att-1".into()])
            .unwrap();
        assert_eq!(q1.len(), 1);
        let q2 = orch
            .queue_task_followup("t-qf", "第二步：顺便跑测试".into(), vec!["att-2".into()])
            .unwrap();
        assert_eq!(q2.len(), 2);
        let q3 = orch
            .queue_task_followup(
                "t-qf",
                "第三步：更新 README".into(),
                vec!["att-1".into(), "att-3".into()],
            )
            .unwrap();
        assert_eq!(q3.len(), 3);
        assert_eq!(db.get_task("t-qf").unwrap().unwrap().status, "running");

        // Cancel middle item
        let after_cancel = orch.cancel_queued_task_followup("t-qf", &q2[1].id);
        assert_eq!(after_cancel.len(), 2);
        assert_eq!(after_cancel[0].message, "第一步：查日志");
        assert_eq!(after_cancel[1].message, "第三步：更新 README");

        // Merge helper combines messages in order and deduplicates attachment IDs
        let (merged_msg, merged_atts) = TaskService::merge_queued_items(after_cancel);
        assert_eq!(merged_msg, "第一步：查日志\n\n第三步：更新 README");
        assert_eq!(merged_atts, vec!["att-1".to_string(), "att-3".to_string()]);

        // Archiving task clears any remaining queued followups and blocks new queues
        orch.archive_task("t-qf").unwrap();
        assert!(orch.list_queued_task_followups("t-qf").is_empty());
        assert!(orch
            .queue_task_followup("t-qf", "should fail".into(), vec![])
            .is_err());

        // Interrupting / detaching a worker via detach_and_stop_task_worker MUST emit
        // `task-stream { active: false, text: "" }` so stale live output from a steered
        // run never stays stuck at the bottom of the next turn.
        struct CaptureBridge {
            events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
        }
        impl crate::host::HostBridge for CaptureBridge {
            fn emit_event(&self, event: &str, payload: serde_json::Value) {
                self.events
                    .lock()
                    .unwrap()
                    .push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }
        let capture = Arc::new(CaptureBridge {
            events: std::sync::Mutex::new(Vec::new()),
        });
        let orch2 = Orchestrator::new(
            Arc::clone(&db),
            capture.clone(),
            tokio::runtime::Handle::current(),
        );
        orch2.task_service.detach_and_stop_task_worker("t-qf");
        let emitted = capture.events.lock().unwrap().clone();
        assert!(
            emitted.iter().any(|(name, payload)| {
                name == "task-stream"
                    && payload.get("taskId").and_then(|v| v.as_str()) == Some("t-qf")
                    && payload.get("active").and_then(|v| v.as_bool()) == Some(false)
                    && payload.get("text").and_then(|v| v.as_str()) == Some("")
            }),
            "expected detach_and_stop_task_worker to clear live task-stream, got: {:?}",
            emitted
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
