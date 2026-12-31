use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::master::TaskStreamEvent;
use crate::models::{
    CleanedWorktreeItem, CleanupMergedWorktreesReport, CreatePrResult, DiffResult, DiffScope,
    MergeResult, Project, PushBranchResult, SkippedWorktreeCleanupItem, Task, TaskGitContext,
    TaskStatus, TeamConclusionSource, WorktreeCleanupBlockReason, WorktreeCleanupSafeReason,
    WorktreeCleanupSafety, ISOLATION_DIRECT, ISOLATION_WORKTREE_CLEANED,
};
use crate::recovery::{self, WorktreeGcReport};
use crate::scheduler::TaskScheduler;
use crate::services::approval_service::ApprovalService;
use crate::services::backlog_service::BacklogService;
use crate::services::pr_content::{
    synthesize_pr_body, synthesize_pr_title, PrContentContext, PrTeamContext, PrVerificationSummary,
};
use crate::services::pr_discovery::{
    discover_and_backfill_task_pr_url, discover_and_backfill_task_pr_url_with_prober,
    DiscoveredPr, RemotePrBackoffState,
};
use crate::services::verification_service::VerificationService;
use crate::services::workspace_deliverable_service::resolve_workspace_owner_task_in_db;
use crate::services::KeyedLockMap;
use crate::worker::WorkerPool;
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

pub(crate) enum VerifiedWorktreeCleanupOutcome {
    Cleaned(CleanedWorktreeItem),
    Skipped(SkippedWorktreeCleanupItem),
    NotApplicable,
    Error(String),
}

pub struct GitService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    scheduler: Arc<TaskScheduler>,
    workers: Arc<WorkerPool>,
    approval_service: Arc<ApprovalService>,
    backlog_service: Arc<BacklogService>,
    verification_service: Arc<VerificationService>,
    project_git_locks: Arc<KeyedLockMap>,
    pr_backoff: Arc<RemotePrBackoffState>,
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
        pr_backoff: Arc<RemotePrBackoffState>,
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
            pr_backoff,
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

    pub fn discover_and_backfill_task_pr_url(
        &self,
        task_id: &str,
        hint_texts: &[&str],
    ) -> Result<Option<DiscoveredPr>> {
        discover_and_backfill_task_pr_url(
            &self.db,
            self.host.as_ref(),
            &self.pr_backoff,
            task_id,
            hint_texts,
        )
    }

    pub(crate) fn discover_and_backfill_task_pr_url_with_prober<P>(
        &self,
        task_id: &str,
        hint_texts: &[&str],
        now: Instant,
        prober: P,
    ) -> Result<Option<DiscoveredPr>>
    where
        P: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<crate::models::RemotePrInfo, git::RemotePrLookupError>,
    {
        discover_and_backfill_task_pr_url_with_prober(
            &self.db,
            self.host.as_ref(),
            &self.pr_backoff,
            task_id,
            hint_texts,
            now,
            prober,
        )
    }

    pub fn get_task_git_context(&self, task_id: &str) -> Result<TaskGitContext> {
        self.get_task_git_context_with_prober(task_id, Instant::now(), git::probe_github_pr_info)
    }

    pub(crate) fn get_task_git_context_with_prober<P>(
        &self,
        task_id: &str,
        now: Instant,
        prober: P,
    ) -> Result<TaskGitContext>
    where
        P: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<crate::models::RemotePrInfo, git::RemotePrLookupError>,
    {
        let raw_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let task = resolve_workspace_owner_task_in_db(&self.db, &raw_task);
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

        let existing_pr_url = task
            .pr_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let discovered_pr = if existing_pr_url.is_none()
            && task.owns_feature_branch_workspace()
            && !project.is_builtin_workspace()
        {
            self.discover_and_backfill_task_pr_url_with_prober(&task.id, &[], now, &prober)
                .ok()
                .flatten()
        } else {
            None
        };

        let mut ctx = git::inspect_git_context(
            repo_dir,
            task.branch_name.as_deref(),
            task.base_branch.as_deref(),
            existing_pr_url,
        );
        if ctx.pr_state.is_none() {
            if let Some(ref discovered) = discovered_pr {
                ctx.pr_state = discovered.state.clone();
            }
        }
        if task.owns_feature_branch_workspace() {
            let baseline = self
                .db
                .get_task_workspace_baseline(&task.id)
                .ok()
                .flatten();
            let effective_base = task
                .base_branch
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(ctx.default_base_branch.as_str());
            let has_historical_diff = task.diff_files_count > 0
                || task.diff_additions > 0
                || task.diff_deletions > 0;
            ctx.branch_merged = git::is_feature_branch_locally_merged(
                &task.workdir,
                &task.isolation_type,
                task.branch_name.as_deref(),
                Some(effective_base),
                baseline.as_ref(),
                has_historical_diff,
            );
        }
        Ok(ctx)
    }

    /// Pure read-only diff query for UI inspection, Master MCP `get_task_diff`, and team board
    /// diff snapshots. Never mutates persisted task diff statistics or emits `task-updated`.
    ///
    /// For `shared` / `read_only` team members sharing an owner's workspace, transparently
    /// resolves to the authoritative workspace owner so committed & uncommitted diffs and
    /// branch metadata remain visible while `Task::tracks_code_diff()` keeps aggregate stats
    /// deduplicated.
    pub fn get_task_diff(&self, task_id: &str) -> Result<DiffResult> {
        let raw_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let task = if raw_task.tracks_code_diff() {
            raw_task
        } else {
            let owner = resolve_workspace_owner_task_in_db(&self.db, &raw_task);
            if owner.id != raw_task.id && owner.tracks_code_diff() {
                owner
            } else {
                raw_task
            }
        };
        if !task.tracks_code_diff() {
            return Ok(DiffResult {
                files: vec![],
                total_additions: 0,
                total_deletions: 0,
                raw_diff: String::new(),
                branch: task.branch_name.unwrap_or_default(),
                is_git_repo: git::is_git_repo(&task.workdir),
                scope: DiffScope::NotTracked,
                base_ref: task.base_branch.clone(),
            });
        }
        let baseline = self
            .db
            .get_task_workspace_baseline(&task.id)
            .ok()
            .flatten();
        let effective_base = task
            .base_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.db
                    .get_project(&task.project_id)
                    .ok()
                    .flatten()
                    .filter(|p| {
                        !p.is_builtin_workspace()
                            && Path::new(&p.path).exists()
                            && git::is_git_repo(&p.path)
                    })
                    .map(|p| git::detect_default_base_branch(&p.path))
            });
        let mut outcome = git::get_diff_since_baseline(
            &task.workdir,
            effective_base.as_deref(),
            &task.isolation_type,
            baseline.as_ref(),
        )?;
        if outcome.diff.branch.trim().is_empty() {
            if let Some(br) = task.branch_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                outcome.diff.branch = br.to_string();
            }
        }
        if outcome.diff.base_ref.is_none() {
            outcome.diff.base_ref = effective_base;
        }
        Ok(outcome.diff)
    }

    fn load_pr_team_context(&self, task: &Task) -> Option<PrTeamContext> {
        let team_id = task
            .team_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let team = self.db.get_team(team_id).ok().flatten()?;

        let mut conclusion_markdown = team.conclusion_markdown.trim().to_string();
        let mut conclusion_source = team.conclusion_source;
        let mut conclusion_author = team.conclusion_author.trim().to_string();

        if conclusion_markdown.is_empty() {
            if let Ok(msgs) = self.db.list_team_messages(team_id, None, 60) {
                if let Some(explicit_msg) = msgs
                    .iter()
                    .rev()
                    .find(|m| m.is_conclusion && !m.content.trim().is_empty())
                {
                    conclusion_markdown = explicit_msg.content.trim().to_string();
                    conclusion_source = TeamConclusionSource::ExplicitBoard;
                    conclusion_author = explicit_msg.sender_name.trim().to_string();
                }
            }
        }

        let mut member_summaries = Vec::new();
        if conclusion_markdown.is_empty() {
            let owner_summary = task.final_summary.as_deref().map(str::trim);
            if let Ok(members) = self.db.list_tasks_for_team(team_id) {
                for m in members {
                    if !m.is_completed_or_archived() {
                        continue;
                    }
                    let Some(summary) = m
                        .final_summary
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if owner_summary == Some(summary) {
                        continue;
                    }
                    let name = if m.member_name.trim().is_empty() {
                        m.title.trim().to_string()
                    } else {
                        m.member_name.trim().to_string()
                    };
                    member_summaries.push((name, summary.to_string()));
                }
            }
        }

        Some(PrTeamContext {
            title: team.title,
            goal: team.goal,
            conclusion_markdown,
            conclusion_source,
            conclusion_author,
            member_summaries,
        })
    }

    /// Runs the fast local preparation phase for PR creation under `project_git_lock`:
    /// verifies gate (for Ready PR), synthesizes title from pre-commit commits/diff/team context,
    /// commits dirty worktree changes if any, and synthesizes the detailed structured PR body
    /// from the final committed branch snapshot, verification receipt, and team conclusion.
    pub(crate) fn prepare_task_pr_payload(
        &self,
        task: &Task,
        project: &Project,
        branch: &str,
        base: &str,
        title: Option<&str>,
        body: Option<&str>,
        draft: bool,
    ) -> Result<(git::PreparedPrPush, String)> {
        let team_ctx = self.load_pr_team_context(task);

        let git_lock = self.project_git_locks.get(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        let verification_summary = if !draft {
            match self
                .verification_service
                .enforce_verification_gate(&task.id, project)
            {
                Ok(receipt) => Some(PrVerificationSummary::from_receipt(&receipt, true)),
                Err(reason) => {
                    let _ = self.db.record_audit_log(
                        Some(&task.id),
                        "task_pr",
                        branch,
                        "rejected",
                        &reason,
                    );
                    return Err(anyhow!("{}", reason));
                }
            }
        } else {
            self.verification_service
                .check_verification_freshness(&task.id)
                .ok()
                .and_then(|(is_fresh, receipt_opt, _)| {
                    receipt_opt.map(|r| PrVerificationSummary::from_receipt(&r, is_fresh))
                })
        };

        let pre_snapshot = git::collect_pr_branch_snapshot(&task.workdir, base, true);
        let resolved_title = synthesize_pr_title(&PrContentContext {
            explicit_title: title,
            explicit_body: body,
            task_title: &task.title,
            task_prompt: &task.prompt,
            task_final_summary: task.final_summary.as_deref(),
            branch_name: branch,
            base_branch: base,
            draft,
            team: team_ctx.as_ref(),
            snapshot: &pre_snapshot,
            verification: verification_summary.as_ref(),
        });

        let prepared =
            git::prepare_worktree_for_pr(&task.workdir, base, branch, &resolved_title)?;

        let final_snapshot = git::collect_pr_branch_snapshot(&task.workdir, base, false);
        let resolved_body = synthesize_pr_body(&PrContentContext {
            explicit_title: title,
            explicit_body: body,
            task_title: &task.title,
            task_prompt: &task.prompt,
            task_final_summary: task.final_summary.as_deref(),
            branch_name: branch,
            base_branch: base,
            draft,
            team: team_ctx.as_ref(),
            snapshot: &final_snapshot,
            verification: verification_summary.as_ref(),
        });

        Ok((prepared, resolved_body))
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
        if !task.owns_feature_branch_workspace() {
            return Err(anyhow!(
                "该任务未绑定独立特性分支，无法一键推送创建 PR。"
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

        let existing_pr_url = task
            .pr_url
            .as_deref()
            .map(str::trim)
            .filter(|u| git::is_existing_pr_or_mr_url(u))
            .map(str::to_string);

        // Hold project_git_lock ONLY during fast local verification + worktree commit/validation;
        // release BEFORE slow network `git push` / `gh pr create`.
        let (prepared, resolved_body) =
            self.prepare_task_pr_payload(&task, &project, branch, &base, title, body, draft)?;
        let res = git::execute_pr_push_and_create_with_existing(
            &task.workdir,
            prepared,
            &resolved_body,
            draft,
            existing_pr_url.as_deref(),
        )?;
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
        if !task.owns_feature_branch_workspace() {
            return Err(anyhow!(
                "该任务未绑定独立特性分支，无法执行 PR 更新推送。"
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
        if !task.owns_feature_branch_workspace() {
            return Err(anyhow!("该任务未绑定可合并的特性分支工作空间"));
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

        let res = if task.is_main_branch_workspace() {
            let mut merge_res =
                git::merge_main_branch_workspace(&project.path, branch, &base, &task.title)?;
            if merge_res.success {
                // Main directory is already switched back to `base` and merged:
                // stop active worker, cancel approvals, clear diff stats, delete merged temp branch,
                // and release occupancy for this task and its genuine workspace peers only.
                self.approval_service.cancel_for_task(task_id);
                self.detach_and_stop_task_worker(task_id);
                if let Err(err) = git::cleanup_main_branch_workspace(
                    &project.path,
                    Some(branch),
                    Some(&base),
                    true,
                ) {
                    crate::logging::warn(
                        "git",
                        &format!(
                            "merge succeeded for main_branch task {} but branch cleanup failed: {}",
                            task_id, err
                        ),
                    );
                    merge_res.message = format!(
                        "{}（注意：清理临时分支失败：{}）",
                        merge_res.message, err
                    );
                }
                let _ = self.db.update_task_workdir_and_isolation(
                    task_id,
                    ISOLATION_WORKTREE_CLEANED,
                    &project.path,
                    Some(&base),
                );
                let _ = self.db.clear_task_conversation_id(task_id);
                let _ = self.db.update_task_diff_stats(task_id, 0, 0, 0);
                for peer in self
                    .db
                    .list_tasks_for_project(&task.project_id)
                    .unwrap_or_default()
                {
                    if git::tasks_share_workspace(&peer, &task) {
                        let next_iso = if peer.owns_feature_branch_workspace() {
                            ISOLATION_WORKTREE_CLEANED
                        } else {
                            ISOLATION_DIRECT
                        };
                        let _ = self.db.update_task_workdir_and_isolation(
                            &peer.id,
                            next_iso,
                            &project.path,
                            peer.base_branch.as_deref(),
                        );
                        let _ = self.db.clear_task_conversation_id(&peer.id);
                    }
                }
            }
            merge_res
        } else {
            // Prevent ripping `project.path` away from another task currently occupying main dir.
            let occupying_main = self
                .db
                .list_tasks_for_project(&task.project_id)
                .unwrap_or_default()
                .into_iter()
                .find(|other| other.id != task_id && other.is_main_branch_workspace());
            if let Some(occ) = occupying_main {
                return Ok(MergeResult {
                    success: false,
                    message: format!(
                        "主目录当前正被任务「{}」(分支 {}) 占用，请先合并或清理释放主目录后再执行本地合并。",
                        occ.title,
                        occ.branch_name.as_deref().unwrap_or("feature")
                    ),
                    has_conflicts: false,
                    conflicted_files: vec![],
                });
            }
            git::merge_worktree(&project.path, &task.workdir, branch, &base, &task.title)?
        };
        if res.success {
            self.backlog_service
                .complete_items_for_delivered_entity(Some(task_id), task.team_id.as_deref());
        }
        let _ = self
            .db
            .append_task_event(task_id, "merge", None, None, &res.message);
        drop(_guard);
        self.emit_tasks_changed();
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

        let target_dir = if task.is_isolated_worktree()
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
            if task.is_main_branch_workspace() {
                let expected_branch = task
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("主目录任务缺少有效的特性分支名，无法执行推送。"))?;
                let current = git::current_branch(&target_dir);
                if current.as_deref() != Some(expected_branch) {
                    return Err(anyhow!(
                        "主目录当前分支（{}）与任务特性分支（{}）不一致，已按安全底线拒绝推送；请先切回任务分支后再重试。",
                        current.as_deref().unwrap_or("HEAD"),
                        expected_branch
                    ));
                }
            }
            git::prepare_current_branch_push(&target_dir)?
        };
        let res = git::execute_current_branch_push(&target_dir, prepared)?;
        let _ = self
            .db
            .append_task_event(task_id, "push", None, None, &res.message);
        self.emit_task_updated(task_id);
        Ok(res)
    }

    /// Shared locked core for removing a task's worktree directory/branch, updating task & peer DB
    /// state to `worktree_cleaned` + `archived`, releasing `project_git_lock` BEFORE scheduler
    /// promotion callbacks, and emitting `tasks-updated`.
    #[allow(clippy::too_many_arguments)]
    fn execute_cleanup_and_archive_with_lock<F>(
        &self,
        git_guard: std::sync::MutexGuard<'_, ()>,
        task: &Task,
        project: &Project,
        peer_same_workdir: &[Task],
        delete_branch: bool,
        archived_step_text: &str,
        on_promoted: F,
    ) -> Result<String>
    where
        F: Fn(&str),
    {
        self.approval_service.cancel_for_task(&task.id);
        self.detach_and_stop_task_worker(&task.id);
        let msg = if task.is_main_branch_workspace() {
            git::cleanup_main_branch_workspace(
                &project.path,
                task.branch_name.as_deref(),
                task.base_branch.as_deref(),
                delete_branch,
            )?
        } else {
            git::cleanup_worktree(
                &project.path,
                &task.workdir,
                task.branch_name.as_deref(),
                delete_branch,
            )?
        };
        let _ = self.db.update_task_workdir_and_isolation(
            &task.id,
            ISOLATION_WORKTREE_CLEANED,
            &project.path,
            task.base_branch.as_deref(),
        );
        let _ = self.db.clear_task_conversation_id(&task.id);
        let _ = self.db.update_task_diff_stats(&task.id, 0, 0, 0);
        for peer in peer_same_workdir {
            let next_iso = if peer.owns_feature_branch_workspace() {
                ISOLATION_WORKTREE_CLEANED
            } else {
                ISOLATION_DIRECT
            };
            let _ = self.db.update_task_workdir_and_isolation(
                &peer.id,
                next_iso,
                &project.path,
                peer.base_branch.as_deref(),
            );
            let _ = self.db.clear_task_conversation_id(&peer.id);
        }
        let _ = self.db.update_task_status_if(
            &task.id,
            TaskStatus::NON_ARCHIVED_STATUS_STRS,
            TaskStatus::Archived.as_str(),
            Some(archived_step_text),
            None,
            None,
            None,
        );
        let _ = self
            .db
            .append_task_event(&task.id, "cleanup", None, None, &msg);
        // Release per-project Git lock BEFORE scheduler promotion callbacks so `on_promoted`
        // can never deadlock if it synchronously acquires `project_git_locks`.
        drop(git_guard);
        let cancel_res = self.scheduler.cancel(&task.id);
        for promoted in cancel_res.promoted {
            on_promoted(&promoted.task_id);
        }
        self.emit_tasks_changed();
        Ok(msg)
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
        if !task.owns_feature_branch_workspace() {
            return Err(anyhow!("该任务未占用可清理的特性分支工作空间"));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;

        let git_lock = self.project_git_locks.get(&task.project_id);
        let guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        let locked_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if !locked_task.owns_feature_branch_workspace() {
            return Err(anyhow!("该任务未占用可清理的特性分支工作空间"));
        }

        let project_tasks = self
            .db
            .list_tasks_for_project(&locked_task.project_id)
            .unwrap_or_default();
        let peer_same_workdir: Vec<_> = project_tasks
            .into_iter()
            .filter(|other| git::tasks_share_workspace(other, &locked_task))
            .collect();
        if peer_same_workdir.iter().any(Task::is_live) {
            return Err(anyhow!(
                "仍有其他活跃任务正在共享该工作空间，请先停止相关任务后再清理。"
            ));
        }

        let archived_step = if locked_task.is_main_branch_workspace() {
            "已切回基线分支并归档"
        } else {
            "已清理 Worktree 并归档"
        };
        self.execute_cleanup_and_archive_with_lock(
            guard,
            &locked_task,
            &project,
            &peer_same_workdir,
            delete_branch,
            archived_step,
            on_promoted,
        )
    }

    /// Best-effort Fail-Closed auto-cleanup of an empty, unshared `worktree` during safe archival.
    ///
    /// Re-verifies all safety invariants under `project_git_locks` (preventing TOCTOU races):
    /// - Task must still be `ISOLATION_WORKTREE`, terminal, non-archived, with zero tracked diff
    ///   and no open PR URL.
    /// - No other non-archived task (including team members or directly/transitively inherited
    ///   `inherit_workdir_from` DAG descendants) may share or depend on this worktree.
    /// - If the worktree directory exists on disk, it must pass Fail-Closed local safety checks
    ///   (valid git worktree, clean working tree, valid `base_branch` merge-base,
    ///   `!worktree_has_unmerged_changes`, checked-out branch matches `task.branch_name`, and
    ///   branch/HEAD is proven to be an ancestor of `base_branch` with zero unmerged commits).
    /// - If the worktree directory is already missing on disk:
    ///   - branch absent / already deleted -> prunes metadata & marks `worktree_cleaned`;
    ///   - branch exists and is proven ancestor of `base_branch` -> prunes metadata, deletes empty
    ///     branch, & marks `worktree_cleaned`;
    ///   - branch still exists and cannot be proven merged into `base_branch` -> Fail-Closed
    ///     `Ok(false)`, preserving `isolation_type = worktree` and original `branch_name`.
    ///
    /// Returns `Ok(true)` when worktree cleanup + archival completed, or `Ok(false)` when
    /// cleanup is skipped or fails safely (caller should fall back to standard `archive_task`).
    pub(crate) fn try_cleanup_empty_worktree_for_archive<F>(
        &self,
        task_id: &str,
        on_promoted: F,
    ) -> Result<bool>
    where
        F: Fn(&str),
    {
        let Some(task) = self.db.get_task(task_id)? else {
            return Ok(false);
        };
        if !task.owns_feature_branch_workspace() {
            return Ok(false);
        }
        let Some(project) = self.db.get_project(&task.project_id)? else {
            return Ok(false);
        };

        let git_lock = self.project_git_locks.get(&task.project_id);
        let guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        let Some(locked_task) = self.db.get_task(task_id)? else {
            return Ok(false);
        };
        if !locked_task.owns_feature_branch_workspace()
            || !locked_task.is_terminal()
            || locked_task.has_status(TaskStatus::Archived)
        {
            return Ok(false);
        }
        if locked_task
            .pr_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
        {
            return Ok(false);
        }
        if locked_task.tracks_code_diff()
            && (locked_task.diff_files_count > 0
                || locked_task.diff_additions > 0
                || locked_task.diff_deletions > 0)
        {
            return Ok(false);
        }

        let target_key = git::normalize_workdir_key(&locked_task.workdir);
        let proj_key = git::normalize_workdir_key(&project.path);
        if target_key.is_empty()
            || (locked_task.is_isolated_worktree() && target_key == proj_key)
        {
            return Ok(false);
        }

        let project_tasks = self
            .db
            .list_tasks_for_project(&locked_task.project_id)
            .unwrap_or_default();
        let worktree_family_ids = collect_worktree_family_ids(&project_tasks, &locked_task);
        let has_unarchived_peer_sharing = project_tasks.iter().any(|other| {
            other.id != locked_task.id
                && !other.has_status(TaskStatus::Archived)
                && worktree_family_ids.contains(other.id.as_str())
        });
        if has_unarchived_peer_sharing {
            return Ok(false);
        }

        let archived_peers_same_workdir: Vec<Task> = project_tasks
            .into_iter()
            .filter(|other| {
                other.has_status(TaskStatus::Archived)
                    && git::tasks_share_workspace(other, &locked_task)
            })
            .collect();

        let delete_branch = if locked_task.is_main_branch_workspace() {
            if !git::is_main_branch_workspace_safe_to_clean_local(
                &project.path,
                locked_task.branch_name.as_deref(),
                locked_task.base_branch.as_deref(),
                None,
            ) {
                return Ok(false);
            }
            locked_task
                .branch_name
                .as_deref()
                .map(str::trim)
                .is_some_and(|br| !br.is_empty() && git::branch_exists(&project.path, br))
        } else {
            let wt_path = Path::new(&locked_task.workdir);
            if wt_path.exists() {
                let Some(should_del_br) = verify_existing_worktree_empty_and_branch_safe(
                    &project.path,
                    &locked_task.workdir,
                    locked_task.branch_name.as_deref(),
                    locked_task.base_branch.as_deref(),
                ) else {
                    return Ok(false);
                };
                should_del_br
            } else {
                match classify_missing_worktree_branch(
                    &project.path,
                    locked_task.branch_name.as_deref(),
                    locked_task.base_branch.as_deref(),
                ) {
                    MissingWorktreeBranchDisposition::NoBranchToDelete => false,
                    MissingWorktreeBranchDisposition::DeleteMergedOrEmptyBranch => true,
                    MissingWorktreeBranchDisposition::PreserveUnmergedBranch => return Ok(false),
                }
            }
        };

        let archived_step = if locked_task.is_main_branch_workspace() {
            "已切回基线分支并归档"
        } else {
            "已清理 Worktree 并归档"
        };
        match self.execute_cleanup_and_archive_with_lock(
            guard,
            &locked_task,
            &project,
            &archived_peers_same_workdir,
            delete_branch,
            archived_step,
            on_promoted,
        ) {
            Ok(_) => Ok(true),
            Err(e) => {
                crate::logging::warn(
                    "archive-cleanup",
                    &format!(
                        "归档任务 {} 时自动清理空 Worktree 失败（已降级为普通归档）: {}",
                        locked_task.id, e
                    ),
                );
                Ok(false)
            }
        }
    }

    /// Scans non-live worktree-isolated tasks (optionally filtered by project ID or name),
    /// evaluates each worktree with `git::evaluate_worktree_cleanup_safety` (Fail-Closed),
    /// and cleans + archives ONLY tasks verified safe (`AlreadyMissing`, `NoUnmergedChanges`,
    /// or `PrMerged` with clean working tree and zero post-merge local commits).
    pub fn cleanup_merged_worktrees<F>(
        &self,
        project_filter: Option<&str>,
        dry_run: bool,
        on_promoted: F,
    ) -> Result<CleanupMergedWorktreesReport>
    where
        F: Fn(&str),
    {
        self.cleanup_merged_worktrees_with_evaluator(
            project_filter,
            dry_run,
            on_promoted,
            |project_path, task, has_live_peer| {
                git::evaluate_workspace_cleanup_safety(
                    &task.isolation_type,
                    project_path,
                    &task.workdir,
                    task.branch_name.as_deref(),
                    task.base_branch.as_deref(),
                    task.pr_url.as_deref(),
                    has_live_peer,
                )
            },
        )
    }

    pub(crate) fn cleanup_merged_worktrees_with_evaluator<F, E>(
        &self,
        project_filter: Option<&str>,
        dry_run: bool,
        on_promoted: F,
        evaluator: E,
    ) -> Result<CleanupMergedWorktreesReport>
    where
        F: Fn(&str),
        E: Fn(&str, &Task, bool) -> WorktreeCleanupSafety,
    {
        let normalized_filter = project_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        let all_tasks = self.db.list_tasks(true)?;
        let candidates: Vec<Task> = all_tasks
            .iter()
            .filter(|t| {
                if !t.owns_feature_branch_workspace() {
                    return false;
                }
                if !t.is_terminal() {
                    return false;
                }
                if let Some(ref pf) = normalized_filter {
                    let id_match = t.project_id.eq_ignore_ascii_case(pf);
                    let name_match = t.project_name.eq_ignore_ascii_case(pf);
                    if !id_match && !name_match {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        let mut report = CleanupMergedWorktreesReport {
            dry_run,
            scanned_count: candidates.len(),
            cleaned: Vec::new(),
            skipped: Vec::new(),
            errors: Vec::new(),
        };

        let mut any_mutated = false;

        for task in candidates {
            let Ok(Some(project)) = self.db.get_project(&task.project_id) else {
                report.skipped.push(SkippedWorktreeCleanupItem {
                    task_id: task.id,
                    project: task.project_name,
                    title: task.title,
                    branch_name: task.branch_name,
                    pr_url: task.pr_url,
                    pr_state: None,
                    reason: WorktreeCleanupBlockReason::NotAGitRepo,
                    detail: "找不到所属项目记录，已保留 Worktree。".to_string(),
                });
                continue;
            };

            let has_non_terminal_peer = all_tasks
                .iter()
                .any(|other| !other.is_terminal() && git::tasks_share_workspace(other, &task));

            // Evaluate WITHOUT holding `project_git_locks` so slow `gh pr view` never stalls other tasks.
            let safety = evaluator(&project.path, &task, has_non_terminal_peer);

            // Backfill discovered PR URL even in dry-run? Only persist mutations when not dry_run.
            let effective_pr_url = safety.pr_url.clone().or_else(|| task.pr_url.clone());
            if !dry_run && task.pr_url.is_none() {
                if let Some(ref discovered_url) = safety.pr_url {
                    let _ = self.db.update_task_pr_url(&task.id, Some(discovered_url));
                }
            }

            if !safety.safe {
                report.skipped.push(SkippedWorktreeCleanupItem {
                    task_id: task.id,
                    project: task.project_name,
                    title: task.title,
                    branch_name: task.branch_name,
                    pr_url: effective_pr_url,
                    pr_state: safety.pr_state,
                    reason: safety
                        .block_reason
                        .unwrap_or(WorktreeCleanupBlockReason::UnmergedChanges),
                    detail: safety.detail,
                });
                continue;
            }

            let safe_reason = safety
                .safe_reason
                .unwrap_or(WorktreeCleanupSafeReason::NoUnmergedChanges);

            if dry_run {
                report.cleaned.push(CleanedWorktreeItem {
                    task_id: task.id,
                    project: task.project_name,
                    title: task.title,
                    branch_name: task.branch_name,
                    pr_url: effective_pr_url,
                    reason: safe_reason,
                    detail: safety.detail,
                });
                continue;
            }

            // Re-verify under per-project git lock right before deletion to prevent TOCTOU races.
            let archived_step = if task.is_main_branch_workspace() {
                "已切回基线分支并归档"
            } else {
                "已清理 Worktree 并归档"
            };
            match self.cleanup_verified_safe_worktree_under_lock(
                &task,
                &project,
                &safety,
                effective_pr_url,
                archived_step,
                "cleanup_merged_worktrees",
                None,
                safe_reason == WorktreeCleanupSafeReason::PrMerged,
                &on_promoted,
            )? {
                VerifiedWorktreeCleanupOutcome::Cleaned(item) => {
                    any_mutated = true;
                    report.cleaned.push(item);
                }
                VerifiedWorktreeCleanupOutcome::Skipped(item) => {
                    report.skipped.push(item);
                }
                VerifiedWorktreeCleanupOutcome::NotApplicable => {}
                VerifiedWorktreeCleanupOutcome::Error(err) => {
                    report.errors.push(err);
                }
            }
        }

        if any_mutated {
            self.emit_tasks_changed();
        }

        Ok(report)
    }

    /// Re-verifies TOCTOU safety invariants under the per-project Git lock and performs the
    /// complete safe worktree + branch cleanup, peer worktree rewrite, task archival, domain event
    /// logging, audit logging, backlog completion, and scheduler promotion.
    ///
    /// Shared single-source-of-truth execution path used by both manual `cleanup_merged_worktrees`
    /// and automatic `PrSyncService` PR-merge cleanup. Caller MUST NOT hold `project_git_locks`
    /// and MUST emit `tasks-updated` after processing the batch when any item returns `Cleaned`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn cleanup_verified_safe_worktree_under_lock<F>(
        &self,
        task: &Task,
        project: &Project,
        safety: &WorktreeCleanupSafety,
        effective_pr_url: Option<String>,
        archived_step_text: &str,
        audit_source: &str,
        pr_merged_at: Option<&str>,
        complete_backlog: bool,
        on_promoted: &F,
    ) -> Result<VerifiedWorktreeCleanupOutcome>
    where
        F: Fn(&str),
    {
        let safe_reason = safety
            .safe_reason
            .unwrap_or(WorktreeCleanupSafeReason::NoUnmergedChanges);

        let git_lock = self.project_git_locks.get(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        let Some(locked_task) = self.db.get_task(&task.id)? else {
            return Ok(VerifiedWorktreeCleanupOutcome::NotApplicable);
        };
        if !locked_task.owns_feature_branch_workspace() || !locked_task.is_terminal() {
            return Ok(VerifiedWorktreeCleanupOutcome::NotApplicable);
        }

        let project_tasks = self
            .db
            .list_tasks_for_project(&locked_task.project_id)
            .unwrap_or_default();
        let peer_same_workdir: Vec<Task> = project_tasks
            .into_iter()
            .filter(|other| git::tasks_share_workspace(other, &locked_task))
            .collect();
        if peer_same_workdir.iter().any(|peer| !peer.is_terminal()) {
            return Ok(VerifiedWorktreeCleanupOutcome::Skipped(
                SkippedWorktreeCleanupItem {
                    task_id: locked_task.id,
                    project: locked_task.project_name,
                    title: locked_task.title,
                    branch_name: locked_task.branch_name,
                    pr_url: effective_pr_url,
                    pr_state: safety.pr_state.clone(),
                    reason: WorktreeCleanupBlockReason::SharedWithActiveTask,
                    detail: "清理前复核发现有未终结（活跃或待命）任务正在共享该 Worktree，已安全跳过。"
                        .to_string(),
                },
            ));
        }

        let wt_path = Path::new(&locked_task.workdir);
        if wt_path.exists() {
            if safe_reason == WorktreeCleanupSafeReason::AlreadyMissing {
                return Ok(VerifiedWorktreeCleanupOutcome::Skipped(
                    SkippedWorktreeCleanupItem {
                        task_id: locked_task.id,
                        project: locked_task.project_name,
                        title: locked_task.title,
                        branch_name: locked_task.branch_name,
                        pr_url: effective_pr_url,
                        pr_state: safety.pr_state.clone(),
                        reason: WorktreeCleanupBlockReason::UnmergedChanges,
                        detail: "清理前复核发现原已缺失的工作空间目录重新出现，已安全跳过。"
                            .to_string(),
                    },
                ));
            }
            if !git::is_git_repo(&locked_task.workdir) {
                return Ok(VerifiedWorktreeCleanupOutcome::Skipped(
                    SkippedWorktreeCleanupItem {
                        task_id: locked_task.id,
                        project: locked_task.project_name,
                        title: locked_task.title,
                        branch_name: locked_task.branch_name,
                        pr_url: effective_pr_url,
                        pr_state: safety.pr_state.clone(),
                        reason: WorktreeCleanupBlockReason::NotAGitRepo,
                        detail: "清理前复核发现目标目录不再是有效的 Git 仓库，已安全跳过。"
                            .to_string(),
                    },
                ));
            }
            let main_on_task_branch = !locked_task.is_main_branch_workspace()
                || locked_task
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|br| git::current_branch(&locked_task.workdir).as_deref() == Some(br));
            if main_on_task_branch && git::is_dirty(&locked_task.workdir) {
                return Ok(VerifiedWorktreeCleanupOutcome::Skipped(
                    SkippedWorktreeCleanupItem {
                        task_id: locked_task.id,
                        project: locked_task.project_name,
                        title: locked_task.title,
                        branch_name: locked_task.branch_name,
                        pr_url: effective_pr_url,
                        pr_state: safety.pr_state.clone(),
                        reason: WorktreeCleanupBlockReason::WorktreeDirty,
                        detail: "清理前复核发现工作空间出现了新的未提交改动，已安全跳过。"
                            .to_string(),
                    },
                ));
            }
            let branch_still_exists = !locked_task.is_main_branch_workspace()
                || locked_task
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|br| !br.is_empty() && git::branch_exists(&locked_task.workdir, br));
            if branch_still_exists {
                let Some(ref verified_head) = safety.verified_head_sha else {
                    return Ok(VerifiedWorktreeCleanupOutcome::Skipped(
                        SkippedWorktreeCleanupItem {
                            task_id: locked_task.id,
                            project: locked_task.project_name,
                            title: locked_task.title,
                            branch_name: locked_task.branch_name,
                            pr_url: effective_pr_url,
                            pr_state: safety.pr_state.clone(),
                            reason: WorktreeCleanupBlockReason::UnmergedChanges,
                            detail: "清理前复核缺少已核验的 HEAD 锚点，按安全底线跳过清理。"
                                .to_string(),
                        },
                    ));
                };
                let current_head = if main_on_task_branch {
                    git::head_commit_sha(wt_path).ok()
                } else {
                    locked_task
                        .branch_name
                        .as_deref()
                        .and_then(|br| git::read_local_branch_head_fast(wt_path, br))
                };
                if current_head.as_deref() != Some(verified_head.as_str()) {
                    return Ok(VerifiedWorktreeCleanupOutcome::Skipped(
                        SkippedWorktreeCleanupItem {
                            task_id: locked_task.id,
                            project: locked_task.project_name,
                            title: locked_task.title,
                            branch_name: locked_task.branch_name,
                            pr_url: effective_pr_url,
                            pr_state: safety.pr_state.clone(),
                            reason: WorktreeCleanupBlockReason::LocalCommitsAfterPrMerge,
                            detail: "清理前复核发现分支 HEAD 已发生变化，已安全跳过。".to_string(),
                        },
                    ));
                }
            }
        }

        self.approval_service.cancel_for_task(&locked_task.id);
        self.detach_and_stop_task_worker(&locked_task.id);
        let cleanup_res = if locked_task.is_main_branch_workspace() {
            git::cleanup_main_branch_workspace(
                &project.path,
                locked_task.branch_name.as_deref(),
                locked_task.base_branch.as_deref(),
                true,
            )
        } else {
            git::cleanup_worktree(
                &project.path,
                &locked_task.workdir,
                locked_task.branch_name.as_deref(),
                true,
            )
        };
        match cleanup_res {
            Ok(msg) => {
                let _ = self.db.update_task_workdir_and_isolation(
                    &locked_task.id,
                    ISOLATION_WORKTREE_CLEANED,
                    &project.path,
                    locked_task.base_branch.as_deref(),
                );
                let _ = self.db.clear_task_conversation_id(&locked_task.id);
                let _ = self.db.update_task_diff_stats(&locked_task.id, 0, 0, 0);
                for peer in &peer_same_workdir {
                    let next_iso = if peer.owns_feature_branch_workspace() {
                        ISOLATION_WORKTREE_CLEANED
                    } else {
                        ISOLATION_DIRECT
                    };
                    let _ = self.db.update_task_workdir_and_isolation(
                        &peer.id,
                        next_iso,
                        &project.path,
                        peer.base_branch.as_deref(),
                    );
                    let _ = self.db.clear_task_conversation_id(&peer.id);
                }
                let _ = self.db.update_task_status_if(
                    &locked_task.id,
                    TaskStatus::NON_ARCHIVED_STATUS_STRS,
                    TaskStatus::Archived.as_str(),
                    Some(archived_step_text),
                    None,
                    None,
                    None,
                );
                let merged_at_suffix = pr_merged_at
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|ts| format!("，合入时间：{}", ts))
                    .unwrap_or_default();
                let event_detail = format!("{}（{}{}）", msg, safety.detail, merged_at_suffix);
                if let Ok(ev) = self.db.append_task_event(
                    &locked_task.id,
                    "cleanup",
                    None,
                    None,
                    &event_detail,
                ) {
                    emit_serialized(self.host.as_ref(), "task-event", &ev);
                }
                let _ = self.db.record_audit_log(
                    Some(&locked_task.id),
                    "worktree_cleanup",
                    locked_task.branch_name.as_deref().unwrap_or(""),
                    "cleaned",
                    &format!(
                        "source={} reason={:?} pr_url={:?} merged_at={:?}",
                        audit_source, safe_reason, effective_pr_url, pr_merged_at
                    ),
                );
                // Release per-project Git lock BEFORE backlog/scheduler promotion callbacks so
                // `on_promoted` can never deadlock if it synchronously acquires `project_git_locks`.
                drop(_guard);
                if complete_backlog {
                    self.backlog_service.complete_items_for_delivered_entity(
                        Some(&locked_task.id),
                        locked_task.team_id.as_deref(),
                    );
                }
                let cancel_res = self.scheduler.cancel(&locked_task.id);
                for promoted in cancel_res.promoted {
                    on_promoted(&promoted.task_id);
                }
                Ok(VerifiedWorktreeCleanupOutcome::Cleaned(
                    CleanedWorktreeItem {
                        task_id: locked_task.id,
                        project: locked_task.project_name,
                        title: locked_task.title,
                        branch_name: locked_task.branch_name,
                        pr_url: effective_pr_url,
                        reason: safe_reason,
                        detail: safety.detail.clone(),
                    },
                ))
            }
            Err(e) => Ok(VerifiedWorktreeCleanupOutcome::Error(format!(
                "清理任务 {} ({}) 失败: {}",
                locked_task.title, locked_task.id, e
            ))),
        }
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
        if !dry_run {
            match self.run_build_cache_gc(false, min_age_secs) {
                Ok(cache_report) => {
                    if !cache_report.removed_paths.is_empty() {
                        crate::logging::info(
                            "worktree-cache-gc",
                            &format!(
                                "孤儿编译缓存 GC 完成：清理 {} 个缓存目录（回收 {} bytes）",
                                cache_report.removed_paths.len(),
                                cache_report.reclaimed_bytes
                            ),
                        );
                    }
                }
                Err(e) => {
                    crate::logging::warn(
                        "worktree-cache-gc",
                        &format!("孤儿编译缓存 GC 失败: {}", e),
                    );
                }
            }
        }
        Ok(report)
    }

    pub fn run_build_cache_gc(
        &self,
        dry_run: bool,
        min_age_secs: u64,
    ) -> Result<git::BuildCacheGcReport> {
        let active_project_paths: std::collections::HashSet<PathBuf> = self
            .db
            .list_projects()?
            .into_iter()
            .filter(|p| !p.is_builtin_workspace() && !p.path.trim().is_empty())
            .map(|p| PathBuf::from(p.path))
            .collect();
        git::scan_and_gc_orphan_build_caches(
            self.db.caches_root(),
            &active_project_paths,
            dry_run,
            min_age_secs,
        )
    }
}

/// Collects all task IDs belonging to the same workspace family as `root_task`,
/// including transitive `inherit_workdir_from` chains (e.g. `A(main_branch/worktree) ->
/// B(shared, archived) -> C(shared, queued, inherit_workdir_from=B)`), while excluding
/// unrelated `ISOLATION_DIRECT` and historical `ISOLATION_WORKTREE_CLEANED` tasks.
fn collect_worktree_family_ids<'a>(
    project_tasks: &'a [Task],
    root_task: &'a Task,
) -> std::collections::HashSet<&'a str> {
    let mut family = std::collections::HashSet::new();
    family.insert(root_task.id.as_str());
    for other in project_tasks {
        if git::tasks_share_workspace(other, root_task) {
            family.insert(other.id.as_str());
        }
    }
    loop {
        let mut grew = false;
        for other in project_tasks {
            if !family.contains(other.id.as_str())
                && !other.is_workspace_cleaned()
                && other
                    .inherit_workdir_from
                    .as_deref()
                    .is_some_and(|parent_id| family.contains(parent_id))
            {
                family.insert(other.id.as_str());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    family
}

/// Fail-Closed verification for an existing on-disk worktree before auto-cleaning on archive.
///
/// Returns `Some(delete_branch)` ONLY when:
/// - `evaluate_worktree_cleanup_safety_with_pr(..., None)` reports safe AND
///   `!worktree_has_unmerged_changes`;
/// - If `branch_name` is set, the worktree's checked-out branch equals `branch_name` (blocks
///   detached HEAD or branch switched to `base_branch`) and, when the branch ref exists in
///   `project_path`, `base_branch` is valid and `branch_name` is an ancestor of `base_branch`
///   (blocks unmerged commits even with net-zero diff);
/// - If `branch_name` is unset, `HEAD` is verified to be an ancestor of a valid `base_branch`.
fn verify_existing_worktree_empty_and_branch_safe(
    project_path: &str,
    workdir: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
) -> Option<bool> {
    if !git::is_worktree_safe_to_clean_local(workdir, base_branch, None) {
        return None;
    }

    let valid_base = base_branch
        .map(str::trim)
        .filter(|s| !s.is_empty() && git::branch_exists(project_path, s))?;

    if let Some(br) = branch_name.map(str::trim).filter(|s| !s.is_empty()) {
        if git::current_branch(workdir).as_deref() != Some(br) {
            return None;
        }
        if git::branch_exists(project_path, br) {
            if !git::is_commit_ancestor(project_path, br, valid_base) {
                return None;
            }
            return Some(true);
        }
        return Some(false);
    }

    Some(false)
}

/// Explicit Fail-Closed disposition when a worktree directory is already missing on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingWorktreeBranchDisposition {
    /// Branch metadata is absent or the branch ref no longer exists -> prune & mark `worktree_cleaned`.
    NoBranchToDelete,
    /// Branch ref exists and is proven merged/empty relative to `base_branch` -> prune, delete branch, & mark `worktree_cleaned`.
    DeleteMergedOrEmptyBranch,
    /// Branch ref still exists and cannot be proven merged into `base_branch` -> abort auto-cleanup so `isolation_type = worktree` and `branch_name` remain intact.
    PreserveUnmergedBranch,
}

fn classify_missing_worktree_branch(
    project_path: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
) -> MissingWorktreeBranchDisposition {
    let Some(br) = branch_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return MissingWorktreeBranchDisposition::NoBranchToDelete;
    };
    if !Path::new(project_path).exists() || !git::is_git_repo(project_path) {
        return MissingWorktreeBranchDisposition::NoBranchToDelete;
    }
    if !git::branch_exists(project_path, br) {
        return MissingWorktreeBranchDisposition::NoBranchToDelete;
    }
    let Some(base) = base_branch
        .map(str::trim)
        .filter(|s| !s.is_empty() && git::branch_exists(project_path, s))
    else {
        return MissingWorktreeBranchDisposition::PreserveUnmergedBranch;
    };
    if git::is_commit_ancestor(project_path, br, base) {
        MissingWorktreeBranchDisposition::DeleteMergedOrEmptyBranch
    } else {
        MissingWorktreeBranchDisposition::PreserveUnmergedBranch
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        let reviewer_diff = orch.get_task_diff("task-gitsvc-shared-reviewer").unwrap();
        assert!(reviewer_diff.files.is_empty());
        assert_eq!(reviewer_diff.total_additions, 0);
        assert_eq!(reviewer_diff.total_deletions, 0);
        assert_eq!(reviewer_diff.scope, crate::models::DiffScope::NotTracked);
        // Strictly read-only query invariant: `get_task_diff` must NEVER mutate persisted task stats.
        let refreshed_reviewer = db.get_task("task-gitsvc-shared-reviewer").unwrap().unwrap();
        assert_eq!(refreshed_reviewer.diff_files_count, 3);
        assert_eq!(refreshed_reviewer.diff_additions, 810);
        assert_eq!(refreshed_reviewer.diff_deletions, 75);
        assert_eq!(refreshed_reviewer.updated_at, now);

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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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

    #[tokio::test]
    async fn test_cleanup_merged_worktrees_and_plan_a_restore_lifecycle() {
        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-merged-cleanup-{}",
            Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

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
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "base\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "initial"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-clean".into(),
            name: "clean-demo".into(),
            path: repo_str.clone(),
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

        let mk_wt_task = |id: &str, title: &str, status: &str, pr_url: Option<&str>| {
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                "clean-demo",
                id,
                title,
                "worktree",
                0,
                None,
                orch.worktrees_root(),
            )
            .unwrap();
            let task = Task {
                id: id.into(),
                project_id: "proj-clean".into(),
                project_name: "clean-demo".into(),
                title: title.into(),
                prompt: "implement feature".into(),
                status: status.into(),
                mode: "turbo".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "worktree".into(),
                workdir: wt.workdir.clone(),
                branch_name: wt.branch_name.clone(),
                base_branch: wt.base_branch.clone(),
                pr_url: pr_url.map(str::to_string),
                merged_pr_head_sha: None,
                agy_conversation_id: Some(format!("conv-{}", id)),
                latest_step_text: "done".into(),
                latest_step_kind: crate::models::default_step_kind(),
                final_summary: Some("done summary".into()),
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 1,
                diff_additions: 5,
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
            task
        };

        // Task A: committed + PR merged (simulating squash merge) -> SHOULD CLEAN
        let task_merged = mk_wt_task(
            "aaaa1111-task",
            "Ship PR A",
            "done",
            Some("https://github.com/acme/clean-demo/pull/1"),
        );
        std::fs::write(Path::new(&task_merged.workdir).join("a.txt"), "a\n").unwrap();
        run_git(&task_merged.workdir, &["add", "-A"]);
        run_git(&task_merged.workdir, &["commit", "-m", "feat: a"]);
        let head_a = git::head_commit_sha(Path::new(&task_merged.workdir)).unwrap();

        // Task B: committed + PR still open -> MUST SKIP
        let task_open = mk_wt_task(
            "bbbb2222-task",
            "Open PR B",
            "done",
            Some("https://github.com/acme/clean-demo/pull/2"),
        );
        std::fs::write(Path::new(&task_open.workdir).join("b.txt"), "b\n").unwrap();
        run_git(&task_open.workdir, &["add", "-A"]);
        run_git(&task_open.workdir, &["commit", "-m", "feat: b"]);
        let head_b = git::head_commit_sha(Path::new(&task_open.workdir)).unwrap();

        // Task C: PR merged BUT worktree has uncommitted local edit -> MUST SKIP
        let task_dirty = mk_wt_task(
            "cccc3333-task",
            "Dirty PR C",
            "done",
            Some("https://github.com/acme/clean-demo/pull/3"),
        );
        std::fs::write(Path::new(&task_dirty.workdir).join("c.txt"), "c\n").unwrap();
        run_git(&task_dirty.workdir, &["add", "-A"]);
        run_git(&task_dirty.workdir, &["commit", "-m", "feat: c"]);
        let head_c = git::head_commit_sha(Path::new(&task_dirty.workdir)).unwrap();
        std::fs::write(Path::new(&task_dirty.workdir).join("local_note.txt"), "wip\n").unwrap();

        // Task D: PR merged BUT local branch has extra commit after PR merge -> MUST SKIP
        let task_extra = mk_wt_task(
            "dddd4444-task",
            "Extra Commit D",
            "done",
            Some("https://github.com/acme/clean-demo/pull/4"),
        );
        std::fs::write(Path::new(&task_extra.workdir).join("d.txt"), "d1\n").unwrap();
        run_git(&task_extra.workdir, &["add", "-A"]);
        run_git(&task_extra.workdir, &["commit", "-m", "feat: d1"]);
        let head_d_pr = git::head_commit_sha(Path::new(&task_extra.workdir)).unwrap();
        std::fs::write(Path::new(&task_extra.workdir).join("d.txt"), "d2\n").unwrap();
        run_git(&task_extra.workdir, &["add", "-A"]);
        run_git(&task_extra.workdir, &["commit", "-m", "feat: d2 after merge"]);

        // Task E: running task -> must not be scanned
        let task_running = mk_wt_task("eeee5555-task", "Running E", "running", None);

        let mock_eval = |_project_path: &str, task: &Task, has_live_peer: bool| {
            let pr = match task.id.as_str() {
                "aaaa1111-task" => Some(crate::models::RemotePrInfo {
                    url: task.pr_url.clone(),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T01:00:00Z".into()),
                    head_ref_oid: Some(head_a.clone()),
                }),
                "bbbb2222-task" => Some(crate::models::RemotePrInfo {
                    url: task.pr_url.clone(),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: Some(head_b.clone()),
                }),
                "cccc3333-task" => Some(crate::models::RemotePrInfo {
                    url: task.pr_url.clone(),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T01:00:00Z".into()),
                    head_ref_oid: Some(head_c.clone()),
                }),
                "dddd4444-task" => Some(crate::models::RemotePrInfo {
                    url: task.pr_url.clone(),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T01:00:00Z".into()),
                    head_ref_oid: Some(head_d_pr.clone()),
                }),
                _ => None,
            };
            git::evaluate_worktree_cleanup_safety_with_pr(
                &task.workdir,
                task.base_branch.as_deref(),
                has_live_peer,
                pr.as_ref(),
            )
        };

        // 1. Dry-run reports 1 cleanable + 3 skipped without mutating disk or DB
        let dry_report = orch
            .git_service
            .cleanup_merged_worktrees_with_evaluator(Some("clean-demo"), true, |_| {}, mock_eval)
            .unwrap();
        assert!(dry_report.dry_run);
        assert_eq!(dry_report.scanned_count, 4);
        assert_eq!(dry_report.cleaned.len(), 1);
        assert_eq!(dry_report.cleaned[0].task_id, "aaaa1111-task");
        assert_eq!(dry_report.skipped.len(), 3);
        assert!(Path::new(&task_merged.workdir).exists());
        assert_eq!(db.get_task("aaaa1111-task").unwrap().unwrap().status, "done");

        // 2. Real cleanup removes ONLY task A, preserves B/C/D/E
        let real_report = orch
            .git_service
            .cleanup_merged_worktrees_with_evaluator(Some("clean-demo"), false, |_| {}, mock_eval)
            .unwrap();
        assert!(!real_report.dry_run);
        assert_eq!(real_report.cleaned.len(), 1);
        assert_eq!(real_report.cleaned[0].task_id, "aaaa1111-task");
        assert_eq!(real_report.skipped.len(), 3);
        assert!(!Path::new(&task_merged.workdir).exists());
        assert!(Path::new(&task_open.workdir).exists());
        assert!(Path::new(&task_dirty.workdir).exists());
        assert!(Path::new(&task_extra.workdir).exists());
        assert!(Path::new(&task_running.workdir).exists());

        let cleaned_a = db.get_task("aaaa1111-task").unwrap().unwrap();
        assert_eq!(cleaned_a.status, "archived");
        assert_eq!(cleaned_a.isolation_type, crate::models::ISOLATION_WORKTREE_CLEANED);
        assert_eq!(cleaned_a.workdir, repo_str);
        assert!(cleaned_a.agy_conversation_id.is_none());
        assert_eq!(cleaned_a.diff_files_count, 0);
        assert!(!cleaned_a.tracks_code_diff());

        // 3. Plan A restoration: advance main, unarchive A, and restore fresh worktree
        std::fs::write(repo_dir.join("after_merge.txt"), "from main\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "main advanced"]);

        orch.unarchive_task("aaaa1111-task").unwrap();
        let unarchived_a = db.get_task("aaaa1111-task").unwrap().unwrap();
        assert_eq!(unarchived_a.status, "done");
        let restored_a = orch
            .task_service
            .ensure_worktree_for_cleaned_task(&unarchived_a)
            .unwrap();
        assert_eq!(restored_a.isolation_type, crate::models::ISOLATION_MAIN_BRANCH);
        assert_eq!(restored_a.workdir, repo_str);
        assert!(restored_a
            .branch_name
            .as_deref()
            .is_some_and(|b| b != "main"));
        assert!(Path::new(&restored_a.workdir).join("after_merge.txt").exists());
        assert!(restored_a.pr_url.is_none());
        assert!(restored_a.agy_conversation_id.is_none());
        let events = db.list_task_events("aaaa1111-task", 20).unwrap();
        assert!(events.iter().any(|e| e.event_type == "worktree_restored"));

        // Release restored main-branch workspace and clean up temp worktrees & dirs
        let _ = git::cleanup_main_branch_workspace(
            &repo_str,
            restored_a.branch_name.as_deref(),
            restored_a.base_branch.as_deref(),
            true,
        );
        for t in [&task_open, &task_dirty, &task_extra, &task_running] {
            let _ = git::cleanup_worktree(&repo_str, &t.workdir, t.branch_name.as_deref(), true);
        }
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_cleanup_verified_safe_worktree_under_lock_toctou_and_standby_peer_fail_closed() {
        use super::VerifiedWorktreeCleanupOutcome;
        use crate::models::{
            TaskStatus, WorktreeCleanupBlockReason, WorktreeCleanupSafeReason,
            WorktreeCleanupSafety, ISOLATION_SHARED, ISOLATION_WORKTREE,
        };

        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-toctou-cleanup-{}",
            Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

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
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "base\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "initial"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let project = Project {
            id: "proj-toctou".into(),
            name: "toctou-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&project).unwrap();

        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "toctou-demo",
            "toctou-task-1",
            "TOCTOU test",
            ISOLATION_WORKTREE,
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let head_sha = git::head_commit_sha(Path::new(&wt.workdir)).unwrap();

        let task = Task {
            id: "toctou-task-1".into(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: "TOCTOU test".into(),
            prompt: "test".into(),
            status: crate::models::TaskStatus::Done.as_str().into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: ISOLATION_WORKTREE.into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: Some("https://github.com/acme/toctou/pull/1".into()),
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&task).unwrap();

        // Case 1: AlreadyMissing pre-check, but directory exists when lock is acquired -> Fail-Closed Skipped
        let already_missing_safety = WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::AlreadyMissing),
            block_reason: None,
            detail: "missing".into(),
            pr_url: task.pr_url.clone(),
            pr_state: Some("merged".into()),
            verified_head_sha: None,
        };
        let out_missing = orch
            .git_service
            .cleanup_verified_safe_worktree_under_lock(
                &task,
                &project,
                &already_missing_safety,
                task.pr_url.clone(),
                "archived",
                "test",
                None,
                false,
                &|_| {},
            )
            .unwrap();
        assert!(matches!(
            out_missing,
            VerifiedWorktreeCleanupOutcome::Skipped(item)
                if item.reason == WorktreeCleanupBlockReason::UnmergedChanges
        ));
        assert!(Path::new(&task.workdir).exists());

        // Case 2: Existing directory with verified_head_sha == None -> Fail-Closed Skipped
        let no_head_safety = WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::PrMerged),
            block_reason: None,
            detail: "merged".into(),
            pr_url: task.pr_url.clone(),
            pr_state: Some("merged".into()),
            verified_head_sha: None,
        };
        let out_no_head = orch
            .git_service
            .cleanup_verified_safe_worktree_under_lock(
                &task,
                &project,
                &no_head_safety,
                task.pr_url.clone(),
                "archived",
                "test",
                None,
                false,
                &|_| {},
            )
            .unwrap();
        assert!(matches!(
            out_no_head,
            VerifiedWorktreeCleanupOutcome::Skipped(item)
                if item.reason == WorktreeCleanupBlockReason::UnmergedChanges
        ));
        assert!(Path::new(&task.workdir).exists());

        // Case 3: Non-git directory at workdir path -> Fail-Closed NotAGitRepo
        let non_git_dir = base_dir.join("not-a-git-dir");
        std::fs::create_dir_all(&non_git_dir).unwrap();
        let mut non_git_task = task.clone();
        non_git_task.id = "toctou-task-nongit".into();
        non_git_task.workdir = non_git_dir.to_string_lossy().to_string();
        db.insert_task(&non_git_task).unwrap();
        let valid_head_safety = WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::PrMerged),
            block_reason: None,
            detail: "merged".into(),
            pr_url: task.pr_url.clone(),
            pr_state: Some("merged".into()),
            verified_head_sha: Some(head_sha.clone()),
        };
        let out_nongit = orch
            .git_service
            .cleanup_verified_safe_worktree_under_lock(
                &non_git_task,
                &project,
                &valid_head_safety,
                non_git_task.pr_url.clone(),
                "archived",
                "test",
                None,
                false,
                &|_| {},
            )
            .unwrap();
        assert!(matches!(
            out_nongit,
            VerifiedWorktreeCleanupOutcome::Skipped(item)
                if item.reason == WorktreeCleanupBlockReason::NotAGitRepo
        ));
        assert!(non_git_dir.exists());

        // Case 4: Standby peer sharing the same worktree -> Fail-Closed SharedWithActiveTask
        let mut standby_peer = task.clone();
        standby_peer.id = "toctou-standby-peer".into();
        standby_peer.status = TaskStatus::Standby.as_str().into();
        standby_peer.isolation_type = ISOLATION_SHARED.into();
        standby_peer.pr_url = None;
        db.insert_task(&standby_peer).unwrap();

        let out_standby = orch
            .git_service
            .cleanup_verified_safe_worktree_under_lock(
                &task,
                &project,
                &valid_head_safety,
                task.pr_url.clone(),
                "archived",
                "test",
                None,
                false,
                &|_| {},
            )
            .unwrap();
        assert!(matches!(
            out_standby,
            VerifiedWorktreeCleanupOutcome::Skipped(item)
                if item.reason == WorktreeCleanupBlockReason::SharedWithActiveTask
        ));
        assert!(Path::new(&task.workdir).exists());
        let standby_after = db.get_task("toctou-standby-peer").unwrap().unwrap();
        assert_eq!(standby_after.isolation_type, ISOLATION_SHARED);
        assert_eq!(standby_after.workdir, task.workdir);

        let _ = git::cleanup_worktree(&repo_str, &task.workdir, task.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_get_task_diff_is_strictly_readonly_and_shows_merged_branch_history() {
        use std::sync::Mutex;

        #[derive(Default)]
        struct RecordingHost {
            events: Mutex<Vec<String>>,
        }
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, _payload: serde_json::Value) {
                self.events.lock().unwrap().push(event.to_string());
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-readonly-diff-{}",
            Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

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
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "base\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "init"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let host = Arc::new(RecordingHost::default());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            host.clone(),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-ro-diff".into(),
            name: "ro-diff-demo".into(),
            path: repo_str.clone(),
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

        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "ro-diff-demo",
            "task-ro-merged",
            "Feature to merge",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let baseline = git::snapshot_workspace_baseline(Path::new(&wt.workdir)).unwrap();

        std::fs::write(Path::new(&wt.workdir).join("merged_mod.rs"), "pub fn ok() {}\nline2\n")
            .unwrap();
        run_git(&wt.workdir, &["add", "-A"]);
        run_git(&wt.workdir, &["commit", "-m", "feat: merged_mod"]);

        db.insert_task(&Task {
            id: "task-ro-merged".into(),
            project_id: "proj-ro-diff".into(),
            project_name: "ro-diff-demo".into(),
            title: "Feature to merge".into(),
            prompt: "implement".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 2,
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
        db.set_task_workspace_baseline_if_absent("task-ro-merged", &baseline)
            .unwrap();

        // Merge worktree locally into main (without deleting worktree)
        let merge_res = git::merge_worktree(
            &repo_str,
            &wt.workdir,
            wt.branch_name.as_deref().unwrap(),
            "main",
            "Feature to merge",
        )
        .unwrap();
        assert!(merge_res.success);

        host.events.lock().unwrap().clear();

        // Querying `get_task_diff` on the merged worktree:
        // 1. Returns the full historical diff (`DiffScope::MergedBranch`, 1 file +2 -0)
        // 2. Does NOT mutate DB diff stats or `updated_at`
        // 3. Does NOT emit `task-updated`
        let diff = orch.get_task_diff("task-ro-merged").unwrap();
        assert_eq!(diff.scope, crate::models::DiffScope::MergedBranch);
        assert_eq!(diff.base_ref.as_deref(), Some("main"));
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "merged_mod.rs");
        assert_eq!(diff.total_additions, 2);
        assert!(
            host.events.lock().unwrap().is_empty(),
            "read-only get_task_diff must emit zero host events"
        );
        let task_after = db.get_task("task-ro-merged").unwrap().unwrap();
        assert_eq!(task_after.diff_files_count, 1);
        assert_eq!(task_after.diff_additions, 2);
        assert_eq!(task_after.updated_at, now);

        // `get_task_git_context` accurately reports `branch_merged = true`
        let ctx = orch.get_task_git_context("task-ro-merged").unwrap();
        assert!(ctx.branch_merged);

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_unified_workspace_occupancy_lifecycle_dispatch_backoff_merge_release_and_reuse() {
        use crate::models::{
            DeliveryAction, DeliveryPolicy, DispatchTaskInput, Project, TaskStatus,
            ISOLATION_MAIN_BRANCH, ISOLATION_WORKTREE, ISOLATION_WORKTREE_CLEANED,
        };
        use crate::worker::permission::WorkspaceWritePolicy;
        use chrono::Utc;
        use std::path::Path;
        use std::process::Command;
        use std::sync::Arc;
        use uuid::Uuid;

        let base_dir =
            std::env::temp_dir().join(format!("baton-unified-e2e-{}", Uuid::new_v4()));
        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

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
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "initial"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        let project = Project {
            id: "proj-unified".into(),
            name: "unified-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("true".into()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&project).unwrap();
        let all_projects = db.list_projects().unwrap();

        let mk_input = |title: &str| DispatchTaskInput {
            project_id: "proj-unified".into(),
            title: title.into(),
            prompt: title.into(),
            isolation: None,
            mode: None,
            model: None,
            provider: Some("agy".into()),
            attachment_ids: vec![],
            depends_on: vec![],
            allow_mode_escalation: false,
            native_team: false,
            team_id: None,
            member_name: None,
            share_workdir_from_task_id: None,
            extra_dirs: vec![],
            start_immediately: false,
        };

        // 1. Task 1 on idle clean `main` -> allocates `main_branch` directly in main dir + switches branch
        let t1 = orch.dispatch_task(mk_input("First feature")).unwrap();
        assert_eq!(t1.isolation_type, ISOLATION_MAIN_BRANCH);
        assert_eq!(t1.workdir, repo_str);
        assert_eq!(t1.base_branch.as_deref(), Some("main"));
        let br1 = t1.branch_name.clone().unwrap();
        assert_ne!(br1, "main");
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some(br1.as_str()));

        // WorkspaceWritePolicy allows writes inside main_branch feature workspace (not ReadOnlyLocked)
        let pol1 = WorkspaceWritePolicy::for_task(&t1, Some(&project), &all_projects);
        assert!(!pol1.is_read_only_locked());
        assert!(pol1
            .check_file_write(Some(&serde_json::json!({ "Path": repo_dir.join("f1.txt") })), None)
            .is_ok());

        // Write a change on Task 1's feature branch
        std::fs::write(repo_dir.join("f1.txt"), "feature one\n").unwrap();
        let diff1 = orch.get_task_diff(&t1.id).unwrap();
        assert_eq!(diff1.files.len(), 1);
        assert_eq!(diff1.files[0].path, "f1.txt");

        // 2. Task 2 dispatched while Task 1 occupies main dir -> backs off to isolated `worktree` anchored to `main`!
        let t2 = orch.dispatch_task(mk_input("Second feature")).unwrap();
        assert_eq!(t2.isolation_type, ISOLATION_WORKTREE);
        assert_ne!(t2.workdir, repo_str);
        assert_eq!(t2.base_branch.as_deref(), Some("main"));

        // Materialize Task 2's worktree and verify it does NOT contain Task 1's changes
        let t2_plan = git::WorkdirPlan {
            isolation_type: ISOLATION_WORKTREE.into(),
            workdir: t2.workdir.clone(),
            branch_name: t2.branch_name.clone(),
            base_branch: t2.base_branch.clone(),
            start_point: Some("main".into()),
            needs_materialization: true,
        };
        git::create_worktree_dir(&repo_str, &t2_plan).unwrap();
        assert!(!Path::new(&t2.workdir).join("f1.txt").exists());
        std::fs::write(Path::new(&t2.workdir).join("f2.txt"), "feature two\n").unwrap();

        // Attempting to merge Task 2 locally while Task 1 occupies main dir MUST block safely
        orch.run_task_verification(&t2.id).await.unwrap();
        let blocked_t2 = orch.merge_task_worktree(&t2.id).unwrap();
        assert!(!blocked_t2.success);
        assert!(blocked_t2.message.contains("占用"));
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some(br1.as_str()));

        // 3. Verify + atomically merge & release Task 1 -> merges into `main`, switches back to `main`, deletes `br1`, archives!
        orch.run_task_verification(&t1.id).await.unwrap();
        let outcome1 = orch
            .deliver_task(&t1.id, DeliveryAction::MergeAndCleanup, true)
            .await
            .unwrap();
        assert!(outcome1.merged);
        assert!(outcome1.cleaned_up);
        assert!(outcome1.archived);
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br1));
        assert!(repo_dir.join("f1.txt").exists());
        let t1_after = db.get_task(&t1.id).unwrap().unwrap();
        assert_eq!(t1_after.isolation_type, ISOLATION_WORKTREE_CLEANED);
        assert_eq!(t1_after.status_enum(), Some(TaskStatus::Archived));

        // 4. Main directory is now free again -> Task 3 allocates `main_branch` cleanly!
        let t3 = orch.dispatch_task(mk_input("Third feature")).unwrap();
        assert_eq!(t3.isolation_type, ISOLATION_MAIN_BRANCH);
        let br3 = t3.branch_name.clone().unwrap();
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some(br3.as_str()));

        // Archiving untouched empty Task 3 automatically switches main dir back to `main` and releases occupancy!
        db.update_task_status_if(
            &t3.id,
            &[TaskStatus::Standby.as_str()],
            TaskStatus::Done.as_str(),
            Some("done"),
            Some("no edits"),
            None,
            None,
        )
        .unwrap();
        let arch3 = orch.archive_task_safe(&t3.id, false).unwrap();
        assert!(arch3.archived);
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br3));
        assert_eq!(
            db.get_task(&t3.id).unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE_CLEANED
        );

        let _ = git::cleanup_worktree(&repo_str, &t2.workdir, t2.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_main_branch_peer_isolation_protects_historical_cleaned_and_direct_tasks() {
        use crate::models::{
            CreateTeamInput, CreateTeamMemberInput, DispatchTaskInput, TaskStatus,
            WorkspaceAccessMode, ISOLATION_DIRECT, ISOLATION_MAIN_BRANCH,
            ISOLATION_WORKTREE_CLEANED,
        };
        use crate::orchestrator::Orchestrator;
        use crate::services::workspace_deliverable_service::resolve_workspace_owner_task_in_db;

        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-peer-iso-{}",
            uuid::Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

        let run_git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "test@local"]);
        run_git(&repo_dir, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
        run_git(&repo_dir, &["add", "-A"]);
        run_git(&repo_dir, &["commit", "-m", "initial"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let project = Project {
            id: "proj-peer".into(),
            name: "peer-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("true".into()),
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&project).unwrap();

        // Seed 2 unrelated tasks sharing `workdir == project.path`:
        // 1) Historical archived `worktree_cleaned` task with a persisted conversation ID
        // 2) Active standalone read-only `direct` task with a persisted conversation ID
        let hist_cleaned = Task {
            id: "hist-cleaned-1".into(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: "Historical cleaned task".into(),
            prompt: "done long ago".into(),
            status: TaskStatus::Archived.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: ISOLATION_WORKTREE_CLEANED.into(),
            workdir: repo_str.clone(),
            branch_name: Some("main".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: Some("conv-hist-cleaned".into()),
            latest_step_text: "archived".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".into()),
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
            access_mode: WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&hist_cleaned).unwrap();

        let mut active_direct = hist_cleaned.clone();
        active_direct.id = "active-direct-1".into();
        active_direct.title = "Active read-only direct task".into();
        active_direct.status = TaskStatus::Running.as_str().into();
        active_direct.isolation_type = ISOLATION_DIRECT.into();
        active_direct.agy_conversation_id = Some("conv-active-direct".into());
        active_direct.access_mode = WorkspaceAccessMode::ReadOnly;
        db.insert_task(&active_direct).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        let assert_historical_intact = |stage: &str| {
            let hc = db.get_task("hist-cleaned-1").unwrap().unwrap();
            assert_eq!(
                hc.isolation_type, ISOLATION_WORKTREE_CLEANED,
                "[{}] historical worktree_cleaned isolation_type was corrupted",
                stage
            );
            assert_eq!(
                hc.agy_conversation_id.as_deref(),
                Some("conv-hist-cleaned"),
                "[{}] historical worktree_cleaned conversation_id was wiped",
                stage
            );
            let ad = db.get_task("active-direct-1").unwrap().unwrap();
            assert_eq!(
                ad.isolation_type, ISOLATION_DIRECT,
                "[{}] unrelated direct task isolation_type was corrupted",
                stage
            );
            assert_eq!(
                ad.agy_conversation_id.as_deref(),
                Some("conv-active-direct"),
                "[{}] unrelated direct task conversation_id was wiped",
                stage
            );
        };

        let mk_input = |title: &str| DispatchTaskInput {
            project_id: project.id.clone(),
            title: title.to_string(),
            prompt: title.to_string(),
            isolation: None,
            mode: Some("auto".into()),
            model: None,
            provider: Some("agy".into()),
            attachment_ids: vec![],
            depends_on: vec![],
            allow_mode_escalation: false,
            native_team: false,
            team_id: None,
            member_name: None,
            share_workdir_from_task_id: None,
            extra_dirs: vec![],
            start_immediately: false,
        };

        // 1. Merge main_branch task -> switches back to main, preserves historical tasks
        let t_merge = orch.dispatch_task(mk_input("Merge feature")).unwrap();
        assert_eq!(t_merge.isolation_type, ISOLATION_MAIN_BRANCH);
        let br_merge = t_merge.branch_name.clone().unwrap();

        // Standalone read-only direct task MUST NOT resolve its workspace owner to t_merge
        let resolved = resolve_workspace_owner_task_in_db(&db, &active_direct);
        assert_eq!(
            resolved.id, active_direct.id,
            "standalone direct task must not hijack unrelated main_branch task"
        );

        // Push fails closed if main dir is manually switched away from task branch
        run_git(&repo_dir, &["checkout", "main"]);
        let push_err = orch
            .push_task_branch(&t_merge.id)
            .expect_err("push must fail closed when main repo is not on task branch");
        assert!(push_err.to_string().contains("不一致"));
        run_git(&repo_dir, &["checkout", &br_merge]);

        std::fs::write(repo_dir.join("merge_f.txt"), "merged\n").unwrap();
        orch.run_task_verification(&t_merge.id).await.unwrap();
        let merge_res = orch.merge_task_worktree(&t_merge.id).unwrap();
        assert!(merge_res.success, "merge failed: {}", merge_res.message);
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br_merge));
        assert_historical_intact("after merge_task_worktree");

        // 2. Explicit cleanup_task_worktree succeeds even with unrelated running direct task
        let t_clean = orch.dispatch_task(mk_input("Cleanup feature")).unwrap();
        assert_eq!(t_clean.isolation_type, ISOLATION_MAIN_BRANCH);
        let br_clean = t_clean.branch_name.clone().unwrap();
        orch.cleanup_task_worktree(&t_clean.id, true).unwrap();
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br_clean));
        assert_historical_intact("after cleanup_task_worktree");

        // 3. Empty archive_task_safe auto-releases main_branch despite historical tasks
        let t_arch = orch.dispatch_task(mk_input("Empty archive feature")).unwrap();
        assert_eq!(t_arch.isolation_type, ISOLATION_MAIN_BRANCH);
        let br_arch = t_arch.branch_name.clone().unwrap();
        db.update_task_status_if(
            &t_arch.id,
            &[TaskStatus::Standby.as_str()],
            TaskStatus::Done.as_str(),
            Some("done"),
            Some("no edits"),
            None,
            None,
        )
        .unwrap();
        let arch_res = orch.archive_task_safe(&t_arch.id, false).unwrap();
        assert!(arch_res.archived);
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br_arch));
        assert_historical_intact("after archive_task_safe");

        // 4. delete_task releases main_branch despite historical tasks
        let t_del = orch.dispatch_task(mk_input("Delete feature")).unwrap();
        assert_eq!(t_del.isolation_type, ISOLATION_MAIN_BRANCH);
        let br_del = t_del.branch_name.clone().unwrap();
        orch.delete_task(&t_del.id).unwrap();
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br_del));
        assert_historical_intact("after delete_task");

        // 5. disband_team + WorktreeCleanupService releases main_branch despite historical tasks
        let team_detail = orch
            .create_team(CreateTeamInput {
                title: "Main branch team".into(),
                goal: "Test clean disband".into(),
                project: Some(project.id.clone()),
                max_handoff_rounds: None,
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![CreateTeamMemberInput {
                    member_name: "coder".into(),
                    project: project.id.clone(),
                    title: None,
                    prompt: "work".into(),
                    provider: Some("agy".into()),
                    model: None,
                    isolation: None,
                    share_workdir_with: None,
                    access_mode: WorkspaceAccessMode::ReadWrite,
                    mount_members: vec![],
                    depends_on_members: vec![],
                    context_from_task_ids: vec![],
                    start_immediately: false,
                    native_team: false,
                }],
            })
            .unwrap();
        let member = &team_detail.members[0];
        assert_eq!(member.isolation_type, ISOLATION_MAIN_BRANCH);
        let br_team = member.branch_name.clone().unwrap();
        orch.disband_team(&team_detail.team.id).unwrap();
        orch.worktree_cleanup_service
            .drain_pending_cleanups_blocking();
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(!git::branch_exists(&repo_str, &br_team));
        assert_historical_intact("after disband_team");

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_prepare_task_pr_payload_uses_commits_diff_verification_and_team_conclusion() {
        let base_dir = std::env::temp_dir().join(format!(
            "baton-pr-payload-int-{}",
            Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
        let bare_dir = base_dir.join("origin.git");
        let db_dir = base_dir.join("db");
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&bare_dir).unwrap();
        std::fs::create_dir_all(&db_dir).unwrap();

        let run_git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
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
        run_git(&bare_dir, &["init", "--bare"]);
        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "test@local"]);
        run_git(&repo_dir, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&repo_dir, &["add", "-A"]);
        run_git(&repo_dir, &["commit", "-m", "initial"]);
        run_git(
            &repo_dir,
            &["remote", "add", "origin", &bare_dir.to_string_lossy()],
        );
        run_git(&repo_dir, &["push", "-u", "origin", "main"]);

        let db = Arc::new(Database::open(db_dir.join("data.db")).unwrap());
        let orch = crate::orchestrator::Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let project = Project {
            id: "proj-pr-payload".into(),
            name: "demo-repo".into(),
            path: repo_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("true".into()),
            delivery_policy: crate::models::DeliveryPolicy::CreateDraftPr,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&project).unwrap();

        let team = crate::models::Team {
            id: "team-pr-payload".into(),
            title: "优化自动创建 PR 标题与正文生成写审小队".into(),
            goal: "结合 commit、变更文件、验证凭证和小队结论生成高质量 PR".into(),
            status: crate::models::TeamStatus::Completed.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 1,
            conclusion_markdown: "### 审查结论\n\n代码结构清晰，全部验证门禁通过，建议合入。".into(),
            conclusion_source: crate::models::TeamConclusionSource::ExplicitBoard,
            conclusion_author: "reviewer".into(),
            conclusion_updated_at: Some(now),
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        let wt_root = base_dir.join("worktrees");
        let wt = git::prepare_workdir_in_root(
            &project.path,
            &project.name,
            "task-pr-1",
            "优化 PR",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        // Make 2 real commits inside worktree
        std::fs::write(
            Path::new(&wt.workdir).join("pr_content.rs"),
            "pub fn synthesize() {}\n",
        )
        .unwrap();
        run_git(Path::new(&wt.workdir), &["add", "-A"]);
        run_git(
            Path::new(&wt.workdir),
            &["commit", "-m", "feat(pr): add PR content synthesizer"],
        );
        std::fs::write(
            Path::new(&wt.workdir).join("pr_test.rs"),
            "#[test] fn ok() {}\n",
        )
        .unwrap();
        run_git(Path::new(&wt.workdir), &["add", "-A"]);
        run_git(
            Path::new(&wt.workdir),
            &["commit", "-m", "test(pr): add synthesis unit tests"],
        );

        let task = Task {
            id: "task-pr-1".into(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: "coder".into(),
            prompt: "实现 PR 优化".into(),
            status: crate::models::TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: Some(br.clone()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("已完成 PR 标题和正文生成逻辑改造。".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 2,
            diff_additions: 2,
            diff_deletions: 0,
            team_id: Some(team.id.clone()),
            member_name: "coder".into(),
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

        // Run real deterministic verification to create a fresh VerificationReceipt
        let receipt = orch.run_task_verification(&task.id).await.unwrap();
        assert!(receipt.passed);

        // 1. Auto-delivery path (title=None, body=None, draft=true) generates structured title & body
        let (prepared, body) = orch
            .git_service
            .prepare_task_pr_payload(&task, &project, &br, "main", None, None, true)
            .unwrap();

        assert_eq!(
            prepared.resolved_title,
            "feat(pr): 优化自动创建 PR 标题与正文生成"
        );
        assert!(body.contains("## Summary"));
        assert!(body.contains("已完成 PR 标题和正文生成逻辑改造。"));
        assert!(body.contains("## Team Conclusion"));
        assert!(body.contains("_Conclusion by @reviewer_"));
        assert!(body.contains("代码结构清晰，全部验证门禁通过，建议合入。"));
        assert!(body.contains("## Changes"));
        assert!(body.contains("`pr_content.rs`"));
        assert!(body.contains("`pr_test.rs`"));
        assert!(body.contains("## Commits"));
        assert!(body.contains("feat(pr): add PR content synthesizer"));
        assert!(body.contains("test(pr): add synthesis unit tests"));
        assert!(body.contains("## Verification"));
        assert!(body.contains("Passed (verified against current worktree tree)"));
        assert!(body.contains("`true`"));

        // 2. If sub-agent already created a PR (`task.pr_url` set), `create_task_pr` pushes and reuses it
        let existing_pr = "https://github.com/acme/demo-repo/pull/77";
        db.update_task_pr_url(&task.id, Some(existing_pr)).unwrap();
        let pr_res = orch
            .create_task_pr(&task.id, None, None, true, Some("main"))
            .unwrap();
        assert_eq!(pr_res.pr_url, existing_pr);
        assert!(!pr_res.created);
        assert!(!pr_res.used_fallback_url);

        let _ = git::cleanup_worktree(&project.path, &wt.workdir, Some(&br), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
