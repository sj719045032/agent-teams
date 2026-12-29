use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::master::TaskStreamEvent;
use crate::models::{
    CreatePrResult, DiffResult, MergeResult, PushBranchResult, TaskGitContext,
};
use crate::recovery::{self, WorktreeGcReport};
use crate::scheduler::TaskScheduler;
use crate::services::approval_service::ApprovalService;
use crate::services::backlog_service::BacklogService;
use crate::services::verification_service::VerificationService;
use crate::services::KeyedLockMap;
use crate::worker::WorkerPool;
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct GitService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    scheduler: Arc<TaskScheduler>,
    workers: Arc<WorkerPool>,
    approval_service: Arc<ApprovalService>,
    backlog_service: Arc<BacklogService>,
    verification_service: Arc<VerificationService>,
    project_git_locks: Arc<KeyedLockMap>,
    worktrees_root: PathBuf,
}

impl GitService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Arc<Database>,
        host: Arc<dyn HostBridge>,
        scheduler: Arc<TaskScheduler>,
        workers: Arc<WorkerPool>,
        approval_service: Arc<ApprovalService>,
        backlog_service: Arc<BacklogService>,
        verification_service: Arc<VerificationService>,
        project_git_locks: Arc<KeyedLockMap>,
        worktrees_root: PathBuf,
    ) -> Self {
        Self {
            db,
            host,
            scheduler,
            workers,
            approval_service,
            backlog_service,
            verification_service,
            project_git_locks,
            worktrees_root,
        }
    }

    fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            emit_serialized(self.host.as_ref(), "task-updated", &task);
        }
    }

    fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            emit_serialized(self.host.as_ref(), "tasks-updated", &tasks);
        }
    }

    fn detach_and_stop_task_worker(&self, task_id: &str) {
        self.workers.detach_and_stop(task_id);
        emit_serialized(
            self.host.as_ref(),
            "task-stream",
            &TaskStreamEvent {
                task_id: task_id.to_string(),
                active: false,
                text: String::new(),
            },
        );
    }

    fn worktrees_root(&self) -> &Path {
        &self.worktrees_root
    }

    pub fn get_task_git_context(&self, task_id: &str) -> Result<TaskGitContext> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;

        let repo_dir = if std::path::Path::new(&project.path).exists()
            && git::is_git_repo(&project.path)
        {
            project.path.as_str()
        } else {
            task.workdir.as_str()
        };

        Ok(git::inspect_git_context(
            repo_dir,
            task.branch_name.as_deref(),
            task.base_branch.as_deref(),
            task.pr_url.as_deref(),
        ))
    }

    pub fn get_task_diff(&self, task_id: &str) -> Result<DiffResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if !task.tracks_code_diff() {
            if task.diff_files_count != 0 || task.diff_additions != 0 || task.diff_deletions != 0 {
                let _ = self.db.update_task_diff_stats(task_id, 0, 0, 0);
                self.emit_task_updated(task_id);
            }
            return Ok(DiffResult {
                files: vec![],
                total_additions: 0,
                total_deletions: 0,
                raw_diff: String::new(),
                branch: task.branch_name.unwrap_or_default(),
                is_git_repo: git::is_git_repo(&task.workdir),
            });
        }
        let diff = git::get_diff(
            &task.workdir,
            task.base_branch.as_deref(),
            &task.isolation_type,
        )?;
        let _ = self.db.update_task_diff_stats(
            task_id,
            diff.files.len() as i64,
            diff.total_additions,
            diff.total_deletions,
        );
        self.emit_task_updated(task_id);
        Ok(diff)
    }

    pub fn create_task_pr(
        &self,
        task_id: &str,
        title: Option<&str>,
        body: Option<&str>,
        draft: bool,
        base_branch: Option<&str>,
    ) -> Result<CreatePrResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.isolation_type != "worktree" {
            return Err(anyhow!(
                "该任务未运行在独立 Worktree 分支上，无法一键推送创建 PR。"
            ));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;
        let branch = task
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("任务没有记录独立特性分支名，无法创建 PR。"))?;
        let base = base_branch
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                task.base_branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| git::detect_default_base_branch(&project.path));

        let resolved_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| task.title.trim());
        let resolved_title = if resolved_title.is_empty() {
            branch
        } else {
            resolved_title
        };

        let resolved_body = match body.map(str::trim).filter(|s| !s.is_empty()) {
            Some(custom) => custom.to_string(),
            None => match task
                .final_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(summary) => {
                    format!("## Summary\n\n{}\n\n---\n_Created via Baton_", summary)
                }
                None => format!(
                    "## Summary\n\n{}\n\n---\n_Created via Baton_",
                    resolved_title
                ),
            },
        };

        // Hold project_git_lock ONLY during fast local verification + worktree commit/validation;
        // release BEFORE slow network `git push` / `gh pr create`.
        let prepared = {
            let git_lock = self.project_git_locks.get(&task.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
            if !draft {
                if let Err(reason) = self
                    .verification_service
                    .enforce_verification_gate(task_id, &project)
                {
                    let _ = self.db.record_audit_log(
                        Some(task_id),
                        "task_pr",
                        branch,
                        "rejected",
                        &reason,
                    );
                    return Err(anyhow!("{}", reason));
                }
            }
            git::prepare_worktree_for_pr(&task.workdir, &base, branch, resolved_title)?
        };
        let res = git::execute_pr_push_and_create(&task.workdir, prepared, &resolved_body, draft)?;
        if !res.used_fallback_url
            && (res.pr_url.starts_with("https://") || res.pr_url.starts_with("http://"))
        {
            let _ = self.db.update_task_pr_url(task_id, Some(&res.pr_url));
            self.backlog_service
                .complete_items_for_delivered_entity(Some(task_id), task.team_id.as_deref());
        }
        let _ = self.db.append_task_event(
            task_id,
            "pr",
            None,
            None,
            &format!("{} ({})", res.message, res.pr_url),
        );
        self.emit_task_updated(task_id);
        Ok(res)
    }

    pub fn update_task_pr(
        &self,
        task_id: &str,
        commit_message: Option<&str>,
    ) -> Result<PushBranchResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.isolation_type != "worktree" {
            return Err(anyhow!(
                "该任务未运行在独立 Worktree 分支上，无法执行 PR 更新推送。"
            ));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;
        let branch = task
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("任务没有记录独立特性分支名，无法推送更新。"))?;
        let base = task
            .base_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| git::detect_default_base_branch(&project.path));

        // Hold project_git_lock ONLY during local commit/validation; release before network push.
        let prepared = {
            let git_lock = self.project_git_locks.get(&task.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
            git::prepare_worktree_branch_update(&task.workdir, &base, branch, commit_message)?
        };
        let res = git::execute_worktree_branch_update_push(&task.workdir, prepared)?;
        let _ = self
            .db
            .append_task_event(task_id, "push", None, None, &res.message);
        self.emit_task_updated(task_id);
        Ok(res)
    }

    pub fn merge_task_worktree(&self, task_id: &str) -> Result<MergeResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.isolation_type != "worktree" {
            return Err(anyhow!("该任务直接在主目录运行，无需合并 worktree"));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;
        let branch = task
            .branch_name
            .as_deref()
            .ok_or_else(|| anyhow!("任务没有记录分支名"))?;
        let base = task
            .base_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| git::detect_default_base_branch(&project.path));

        let git_lock = self.project_git_locks.get(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(reason) = self
            .verification_service
            .enforce_verification_gate(task_id, &project)
        {
            let _ = self.db.record_audit_log(
                Some(task_id),
                "task_merge",
                branch,
                "rejected",
                &reason,
            );
            return Err(anyhow!("{}", reason));
        }
        let res = git::merge_worktree(&project.path, &task.workdir, branch, &base, &task.title)?;
        if res.success {
            self.backlog_service
                .complete_items_for_delivered_entity(Some(task_id), task.team_id.as_deref());
        }
        let _ = self
            .db
            .append_task_event(task_id, "merge", None, None, &res.message);
        self.emit_task_updated(task_id);
        Ok(res)
    }

    pub fn push_task_branch(&self, task_id: &str) -> Result<PushBranchResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;

        let target_dir = if task.isolation_type == "worktree"
            && std::path::Path::new(&task.workdir).exists()
        {
            task.workdir.clone()
        } else {
            project.path.clone()
        };

        // Hold project_git_lock ONLY for local cleanliness/branch check; release before network push.
        let prepared = {
            let git_lock = self.project_git_locks.get(&task.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
            git::prepare_current_branch_push(&target_dir)?
        };
        let res = git::execute_current_branch_push(&target_dir, prepared)?;
        let _ = self
            .db
            .append_task_event(task_id, "push", None, None, &res.message);
        self.emit_task_updated(task_id);
        Ok(res)
    }

    pub fn cleanup_task_worktree<F>(
        &self,
        task_id: &str,
        delete_branch: bool,
        on_promoted: F,
    ) -> Result<String>
    where
        F: Fn(&str),
    {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.isolation_type != "worktree" {
            return Err(anyhow!("该任务不是 worktree 隔离任务"));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;

        let git_lock = self.project_git_locks.get(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        let target_key = git::normalize_workdir_key(&task.workdir);
        let project_tasks = self
            .db
            .list_tasks_for_project(&task.project_id)
            .unwrap_or_default();
        let peer_same_workdir: Vec<_> = project_tasks
            .into_iter()
            .filter(|other| {
                other.id != task_id && git::normalize_workdir_key(&other.workdir) == target_key
            })
            .collect();
        if peer_same_workdir
            .iter()
            .any(|other| matches!(other.status.as_str(), "running" | "queued" | "waiting_input"))
        {
            return Err(anyhow!(
                "仍有其他活跃任务正在共享该 Worktree，请先停止相关任务后再清理。"
            ));
        }

        self.approval_service.cancel_for_task(task_id);
        self.detach_and_stop_task_worker(task_id);
        let msg = git::cleanup_worktree(
            &project.path,
            &task.workdir,
            task.branch_name.as_deref(),
            delete_branch,
        )?;
        let _ = self.db.update_task_workdir_and_isolation(
            task_id,
            "direct",
            &project.path,
            task.base_branch.as_deref(),
        );
        for peer in &peer_same_workdir {
            let _ = self.db.update_task_workdir_and_isolation(
                &peer.id,
                "direct",
                &project.path,
                peer.base_branch.as_deref(),
            );
        }
        let _ = self.db.update_task_status_if(
            task_id,
            &["queued", "running", "standby", "waiting_input", "done", "error", "stopped"],
            "archived",
            Some("已清理 Worktree 并归档"),
            None,
            None,
            None,
        );
        let _ = self
            .db
            .append_task_event(task_id, "cleanup", None, None, &msg);
        let cancel_res = self.scheduler.cancel(task_id);
        for promoted in cancel_res.promoted {
            on_promoted(&promoted.task_id);
        }
        self.emit_tasks_changed();
        Ok(msg)
    }

    pub fn run_worktree_gc(&self, dry_run: bool, min_age_secs: u64) -> Result<WorktreeGcReport> {
        let root = self.worktrees_root();
        let active_workdirs = self.db.list_active_workdirs()?;
        let report =
            recovery::scan_and_gc_orphan_worktrees(root, &active_workdirs, dry_run, min_age_secs)?;
        if !dry_run && !report.removed_paths.is_empty() {
            if let Ok(projects) = self.db.list_projects() {
                for proj in projects {
                    if !proj.is_builtin_workspace() {
                        let _ = git::prune_worktrees(&proj.path);
                    }
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use crate::db::Database;
    use crate::git;
    use crate::host::HostBridge;
    use crate::models::{Project, Task};
    use crate::orchestrator::Orchestrator;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;
    use uuid::Uuid;

    struct NoopHost;
    impl HostBridge for NoopHost {
        fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
        fn notify(&self, _title: &str, _body: &str) {}
    }

    #[tokio::test]
    async fn test_orchestrator_update_task_pr_and_get_task_git_context() {
        let repo_dir = std::env::temp_dir().join(format!("agent-teams-gitsvc-{}", Uuid::new_v4()));
        let bare_dir =
            std::env::temp_dir().join(format!("agent-teams-gitsvc-bare-{}.git", Uuid::new_v4()));
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&bare_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let bare_str = bare_dir.to_string_lossy().to_string();

        let run_git = |dir: &str, args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&bare_str, &["init", "--bare"]);
        run_git(&repo_str, &["init", "-b", "master"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "init"]);
        run_git(&repo_str, &["remote", "add", "origin", &bare_str]);
        run_git(&repo_str, &["push", "-u", "origin", "master"]);

        let db = Arc::new(Database::open(repo_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let unique_task_id = Uuid::new_v4().to_string();
        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "gitsvc-demo",
            &unique_task_id,
            "Update docs",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();
        assert!(br.starts_with("docs/"));
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-gitsvc".into(),
            name: "gitsvc-demo".into(),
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
            id: "task-gitsvc-wt".into(),
            project_id: "proj-gitsvc".into(),
            project_name: "gitsvc-demo".into(),
            title: "Update docs".into(),
            prompt: "update readme".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: Some(br.clone()),
            base_branch: wt.base_branch.clone(),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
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
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-gitsvc-direct".into(),
            project_id: "proj-gitsvc".into(),
            project_name: "gitsvc-demo".into(),
            title: "Direct task".into(),
            prompt: "inspect".into(),
            status: "done".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: repo_str.clone(),
            branch_name: Some("master".into()),
            base_branch: Some("master".into()),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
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

        // Direct task must be rejected by update_task_pr
        assert!(orch.update_task_pr("task-gitsvc-direct", None).is_err());

        // Inspect context returns master & excludes feature branch
        let ctx = orch.get_task_git_context("task-gitsvc-wt").unwrap();
        assert!(ctx.has_remote);
        assert_eq!(ctx.default_base_branch, "master");
        assert!(ctx.target_branches.contains(&"master".to_string()));
        assert!(!ctx.target_branches.contains(&br));

        // Update PR commits dirty file in worktree, pushes to bare origin, and records push event
        std::fs::write(Path::new(&wt.workdir).join("README.md"), "updated\n").unwrap();
        let push_res = orch
            .update_task_pr("task-gitsvc-wt", Some("docs: polish README"))
            .unwrap();
        assert_eq!(push_res.branch_name, br);
        assert!(push_res.pushed_commits >= 1);

        let events = db.list_task_events("task-gitsvc-wt", 20).unwrap();
        assert!(events.iter().any(|e| e.event_type == "push"));

        // Shared team reviewer inspecting a dirty working tree must NOT duplicate the owner's diff stats
        std::fs::write(Path::new(&repo_str).join("README.md"), "dirty in main\n").unwrap();
        db.insert_task(&Task {
            id: "task-gitsvc-shared-reviewer".into(),
            project_id: "proj-gitsvc".into(),
            project_name: "gitsvc-demo".into(),
            title: "Code review".into(),
            prompt: "review without editing files".into(),
            status: "done".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "shared".into(),
            workdir: repo_str.clone(),
            branch_name: Some("master".into()),
            base_branch: Some("master".into()),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 3,
            diff_additions: 810,
            diff_deletions: 75,
            team_id: Some("team-review-1".into()),
            member_name: "reviewer".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        let reviewer_diff = orch.get_task_diff("task-gitsvc-shared-reviewer").unwrap();
        assert!(reviewer_diff.files.is_empty());
        assert_eq!(reviewer_diff.total_additions, 0);
        assert_eq!(reviewer_diff.total_deletions, 0);
        let refreshed_reviewer = db.get_task("task-gitsvc-shared-reviewer").unwrap().unwrap();
        assert_eq!(refreshed_reviewer.diff_files_count, 0);
        assert_eq!(refreshed_reviewer.diff_additions, 0);
        assert_eq!(refreshed_reviewer.diff_deletions, 0);

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&bare_dir);
    }

    #[tokio::test]
    async fn test_orchestrator_temp_db_scopes_worktree_gc_and_protects_all_task_workdirs() {
        let base_dir = std::env::temp_dir().join(format!("agent-teams-gc-scope-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&base_dir).unwrap();
        let db_path = base_dir.join("test.db");

        // Pre-populate an orphan under the isolated db's worktrees_root BEFORE Orchestrator::new()
        // to prove Orchestrator::new() does NOT silently trigger startup GC for isolated test DBs,
        // and pre-populate an external directory outside worktrees_root to prove GC never escapes.
        let expected_wt_root = db_path.with_extension("worktrees");
        let proj_bucket = expected_wt_root.join("demo-proj");
        let active_wt = proj_bucket.join("wt-active");
        let direct_wt = proj_bucket.join("wt-direct");
        let orphan_wt = proj_bucket.join("wt-orphan");
        let external_dir = base_dir.join("external-worktrees").join("demo-proj").join("wt-other");
        for dir in [&active_wt, &direct_wt, &orphan_wt, &external_dir] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(".git"), "gitdir: /tmp/fake").unwrap();
        }

        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        assert!(!db.uses_primary_data_dir());
        assert_eq!(db.worktrees_root(), expected_wt_root.as_path());

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        assert_eq!(orch.worktrees_root(), expected_wt_root.as_path());
        assert_ne!(
            orch.worktrees_root(),
            crate::models::data_dir().join("worktrees").as_path()
        );

        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-gc".into(),
            name: "demo-proj".into(),
            path: repo_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let make_task = |id: &str, isolation_type: &str, workdir: &Path| Task {
            id: id.into(),
            project_id: "proj-gc".into(),
            project_name: "demo-proj".into(),
            title: id.into(),
            prompt: "work".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: isolation_type.into(),
            workdir: workdir.to_string_lossy().to_string(),
            branch_name: Some("feat/test".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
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
        };

        db.insert_task(&make_task("task-wt", "worktree", &active_wt))
            .unwrap();
        // Direct-mode task whose workdir happens to reside inside worktrees_root must ALSO be protected.
        db.insert_task(&make_task("task-direct", "direct", &direct_wt))
            .unwrap();

        // Explicit GC runs strictly inside `orch.worktrees_root()`
        let report = orch.run_worktree_gc(false, 0).unwrap();
        let expected_root_canon = std::fs::canonicalize(&expected_wt_root).unwrap();
        assert_eq!(report.worktrees_root, expected_root_canon);
        assert_eq!(report.removed_paths.len(), 1);
        assert!(!orphan_wt.exists(), "unreferenced orphan inside scoped root should be removed");
        assert!(active_wt.exists(), "worktree task dir must be protected");
        assert!(direct_wt.exists(), "direct task dir inside worktrees_root must be protected");
        assert!(external_dir.exists(), "directories outside scoped worktrees_root must never be touched");

        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
