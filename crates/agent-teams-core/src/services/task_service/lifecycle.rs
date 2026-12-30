//! Task metadata updates (rename, mode, model, provider), event queries, and terminal lifecycle
//! transitions (`stop_task`, `archive_task`, `unarchive_task`, `delete_task`).

use super::TaskService;
use crate::git;
use crate::models::{normalize_mode, normalize_provider_id, Task, TaskEvent, TaskStatus};
use anyhow::{anyhow, Result};
use std::path::Path;

pub const MAX_TASK_TITLE_CHARS: usize = 120;

/// Normalizes a user-edited task title: collapses whitespace/newlines, rejects empty input,
/// and caps length at `MAX_TASK_TITLE_CHARS`.
pub fn normalize_task_title(raw: &str) -> Result<String> {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Err(anyhow!("任务标题不能为空"));
    }
    let capped: String = collapsed.chars().take(MAX_TASK_TITLE_CHARS).collect();
    Ok(capped)
}

impl TaskService {
    pub fn rename_task(&self, task_id: &str, title: &str) -> Result<Task> {
        let normalized = normalize_task_title(title)?;
        let existing = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if existing.title == normalized {
            return Ok(existing);
        }
        self.db.update_task_title(task_id, &normalized)?;
        let updated = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(updated)
    }

    pub fn update_task_mode(&self, task_id: &str, mode: &str) -> Result<Task> {
        let normalized = normalize_mode(mode);
        self.db.update_task_mode(task_id, normalized)?;
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(task)
    }

    pub fn update_task_model(&self, task_id: &str, model: &str) -> Result<Task> {
        self.db.update_task_model(task_id, model.trim())?;
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(task)
    }

    pub fn update_task_provider(&self, task_id: &str, provider: &str) -> Result<Task> {
        let prev = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev.is_running_or_queued() {
            return Err(anyhow!("任务正在运行中，请先停止后再切换工作 CLI 引擎"));
        }
        let next_prov = normalize_provider_id(provider);
        let prev_prov = normalize_provider_id(&prev.provider);
        if next_prov != prev_prov {
            self.db
                .update_task_provider(task_id, &next_prov, true, true)?;
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "provider_switch",
                None,
                Some(&next_prov),
                &format!(
                    "已切换工作 CLI 引擎：{} -> {}（下次续跑将自动交接上下文）",
                    prev_prov, next_prov
                ),
            ) {
                self.emit_event("task-event", ev);
            }
            self.emit_tasks_changed();
        }
        self.db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))
    }

    pub fn get_task_events(&self, task_id: &str) -> Result<Vec<TaskEvent>> {
        self.db.list_task_events(task_id, 500)
    }

    pub fn stop_task(&self, task_id: &str) -> Result<()> {
        let task_before = self.db.get_task(task_id).ok().flatten();
        self.cancel_task_approvals(task_id);
        let stopped = self.workers.stop(task_id);
        self.stall_alerts.clear(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        if !stopped {
            let updated = self.db.update_task_status_if(
                task_id,
                TaskStatus::LIVE_STATUS_STRS,
                TaskStatus::Stopped.as_str(),
                Some("已手动停止"),
                None,
                None,
                None,
            )?;
            if updated {
                let _ = self.db.append_task_event(
                    task_id,
                    TaskStatus::Stopped.as_str(),
                    None,
                    None,
                    "任务已手动停止",
                );
                self.on_task_terminal_state(
                    task_before.as_ref(),
                    task_id,
                    TaskStatus::Stopped.as_str(),
                    None,
                    true,
                );
                self.emit_tasks_changed();
            }
        }
        Ok(())
    }

    pub fn archive_task(&self, task_id: &str) -> Result<()> {
        // Cancel pending approvals and detach run BEFORE writing archived status
        // so late WorkerEvent::Stopped cannot overwrite it and UI has zero stale cards.
        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.clear_task_run_metrics(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.clear_queued_task_followups(task_id);
        let _ = self.db.update_task_status_if(
            task_id,
            TaskStatus::NON_ARCHIVED_STATUS_STRS,
            TaskStatus::Archived.as_str(),
            None,
            None,
            None,
            None,
        )?;
        let cancel_res = self.scheduler.cancel(task_id);
        for promoted in cancel_res.promoted {
            self.launch_promoted_task(&promoted.task_id);
        }
        self.emit_tasks_changed();
        self.notify_callback_batches_changed();
        Ok(())
    }

    pub fn unarchive_task(&self, task_id: &str) -> Result<()> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let target_status = if task
            .final_summary
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            TaskStatus::Done
        } else {
            TaskStatus::Stopped
        };
        let _ = self.db.update_task_status_if(
            task_id,
            &[TaskStatus::Archived.as_str()],
            target_status.as_str(),
            None,
            None,
            None,
            None,
        )?;
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn delete_task(&self, task_id: &str) -> Result<()> {
        let task_before = self.db.get_task(task_id).ok().flatten();
        if let Some(ref task) = task_before {
            // Pre-evaluate cleanup safety (including optional remote PR merge check) OUTSIDE
            // `project_git_lock` so slow network `gh` calls never stall concurrent project git ops.
            let prechecked_safety = if task.isolation_type == crate::models::ISOLATION_WORKTREE {
                self.db
                    .get_project(&task.project_id)
                    .ok()
                    .flatten()
                    .map(|proj| {
                        git::evaluate_worktree_cleanup_safety(
                            &proj.path,
                            &task.workdir,
                            task.branch_name.as_deref(),
                            task.base_branch.as_deref(),
                            task.pr_url.as_deref(),
                            false,
                        )
                    })
            } else {
                None
            };

            let git_lock = self.project_git_lock(&task.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            // Re-read task inside lock to prevent TOCTOU with concurrent worktree/status mutations
            let locked_task = self
                .db
                .get_task(task_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| task.clone());

            if locked_task.isolation_type == crate::models::ISOLATION_WORKTREE {
                let target_key = git::normalize_workdir_key(&locked_task.workdir);
                let peer_sharing = self
                    .db
                    .list_tasks_for_project(&locked_task.project_id)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|other| {
                        other.id != locked_task.id
                            && git::normalize_workdir_key(&other.workdir) == target_key
                    });

                if let Some(peer) = peer_sharing {
                    // Preserve the worktree for remaining peer task(s) and transfer ownership
                    if peer.isolation_type == "shared" {
                        let _ = self.db.update_task_workdir_and_isolation(
                            &peer.id,
                            "worktree",
                            &peer.workdir,
                            peer.branch_name.as_deref(),
                        );
                    }
                    self.detach_and_stop_task_worker(task_id);
                    self.queued_launches
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(task_id);
                    self.clear_queued_task_followups(task_id);
                    self.cancel_task_approvals(task_id);
                } else {
                    let locally_unmerged = git::worktree_has_unmerged_changes(
                        &locked_task.workdir,
                        locked_task.base_branch.as_deref(),
                    );
                    let safe_via_merged_pr = if locally_unmerged {
                        prechecked_safety.as_ref().is_some_and(|s| {
                            s.safe
                                && s.safe_reason
                                    == Some(crate::models::WorktreeCleanupSafeReason::PrMerged)
                                && !git::is_dirty(&locked_task.workdir)
                                && s.verified_head_sha.as_deref().is_some_and(|expected_head| {
                                    git::head_commit_sha(Path::new(&locked_task.workdir))
                                        .ok()
                                        .as_deref()
                                        == Some(expected_head)
                                })
                        })
                    } else {
                        true
                    };
                    if locally_unmerged && !safe_via_merged_pr {
                        let branch_hint = locked_task.branch_name.as_deref().unwrap_or("worktree");
                        return Err(anyhow!(
                            "该任务的 Worktree ({}) 存在未合并或未提交的代码改动，请先合并或显式清理 Worktree 后再删除任务。",
                            branch_hint
                        ));
                    }
                    self.detach_and_stop_task_worker(task_id);
                    self.queued_launches
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(task_id);
                    self.clear_queued_task_followups(task_id);
                    self.cancel_task_approvals(task_id);
                    if let Ok(Some(project)) = self.db.get_project(&locked_task.project_id) {
                        git::cleanup_worktree(
                            &project.path,
                            &locked_task.workdir,
                            locked_task.branch_name.as_deref(),
                            true,
                        )?;
                    }
                }
            } else {
                self.detach_and_stop_task_worker(task_id);
                self.queued_launches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(task_id);
                self.clear_queued_task_followups(task_id);
                self.cancel_task_approvals(task_id);

                // Clean up dedicated subfolder inside the built-in general workspace when no
                // remaining peer task shares the same subfolder.
                if crate::models::is_builtin_workspace_id(&locked_task.project_id) {
                    let target_key = git::normalize_workdir_key(&locked_task.workdir);
                    let peer_sharing = self
                        .db
                        .list_tasks_for_project(&locked_task.project_id)
                        .unwrap_or_default()
                        .into_iter()
                        .any(|other| {
                            other.id != locked_task.id
                                && git::normalize_workdir_key(&other.workdir) == target_key
                        });
                    if !peer_sharing {
                        if let (Ok(ws_root), Ok(target_dir)) = (
                            std::fs::canonicalize(self.db.workspace_root()),
                            std::fs::canonicalize(&locked_task.workdir),
                        ) {
                            if target_dir != ws_root && target_dir.parent() == Some(ws_root.as_path())
                            {
                                let _ = std::fs::remove_dir_all(&target_dir);
                            }
                        }
                    }
                }
            }
            self.worktree_prep.cleanup_task(task_id);
            self.db.delete_task(task_id)?;
        } else {
            self.detach_and_stop_task_worker(task_id);
            self.queued_launches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(task_id);
            self.cancel_task_approvals(task_id);
            self.worktree_prep.cleanup_task(task_id);
            self.db.delete_task(task_id)?;
        }

        let was_active = task_before.as_ref().map(Task::is_live).unwrap_or(false);
        self.on_task_terminal_state(
            task_before.as_ref(),
            task_id,
            "deleted",
            None,
            was_active,
        );
        self.emit_tasks_changed();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::{Project, Task};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;

    #[test]
    fn test_update_task_provider_clears_session_and_model() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-prov-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("test.db")).unwrap();

        let now = Utc::now().timestamp_millis();
        let proj = Project {
            id: "proj-prov-1".to_string(),
            name: "demo".to_string(),
            path: "/tmp/demo".to_string(),
            description: String::new(),
            default_mode: "turbo".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&proj).unwrap();
        let task = Task {
            id: "t-prov-1".to_string(),
            project_id: proj.id,
            project_name: proj.name,
            title: "Test CLI switch".to_string(),
            prompt: "check code".to_string(),
            status: "done".to_string(),
            mode: "turbo".to_string(),
            model: "gemini-4-hydrogen-low".to_string(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: "/tmp/demo".to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: Some("agy-sess-123".to_string()),
            latest_step_text: "done".to_string(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".to_string()),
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
        };
        db.insert_task(&task).unwrap();

        db.update_task_provider("t-prov-1", "codex", true, true)
            .unwrap();
        let updated = db.get_task("t-prov-1").unwrap().unwrap();
        assert_eq!(updated.provider, "codex");
        assert_eq!(updated.agy_conversation_id, None);
        assert_eq!(updated.model, "");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_delete_task_blocks_on_dirty_worktree_and_preserves_files() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = std::env::temp_dir().join(format!(
            "agent-teams-delete-wt-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("a.txt"), "base\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let db = Arc::new(Database::open(repo_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "del-demo",
            "99990000-dirty",
            "dirty delete test",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let dirty_file = Path::new(&wt.workdir).join("unsaved.txt");
        std::fs::write(&dirty_file, "important uncommitted work\n").unwrap();
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-del".into(),
            name: "del-demo".into(),
            path: repo_str.clone(),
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
            id: "task-del-1".into(),
            project_id: "proj-del".into(),
            project_name: "del-demo".into(),
            title: "Dirty worktree task".into(),
            prompt: "work".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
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

        let res = orch.delete_task("task-del-1");
        assert!(
            res.is_err(),
            "delete_task must refuse when worktree has uncommitted changes"
        );
        assert!(dirty_file.exists(), "dirty worktree file must be preserved");
        assert!(
            db.get_task("task-del-1").unwrap().is_some(),
            "task record must remain intact when deletion is blocked"
        );

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&repo_dir);
    }

    #[tokio::test]
    async fn test_rename_task_normalizes_and_persists() {
        let dir = std::env::temp_dir().join(format!("agent-teams-rename-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let host = Arc::new(crate::host::NoopHostBridge);
        let orch = Orchestrator::new(Arc::clone(&db), host, tokio::runtime::Handle::current());

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p-rename".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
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
            id: "t-rename".into(),
            project_id: "p-rename".into(),
            project_name: "demo".into(),
            title: "初始标题".into(),
            prompt: "prompt".into(),
            status: "done".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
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

        assert!(orch.rename_task("t-rename", "   \n\t  ").is_err());
        assert!(orch.rename_task("non-existent", "New Title").is_err());

        let updated = orch
            .rename_task("t-rename", "  修复 cbdc-tool\n并验证  Stage 11-12  ")
            .unwrap();
        assert_eq!(updated.title, "修复 cbdc-tool 并验证 Stage 11-12");
        assert_eq!(
            db.get_task("t-rename").unwrap().unwrap().title,
            "修复 cbdc-tool 并验证 Stage 11-12"
        );

        let long_title = "a".repeat(MAX_TASK_TITLE_CHARS + 30);
        let capped = orch.rename_task("t-rename", &long_title).unwrap();
        assert_eq!(capped.title.chars().count(), MAX_TASK_TITLE_CHARS);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_archive_task_clears_pending_run_metrics() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-archive-metrics-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p-arch".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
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
            id: "t-arch".into(),
            project_id: "p-arch".into(),
            project_name: "demo".into(),
            title: "Archive clears metrics".into(),
            prompt: "work".into(),
            status: TaskStatus::Running.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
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

        // Simulate a running retried task with recorded stall metrics, then archive directly.
        orch.task_service.mark_task_next_run_retry("t-arch");
        orch.task_service.record_task_run_started("t-arch");
        orch.task_service.record_task_stall("t-arch", false);
        orch.archive_task("t-arch").unwrap();

        // Archived task must have zero residual metrics so a later unarchive+run starts clean.
        assert!(
            orch.task_service.take_task_run_metrics("t-arch").is_none(),
            "archive_task must clear pending task_run_metrics"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
