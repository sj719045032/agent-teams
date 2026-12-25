use crate::git;
use crate::models::{data_dir, CreatePrResult, DiffResult, MergeResult, PushBranchResult};
use crate::orchestrator::Orchestrator;
use crate::recovery::{self, WorktreeGcReport};
use anyhow::{anyhow, Result};

impl Orchestrator {
    pub fn get_task_diff(&self, task_id: &str) -> Result<DiffResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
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
        let branch = task
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("任务没有记录独立特性分支名，无法创建 PR。"))?;
        let base = task
            .base_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("main");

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
                    format!("## Summary\n\n{}\n\n---\n_Created via Agent Teams_", summary)
                }
                None => format!(
                    "## Summary\n\n{}\n\n---\n_Created via Agent Teams_",
                    resolved_title
                ),
            },
        };

        let git_lock = self.project_git_lock(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
        let res = git::push_branch_and_create_pr(
            &task.workdir,
            base,
            branch,
            resolved_title,
            &resolved_body,
            draft,
        )?;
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
        let base = task.base_branch.as_deref().unwrap_or("main");

        let git_lock = self.project_git_lock(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
        let res = git::merge_worktree(&project.path, &task.workdir, branch, base, &task.title)?;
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

        let git_lock = self.project_git_lock(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
        let res = git::push_current_branch(&target_dir)?;
        let _ = self
            .db
            .append_task_event(task_id, "push", None, None, &res.message);
        self.emit_task_updated(task_id);
        Ok(res)
    }

    pub fn cleanup_task_worktree(&self, task_id: &str, delete_branch: bool) -> Result<String> {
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

        self.workers.detach_and_stop(task_id);
        let git_lock = self.project_git_lock(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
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
            self.launch_promoted_task(&promoted.task_id);
        }
        self.emit_tasks_changed();
        Ok(msg)
    }

    pub fn run_worktree_gc(&self, dry_run: bool, min_age_secs: u64) -> Result<WorktreeGcReport> {
        let root = data_dir().join("worktrees");
        let active_workdirs = self.db.list_active_workdirs()?;
        recovery::scan_and_gc_orphan_worktrees(&root, &active_workdirs, dry_run, min_age_secs)
    }
}
