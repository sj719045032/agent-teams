//! Task follow-up messaging (`send_to_task`), verification retry follow-up, team handoff
//! wakeup (`wake_task_for_team_handoff`), and cross-engine task resume (`resume_task`).

use super::{QueuedLaunchSpec, TaskService};
use crate::attachments;
use crate::git;
use crate::models::{normalize_mode, normalize_provider_id, Task, TaskStatus, TeamStatus};
use crate::services::team_service::build_team_member_preamble_for_db;
use anyhow::{anyhow, Result};

impl TaskService {
    #[allow(clippy::too_many_arguments)]
    pub fn send_to_task(
        &self,
        task_id: &str,
        message: String,
        override_mode: Option<String>,
        override_model: Option<String>,
        override_provider: Option<String>,
        force_skip_permissions: bool,
        attachment_ids: Vec<String>,
    ) -> Result<Task> {
        self.send_to_task_inner(
            task_id,
            message,
            override_mode,
            override_model,
            override_provider,
            force_skip_permissions,
            attachment_ids,
            true,
            true,
        )
    }

    /// Internal self-heal follow-up invoked by deterministic post-task verification or CI retries:
    /// preserves `verify_retries_used` so retry budgets are strictly enforced, and keeps the
    /// runtime repair prompt transient (`persist_followup_event = false`) per `AGENTS.md §1.3`.
    pub(crate) fn send_to_task_for_verify_retry(
        &self,
        task_id: &str,
        message: String,
    ) -> Result<Task> {
        self.mark_task_next_run_retry(task_id);
        let res = self.send_to_task_inner(
            task_id,
            message,
            None,
            None,
            None,
            false,
            vec![],
            false,
            false,
        );
        if res.is_err() {
            self.clear_task_run_metrics(task_id);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn send_to_task_inner(
        &self,
        task_id: &str,
        message: String,
        override_mode: Option<String>,
        override_model: Option<String>,
        override_provider: Option<String>,
        force_skip_permissions: bool,
        attachment_ids: Vec<String>,
        reset_verify_retries: bool,
        persist_followup_event: bool,
    ) -> Result<Task> {
        let prev_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev_task.has_status(TaskStatus::Archived) {
            return Err(anyhow!("归档任务已封存，请先取消归档后再继续发送指令"));
        }
        let prev_task = self.ensure_worktree_for_cleaned_task(&prev_task)?;
        if reset_verify_retries {
            self.verification_service
                .enforce_send_to_task_delivery_gate(&prev_task, &message)
                .map_err(|e| anyhow!("{}", e))?;
        }
        if reset_verify_retries && prev_task.verify_retries_used > 0 {
            let _ = self.db.reset_task_verify_retries(task_id);
        }

        let resolved_attachments = self.db.get_attachments_by_ids(
            &attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.stall_alerts.clear(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        // Handle provider switching (handoff across CLIs: agy <-> codex <-> claude)
        let mut provider_switched = false;
        let prev_prov = normalize_provider_id(&prev_task.provider);
        if let Some(raw_prov) = override_provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let next_prov = normalize_provider_id(raw_prov);
            if next_prov != prev_prov {
                provider_switched = true;
                let clear_model = override_model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none();
                self.db
                    .update_task_provider(task_id, &next_prov, true, clear_model)?;
                if let Ok(ev) = self.db.append_task_event(
                    task_id,
                    "provider_switch",
                    None,
                    Some(&next_prov),
                    &format!("切换工作 CLI 引擎：{} -> {}", prev_prov, next_prov),
                ) {
                    self.emit_event("task-event", ev);
                }
            }
        }

        // Persist updated mode into SQLite BEFORE spawning!
        if let Some(m) = override_mode {
            let normalized = normalize_mode(&m);
            if normalized != prev_task.mode {
                self.db.update_task_mode(task_id, normalized)?;
                if let Ok(ev) = self.db.append_task_event(
                    task_id,
                    "mode_upgrade",
                    None,
                    Some(normalized),
                    &format!("权限模式已切换：{} → {}", prev_task.mode, normalized),
                ) {
                    self.emit_event("task-event", ev);
                }
            }
        } else if force_skip_permissions {
            // Approving permissions upgrades the task to turbo cleanly so it won't stall again
            self.db.update_task_mode(task_id, "turbo")?;
        }

        if let Some(mdl) = override_model {
            self.db.update_task_model(task_id, mdl.trim())?;
        }

        let base_msg = if message.trim().is_empty() && !resolved_attachments.is_empty() {
            "请查看我新附带的图片并结合上下文继续处理。".to_string()
        } else {
            message
        };

        // When handing off to a different CLI OR resuming a task with no saved CLI session
        // (e.g. crashed/restarted mid-handshake or cold standby start), rebuild compact mission
        // + team preamble context so the worker never loses its role or original prompt.
        let cold_restart = prev_task.agy_conversation_id.is_none();
        let needs_handoff_context = provider_switched || cold_restart;
        let mut worker_prompt = if needs_handoff_context {
            let prior = prev_task
                .final_summary
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&prev_task.latest_step_text);
            let prior_short: String = prior.chars().take(1200).collect();
            let orig_prompt_short: String = prev_task.prompt.chars().take(1600).collect();
            format!(
                "<CLI_HANDOFF_CONTEXT>\n任务标题：{}\n原始目标：{}\n上一阶段进度/结论：{}\n</CLI_HANDOFF_CONTEXT>\n\n{}",
                prev_task.title, orig_prompt_short, prior_short, base_msg
            )
        } else {
            base_msg.clone()
        };
        if cold_restart {
            if let Some(ref tid) = prev_task.team_id {
                let preamble = build_team_member_preamble_for_db(
                    &self.db,
                    tid,
                    &prev_task.id,
                    &prev_task.member_name,
                );
                if !preamble.is_empty() {
                    worker_prompt = format!("{}\n\n{}", preamble, worker_prompt);
                }
            }
        }

        // Keep team state machine synchronized when resuming/messaging any member of a paused/completed team
        // (guarded by team_lock + CAS so concurrent `disband_team` can never be flipped back to `active`).
        if let Some(ref tid) = prev_task.team_id {
            let reactivated = {
                let t_lock = self.team_lock(tid);
                let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(Some(team)) = self.db.get_team(tid) {
                    if team.is_resumable() {
                        self.db
                            .update_team_status_if(tid, &team.status, TeamStatus::Active.as_str())
                            .unwrap_or(false)
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if reactivated {
                self.emit_teams_changed();
            }
        }

        if persist_followup_event {
            if let Ok(ev) = self.db.append_task_event_with_attachments(
                task_id,
                "followup",
                None,
                Some("user_input"),
                &format!("追问/批复：{}", base_msg),
                &resolved_attachments,
            ) {
                self.emit_event("task-event", ev);
            }
        }

        let att_paths: Vec<String> = resolved_attachments
            .iter()
            .map(|a| a.storage_path.clone())
            .collect();
        self.schedule_and_launch_task_run(
            task_id,
            "收到新指令，继续执行中...",
            "追问启动子 Agent 失败",
            QueuedLaunchSpec {
                prompt: worker_prompt,
                force_skip_permissions,
                attachment_paths: att_paths,
                native_team: false,
            },
        )
    }

    /// Wakes a team member to process unread board messages:
    /// - Persists a clean `team_handoff` domain event (pure Markdown, zero XML prompt wrappers)
    /// - Dynamically passes `<TEAM_BOARD_UPDATE>` only transiently to the worker CLI process.
    pub fn wake_task_for_team_handoff(
        &self,
        task_id: &str,
        clean_board_markdown: String,
        cli_prompt_with_xml: String,
    ) -> Result<Task> {
        let prev = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev.has_status(TaskStatus::Archived) {
            return Err(anyhow!("归档成员任务已封存，无法唤醒交接"));
        }

        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.stall_alerts.clear(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        if let Ok(ev) = self.db.append_task_event(
            task_id,
            "team_handoff",
            None,
            Some("team_board"),
            &clean_board_markdown,
        ) {
            self.emit_event("task-event", ev);
        }

        self.schedule_and_launch_task_run(
            task_id,
            "收到小队交接，继续执行中...",
            "小队交接唤醒失败",
            QueuedLaunchSpec {
                prompt: cli_prompt_with_xml,
                force_skip_permissions: false,
                attachment_paths: vec![],
                native_team: false,
            },
        )
    }

    /// Backend-owned task resume / cross-engine handoff (stays within the same `Task`).
    ///
    /// - Persists a clean `engine_handoff` (when switching engines) or `followup` domain event
    ///   without polluting `task_events` with LLM XML wrappers.
    /// - Dynamically builds `<RESUME_HANDOFF_CONTEXT>` (original prompt + prior summary/error +
    ///   current worktree diff summary) transiently only when invoking the CLI process.
    pub fn resume_task(
        &self,
        task_id: &str,
        message: Option<String>,
        override_provider: Option<String>,
        override_model: Option<String>,
    ) -> Result<Task> {
        let prev_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev_task.has_status(TaskStatus::Archived) {
            return Err(anyhow!("归档任务已封存，请先取消归档后再续跑"));
        }
        let prev_task = self.ensure_worktree_for_cleaned_task(&prev_task)?;
        let is_retry_resume =
            prev_task.has_status(TaskStatus::Error) || prev_task.has_status(TaskStatus::Stopped);

        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.stall_alerts.clear(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        let prev_prov = normalize_provider_id(&prev_task.provider);
        let mut target_prov = prev_prov.clone();
        let mut provider_switched = false;

        if let Some(raw_prov) = override_provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let next_prov = normalize_provider_id(raw_prov);
            if next_prov != prev_prov {
                provider_switched = true;
                target_prov = next_prov.clone();
                let clear_model = override_model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none();
                self.db
                    .update_task_provider(task_id, &next_prov, true, clear_model)?;
            }
        }

        if let Some(mdl) = override_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.db.update_task_model(task_id, mdl)?;
        }

        let user_note = message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let default_instruction = if provider_switched {
            format!(
                "已由 {} 切换至 {} 接力续跑，请结合已有进展与工作区改动继续完成任务。",
                prev_prov, target_prov
            )
        } else {
            "请从上次中断处继续完成任务。".to_string()
        };

        // 1. Persist clean domain event (Events != Prompts)
        if provider_switched {
            let clean_event = match &user_note {
                Some(note) => format!("换引擎续跑（{} → {}）：{}", prev_prov, target_prov, note),
                None => format!("换引擎续跑（{} → {}）", prev_prov, target_prov),
            };
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "engine_handoff",
                None,
                Some(&format!("{}->{}", prev_prov, target_prov)),
                &clean_event,
            ) {
                self.emit_event("task-event", ev);
            }
        } else {
            let clean_event = user_note
                .clone()
                .unwrap_or_else(|| "从中断处继续执行".to_string());
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "followup",
                None,
                Some("user_input"),
                &format!("续跑：{}", clean_event),
            ) {
                self.emit_event("task-event", ev);
            }
        }

        // 2. Dynamically assemble transient CLI handoff prompt (never persisted to task_events)
        let needs_handoff_context = provider_switched
            || prev_task.agy_conversation_id.is_none()
            || prev_task.has_status(TaskStatus::Error);
        let cli_prompt = build_resume_handoff_prompt(
            &prev_task,
            needs_handoff_context,
            user_note,
            default_instruction,
        );

        let step = if provider_switched {
            format!("已切换至 {} 引擎续跑中...", target_prov)
        } else {
            "正在恢复任务执行...".to_string()
        };
        if is_retry_resume {
            self.mark_task_next_run_retry(task_id);
        }
        let res = self.schedule_and_launch_task_run(
            task_id,
            &step,
            "续跑启动子 Agent 失败",
            QueuedLaunchSpec {
                prompt: cli_prompt,
                force_skip_permissions: false,
                attachment_paths: vec![],
                native_team: false,
            },
        );
        if res.is_err() && is_retry_resume {
            self.clear_task_run_metrics(task_id);
        }
        res
    }
}

fn build_resume_handoff_prompt(
    prev_task: &Task,
    needs_handoff_context: bool,
    user_note: Option<String>,
    default_instruction: String,
) -> String {
    if !needs_handoff_context {
        return user_note.unwrap_or(default_instruction);
    }

    let mut ctx_parts = vec![
        format!("任务标题：{}", prev_task.title),
        format!(
            "原始目标：{}",
            prev_task.prompt.chars().take(800).collect::<String>()
        ),
    ];
    if let Some(summary) = prev_task
        .final_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ctx_parts.push(format!(
            "上一阶段结论：{}",
            summary.chars().take(1200).collect::<String>()
        ));
    } else if !prev_task.latest_step_text.trim().is_empty() {
        ctx_parts.push(format!("上一阶段进度：{}", prev_task.latest_step_text.trim()));
    }
    if let Some(err) = prev_task
        .error_message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ctx_parts.push(format!(
            "上一任报错信息：{}",
            err.chars().take(600).collect::<String>()
        ));
    }
    if let Ok(diff) = git::get_diff(
        &prev_task.workdir,
        prev_task.base_branch.as_deref(),
        &prev_task.isolation_type,
    ) {
        if !diff.files.is_empty() {
            let file_list = diff
                .files
                .iter()
                .take(15)
                .map(|f| format!("{} (+{} -{})", f.path, f.additions, f.deletions))
                .collect::<Vec<_>>()
                .join(", ");
            ctx_parts.push(format!(
                "当前工作区已有改动（{} 个文件，+{} -{}）：{}",
                diff.files.len(),
                diff.total_additions,
                diff.total_deletions,
                file_list
            ));
        }
    }
    let instruction = user_note.unwrap_or(default_instruction);
    format!(
        "<RESUME_HANDOFF_CONTEXT>\n{}\n</RESUME_HANDOFF_CONTEXT>\n\n{}",
        ctx_parts.join("\n"),
        instruction
    )
}

#[cfg(test)]
mod tests {
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::{Project, Task};
    use crate::orchestrator::Orchestrator;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_send_to_task_launch_failure_rolls_back_and_releases_scheduler_slot() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!(
            "agent-teams-rollback-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-rb".into(),
            name: "rb".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-rb-1".into(),
            project_id: "proj-rb".into(),
            project_name: "rb".into(),
            title: "Rollback test".into(),
            prompt: "do work".into(),
            status: "stopped".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "unsupported-custom-cli".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "stopped".into(),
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
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        let err = orch.send_to_task(
            "task-rb-1",
            "continue".into(),
            None,
            None,
            None,
            false,
            vec![],
        );
        assert!(
            err.is_err(),
            "unsupported custom provider must fail to launch"
        );

        let after = db.get_task("task-rb-1").unwrap().unwrap();
        assert_eq!(
            after.status, "error",
            "status must roll back from running to error"
        );
        assert!(
            after
                .error_message
                .as_deref()
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            "error_message must be recorded on launch rollback"
        );
        assert_eq!(
            orch.scheduler.snapshot().running_count,
            0,
            "scheduler slot must be released on launch failure"
        );

        // Verify `send_to_task_for_verify_retry` keeps self-heal prompts transient and NEVER
        // persists them as `followup`/`user_input` in `task_events` (`AGENTS.md §1.3`).
        let events_before = db.list_task_events("task-rb-1", 50).unwrap();
        let followup_count_before = events_before
            .iter()
            .filter(|e| e.event_type == "followup")
            .count();
        let _ = orch
            .task_service
            .send_to_task_for_verify_retry("task-rb-1", "TRANSIENT_SELF_HEAL_PROMPT".into());
        let events_after = db.list_task_events("task-rb-1", 50).unwrap();
        let followup_count_after = events_after
            .iter()
            .filter(|e| e.event_type == "followup")
            .count();
        assert_eq!(
            followup_count_after, followup_count_before,
            "verify/CI self-heal retries must never persist prompt as followup/user_input"
        );
        assert!(
            !events_after
                .iter()
                .any(|e| e.content.contains("TRANSIENT_SELF_HEAL_PROMPT")),
            "transient self-heal prompt must never leak into persisted task_events"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
