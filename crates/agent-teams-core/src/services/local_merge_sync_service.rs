//! Ultra-lightweight local branch merge sensing service (`LocalMergeSyncService`, P2).
//!
//! Detects manual local merges (`git merge <branch>` in an external terminal) with near-zero cost:
//! 1. Early-returns with 0 I/O when no terminal `worktree` task exists.
//! 2. Reads `.git/refs/heads/<base_branch>` (and `.git/packed-refs`) purely via `std::fs` (<0.1ms,
//!    0 subprocesses) and compares against `last_seen_base_sha[project_id]`.
//! 3. Only when the base branch tip SHA actually changes (or on first observation with candidates),
//!    runs 1 single `git branch --merged <base_branch>` per changed project.
//! 4. For every terminal worktree task whose branch is confirmed locally merged and clean, enqueues
//!    a persistent cleanup job into `WorktreeCleanupService` (which enforces fixed lock ordering
//!    and the 2ms TOCTOU pre-delete gate before removing disk directories).

use crate::db::Database;
use crate::git;
use crate::logging;
use crate::models::{Project, Task, TaskStatus, ISOLATION_WORKTREE};
use crate::services::attention_service::AttentionService;
use crate::services::worktree_cleanup_service::{
    build_standalone_worktree_cleanup_job, WorktreeCleanupService,
};
use anyhow::Result;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

const LOCAL_MERGE_SYNC_INTERVAL: Duration = Duration::from_secs(20);

/// Summary report of a single `LocalMergeSyncService::scan_once` pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalMergeSyncReport {
    pub projects_checked: usize,
    pub projects_changed: usize,
    pub matched_task_ids: Vec<String>,
    pub enqueued_cleanups: usize,
}

/// Explicit dependency bundle for constructing [`LocalMergeSyncService`].
pub struct LocalMergeSyncServiceDeps {
    pub db: Arc<Database>,
    pub worktree_cleanup_service: Arc<WorktreeCleanupService>,
    pub attention_service: Arc<AttentionService>,
    pub shutting_down: Arc<AtomicBool>,
}

pub struct LocalMergeSyncService {
    db: Arc<Database>,
    worktree_cleanup_service: Arc<WorktreeCleanupService>,
    attention_service: Arc<AttentionService>,
    shutting_down: Arc<AtomicBool>,
    wakeup_notify: Arc<Notify>,
    /// Keyed by `(project_id, effective_base_branch)` so multi-base repositories
    /// (e.g. `main` + `release/*`) track each base branch tip independently.
    last_seen_base_sha: Mutex<HashMap<(String, String), String>>,
    scan_lock: Mutex<()>,
}

impl LocalMergeSyncService {
    pub fn new(deps: LocalMergeSyncServiceDeps) -> Self {
        Self {
            db: deps.db,
            worktree_cleanup_service: deps.worktree_cleanup_service,
            attention_service: deps.attention_service,
            shutting_down: deps.shutting_down,
            wakeup_notify: Arc::new(Notify::new()),
            last_seen_base_sha: Mutex::new(HashMap::new()),
            scan_lock: Mutex::new(()),
        }
    }

    /// Non-blocking focus wakeup triggered when the user switches back to the app window.
    pub fn notify_focus_wakeup(&self) {
        self.wakeup_notify.notify_one();
    }

    /// Executes one lightweight local-merge sensing pass (safe to invoke on a blocking thread).
    pub fn scan_once(&self) -> Result<LocalMergeSyncReport> {
        let _scan_guard = self.scan_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut report = LocalMergeSyncReport::default();

        let all_tasks = self.db.list_tasks(true)?;
        let projects_by_id: HashMap<String, Project> = self
            .db
            .list_projects()?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();

        // Group candidate standalone, non-error terminal `worktree` tasks by
        // `(project_id, effective_base_branch)`:
        // - Team member tasks (`team_id.is_some()`) are managed strictly through team lifecycle
        //   under `team_lock` and MUST NOT be enqueued as standalone (`team_id: None`) jobs.
        // - `TaskStatus::Error` tasks are preserved for user inspection and never silently archived.
        let mut default_base_cache: HashMap<String, String> = HashMap::new();
        let mut candidates_by_base: HashMap<(String, String), Vec<Task>> = HashMap::new();
        for task in all_tasks {
            if task.team_id.is_some()
                || task.isolation_type != ISOLATION_WORKTREE
                || !task.is_terminal()
                || task.has_status(TaskStatus::Error)
            {
                continue;
            }
            if task
                .branch_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                continue;
            }
            let Some(project) = projects_by_id.get(&task.project_id) else {
                continue;
            };
            if project.is_builtin_workspace() || !Path::new(&project.path).exists() {
                continue;
            }
            let effective_base = task
                .base_branch
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    default_base_cache
                        .entry(project.id.clone())
                        .or_insert_with(|| git::detect_default_base_branch(&project.path))
                        .clone()
                });
            candidates_by_base
                .entry((task.project_id.clone(), effective_base))
                .or_default()
                .push(task);
        }

        if candidates_by_base.is_empty() {
            return Ok(report);
        }

        let mut jobs_to_enqueue = Vec::new();
        let mut should_refresh_attention = false;

        for ((project_id, effective_base), tasks) in candidates_by_base {
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            let Some(project) = projects_by_id.get(&project_id) else {
                continue;
            };
            let project_path = Path::new(&project.path);

            report.projects_checked += 1;

            // Step 1: <0.1ms zero-subprocess ref sentinel check per `(project_id, effective_base)`.
            let Some(current_sha) = git::read_local_branch_head_fast(project_path, &effective_base)
            else {
                continue;
            };

            let cache_key = (project_id.clone(), effective_base.clone());
            let unchanged = {
                let cache = self
                    .last_seen_base_sha
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                cache.get(&cache_key).map(String::as_str) == Some(current_sha.as_str())
            };
            if unchanged {
                continue;
            }

            // Step 2: Single `git branch --merged <effective_base>` per changed `(project, base)`.
            // Only update `last_seen_base_sha` AFTER this succeeds so transient git failures retry.
            let Ok(merged_branches) =
                git::list_merged_local_branches(&project.path, &effective_base)
            else {
                continue;
            };
            self.last_seen_base_sha
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(cache_key, current_sha);
            report.projects_changed += 1;

            for task in tasks {
                let Some(br) = task
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                if br == effective_base || !merged_branches.contains_key(br) {
                    continue;
                }
                if !Path::new(&task.workdir).exists() {
                    continue;
                }

                // Ensure the branch genuinely merged commits (avoid silently deleting brand-new
                // untouched 0-commit worktrees while the user hasn't archived them) AND is clean.
                let baseline = self
                    .db
                    .get_task_workspace_baseline(&task.id)
                    .ok()
                    .flatten();
                let has_historical_diff = task.diff_files_count > 0
                    || task.diff_additions > 0
                    || task.diff_deletions > 0;
                if !git::is_worktree_branch_locally_merged(
                    &task.workdir,
                    Some(&effective_base),
                    baseline.as_ref(),
                    has_historical_diff,
                ) {
                    continue;
                }
                if !git::is_worktree_safe_to_clean_local(
                    &task.workdir,
                    Some(&effective_base),
                    task.merged_pr_head_sha.as_deref(),
                ) {
                    continue;
                }

                report.matched_task_ids.push(task.id.clone());
                should_refresh_attention = true;
                jobs_to_enqueue.push(build_standalone_worktree_cleanup_job(
                    &task,
                    &effective_base,
                ));
            }
        }

        if !jobs_to_enqueue.is_empty() {
            let inserted = self
                .worktree_cleanup_service
                .enqueue_and_notify(&jobs_to_enqueue)?;
            report.enqueued_cleanups = inserted;
        }

        if should_refresh_attention {
            self.attention_service.emit_inbox_updated();
        }

        Ok(report)
    }

    /// Background patrol loop woken by `window.focus` or every 20s.
    pub async fn run_loop(self: Arc<Self>) {
        let mut interval = tokio::time::interval(LOCAL_MERGE_SYNC_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = interval.tick() => {}
                _ = self.wakeup_notify.notified() => {}
            }
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }

            let svc = Arc::clone(&self);
            match tokio::task::spawn_blocking(move || svc.scan_once()).await {
                Ok(Ok(report)) => {
                    if !report.matched_task_ids.is_empty() {
                        logging::info(
                            "local-merge-sync",
                            &format!(
                                "检测到 {} 个已合入本地主分支的 Worktree，入队后台清理 {} 个",
                                report.matched_task_ids.len(),
                                report.enqueued_cleanups
                            ),
                        );
                    }
                }
                Ok(Err(e)) => {
                    logging::warn("local-merge-sync", &format!("本地合并感知巡检失败: {}", e));
                }
                Err(e) => {
                    logging::warn(
                        "local-merge-sync",
                        &format!("本地合并感知后台任务异常: {}", e),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoopHostBridge;
    use crate::models::{DeliveryPolicy, Project, Task, TaskStatus, ISOLATION_WORKTREE_CLEANED};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::process::Command;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_local_merge_sync_sentinel_detects_merge_skips_unchanged_and_enqueues_cleanup() {
        let base_dir =
            std::env::temp_dir().join(format!("baton-local-merge-sync-{}", Uuid::new_v4()));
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
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();

        db.upsert_project(&Project {
            id: "proj-lm".into(),
            name: "lm-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "lm-demo",
            "eeee5555-lm",
            "manual local merge",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();
        let baseline = git::snapshot_workspace_baseline(Path::new(&wt.workdir)).unwrap();

        // Commit work in feature branch
        std::fs::write(Path::new(&wt.workdir).join("feat.rs"), "pub fn lm() {}\n").unwrap();
        run_git(&wt.workdir, &["add", "-A"]);
        run_git(&wt.workdir, &["commit", "-m", "feat: local merge test"]);

        db.insert_task(&Task {
            id: "task-lm-1".into(),
            project_id: "proj-lm".into(),
            project_name: "lm-demo".into(),
            title: "manual local merge".into(),
            prompt: "work".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: ISOLATION_WORKTREE.into(),
            workdir: wt.workdir.clone(),
            branch_name: Some(br.clone()),
            base_branch: Some("main".into()),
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
        db.set_task_workspace_baseline_if_absent("task-lm-1", &baseline)
            .unwrap();

        // Scan 1 before merge: primes ref cache, finds 0 merged tasks
        let r1 = orch.local_merge_sync_service.scan_once().unwrap();
        assert_eq!(r1.projects_checked, 1);
        assert_eq!(r1.projects_changed, 1);
        assert!(r1.matched_task_ids.is_empty());

        // Scan 2 with unchanged base ref: 0 git subprocesses (`projects_changed == 0`)
        let r2 = orch.local_merge_sync_service.scan_once().unwrap();
        assert_eq!(r2.projects_checked, 1);
        assert_eq!(r2.projects_changed, 0);

        // User manually merges branch in external terminal
        run_git(&repo_str, &["merge", "--no-ff", &br, "-m", "manual merge"]);

        // Scan 3 detects base SHA changed -> runs 1 `git branch --merged` -> enqueues cleanup!
        let r3 = orch.local_merge_sync_service.scan_once().unwrap();
        assert_eq!(r3.projects_changed, 1);
        assert_eq!(r3.matched_task_ids, vec!["task-lm-1".to_string()]);
        assert_eq!(r3.enqueued_cleanups, 1);

        // Drain background cleanup worker -> worktree removed, task archived & marked cleaned
        let drained = orch
            .worktree_cleanup_service
            .drain_pending_cleanups_blocking();
        assert_eq!(drained, 1);
        assert!(!Path::new(&wt.workdir).exists());
        let task_after = db.get_task("task-lm-1").unwrap().unwrap();
        assert_eq!(task_after.isolation_type, ISOLATION_WORKTREE_CLEANED);
        assert_eq!(task_after.status, TaskStatus::Archived.as_str());

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_local_merge_sync_skips_team_and_error_tasks_and_tracks_multiple_base_branches() {
        let base_dir =
            std::env::temp_dir().join(format!("baton-local-merge-multi-{}", Uuid::new_v4()));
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
        // Create a second base branch `release/v1`
        run_git(&repo_str, &["branch", "release/v1"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();

        db.upsert_project(&Project {
            id: "proj-multi".into(),
            name: "multi-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        db.insert_team(&crate::models::Team {
            id: "team-skip".into(),
            title: "Team Skip".into(),
            goal: "Stay team-managed".into(),
            status: crate::models::TeamStatus::Completed.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        // 1. Standalone task based on `main` (not yet merged)
        let wt_main = git::prepare_workdir_in_root(
            &repo_str,
            "multi-demo",
            "1111aaaa-main",
            "main feature",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        std::fs::write(Path::new(&wt_main.workdir).join("m.txt"), "m\n").unwrap();
        run_git(&wt_main.workdir, &["add", "-A"]);
        run_git(&wt_main.workdir, &["commit", "-m", "feat: main work"]);

        // 2. Standalone task based on `release/v1` (will be merged into `release/v1`)
        run_git(&repo_str, &["checkout", "release/v1"]);
        let wt_rel = git::prepare_workdir_in_root(
            &repo_str,
            "multi-demo",
            "2222bbbb-rel",
            "release fix",
            "worktree",
            1,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_rel = wt_rel.branch_name.clone().unwrap();
        let bl_rel = git::snapshot_workspace_baseline(Path::new(&wt_rel.workdir)).unwrap();
        std::fs::write(Path::new(&wt_rel.workdir).join("rel.txt"), "r\n").unwrap();
        run_git(&wt_rel.workdir, &["add", "-A"]);
        run_git(&wt_rel.workdir, &["commit", "-m", "fix: release"]);
        run_git(&repo_str, &["checkout", "main"]);

        // 3. Team member task merged into `main` -> MUST be ignored by LocalMergeSyncService
        let wt_team = git::prepare_workdir_in_root(
            &repo_str,
            "multi-demo",
            "3333cccc-team",
            "team member work",
            "worktree",
            2,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_team = wt_team.branch_name.clone().unwrap();
        let bl_team = git::snapshot_workspace_baseline(Path::new(&wt_team.workdir)).unwrap();
        std::fs::write(Path::new(&wt_team.workdir).join("team.txt"), "t\n").unwrap();
        run_git(&wt_team.workdir, &["add", "-A"]);
        run_git(&wt_team.workdir, &["commit", "-m", "feat: team"]);
        run_git(&repo_str, &["merge", "--no-ff", &br_team, "-m", "merge team"]);

        // 4. Standalone `Error` task merged into `main` -> MUST be preserved, never silently archived
        let wt_err = git::prepare_workdir_in_root(
            &repo_str,
            "multi-demo",
            "4444dddd-err",
            "errored task",
            "worktree",
            3,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_err = wt_err.branch_name.clone().unwrap();
        let bl_err = git::snapshot_workspace_baseline(Path::new(&wt_err.workdir)).unwrap();
        std::fs::write(Path::new(&wt_err.workdir).join("err.txt"), "e\n").unwrap();
        run_git(&wt_err.workdir, &["add", "-A"]);
        run_git(&wt_err.workdir, &["commit", "-m", "feat: err"]);
        run_git(&repo_str, &["merge", "--no-ff", &br_err, "-m", "merge err"]);

        let mk = |id: &str,
                  status: TaskStatus,
                  wd: &str,
                  br: Option<String>,
                  base: &str,
                  team_id: Option<&str>| Task {
            id: id.into(),
            project_id: "proj-multi".into(),
            project_name: "multi-demo".into(),
            title: id.into(),
            prompt: "work".into(),
            status: status.as_str().into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: ISOLATION_WORKTREE.into(),
            workdir: wd.into(),
            branch_name: br,
            base_branch: Some(base.into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "settled".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
            diff_deletions: 0,
            team_id: team_id.map(str::to_string),
            member_name: team_id.map(|_| "coder".to_string()).unwrap_or_default(),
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

        db.insert_task(&mk(
            "t-main",
            TaskStatus::Done,
            &wt_main.workdir,
            wt_main.branch_name.clone(),
            "main",
            None,
        ))
        .unwrap();
        db.insert_task(&mk(
            "t-rel",
            TaskStatus::Done,
            &wt_rel.workdir,
            Some(br_rel.clone()),
            "release/v1",
            None,
        ))
        .unwrap();
        db.set_task_workspace_baseline_if_absent("t-rel", &bl_rel)
            .unwrap();
        db.insert_task(&mk(
            "t-team",
            TaskStatus::Done,
            &wt_team.workdir,
            Some(br_team.clone()),
            "main",
            Some("team-skip"),
        ))
        .unwrap();
        db.set_task_workspace_baseline_if_absent("t-team", &bl_team)
            .unwrap();
        db.insert_task(&mk(
            "t-err",
            TaskStatus::Error,
            &wt_err.workdir,
            Some(br_err.clone()),
            "main",
            None,
        ))
        .unwrap();
        db.set_task_workspace_baseline_if_absent("t-err", &bl_err)
            .unwrap();

        // Prime both `(proj-multi, main)` and `(proj-multi, release/v1)` caches:
        // neither `t-team` nor `t-err` nor unmerged `t-main`/`t-rel` should match.
        let r1 = orch.local_merge_sync_service.scan_once().unwrap();
        assert_eq!(r1.projects_checked, 2);
        assert!(r1.matched_task_ids.is_empty());
        assert_eq!(r1.enqueued_cleanups, 0);

        // Merge `br_rel` into `release/v1` while `main` stays unchanged!
        run_git(&repo_str, &["checkout", "release/v1"]);
        run_git(
            &repo_str,
            &["merge", "--no-ff", &br_rel, "-m", "merge release fix"],
        );
        run_git(&repo_str, &["checkout", "main"]);

        // Second scan MUST detect `release/v1` changed while skipping unchanged `main`,
        // and enqueue ONLY `t-rel` (leaving `t-team` and `t-err` completely untouched).
        let r2 = orch.local_merge_sync_service.scan_once().unwrap();
        assert_eq!(r2.projects_checked, 2);
        assert_eq!(r2.projects_changed, 1);
        assert_eq!(r2.matched_task_ids, vec!["t-rel".to_string()]);
        assert_eq!(r2.enqueued_cleanups, 1);

        assert_eq!(
            orch.worktree_cleanup_service
                .drain_pending_cleanups_blocking(),
            1
        );
        assert!(!Path::new(&wt_rel.workdir).exists());
        assert!(Path::new(&wt_team.workdir).exists());
        assert!(Path::new(&wt_err.workdir).exists());
        assert_eq!(
            db.get_task("t-err").unwrap().unwrap().status,
            TaskStatus::Error.as_str()
        );
        assert_eq!(
            db.get_task("t-team").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE
        );

        let _ = git::cleanup_worktree(&repo_str, &wt_main.workdir, wt_main.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(&repo_str, &wt_team.workdir, Some(&br_team), true);
        let _ = git::cleanup_worktree(&repo_str, &wt_err.workdir, Some(&br_err), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
