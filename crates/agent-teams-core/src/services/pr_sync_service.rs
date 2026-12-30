//! Background remote PR merge & CI sensing service (`PrSyncService`).
//!
//! Periodically inspects non-live, PR-linked worktree tasks (excluding projects configured with
//! `DeliveryPolicy::LocalMergeAndCleanup`) via `gh pr view --json url,state,mergedAt,headRefOid`:
//! - Only `NotAGitRepo` short-circuits before remote probing (`WorktreeDirty` and shared worktrees
//!   are decoupled so open PRs still receive read-only CI sensing).
//! - When `state == "merged"`, reuses `git::evaluate_worktree_cleanup_safety_with_pr` (which still
//!   blocks dirty worktrees, active shared peers, or post-merge local commits) and
//!   `GitService::cleanup_verified_safe_worktree_under_lock` to safely clean up and archive.
//! - When `state == "open"`, runs two-stage lazy CI sensing (`gh pr checks` -> only on failure
//!   `gh run view --log-failed`), persists `task_ci_states`, emits `task-ci-updated`, and
//!   delegates CI failures to `ContinuationService` (strictly blocking auto-heal on dirty or
//!   shared worktrees, and triggering bounded self-heal within `max_auto_verify_retries` for
//!   clean isolated worktrees without ever bypassing `VerificationReceipt` gating).

use crate::db::Database;
use crate::git::{self, RemotePrLookupError};
use crate::host::HostBridge;
use crate::i18n;
use crate::logging;
use crate::models::{
    CiStatus, CleanedWorktreeItem, DeliveryPolicy, Project, RemotePrChecks, RemotePrInfo,
    SkippedWorktreeCleanupItem, Task, TaskCiState, TaskStatus, WorktreeCleanupBlockReason,
    ISOLATION_SHARED,
};
use crate::services::continuation_service::{
    CiSelfHealBlockReason, CiSelfHealOutcome, ContinuationService,
};
use crate::services::git_service::{GitService, VerifiedWorktreeCleanupOutcome};
use crate::services::send_native_notification_if_enabled;
use crate::services::task_service::TaskService;
use crate::services::team_service::TeamService;
use anyhow::Result;
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Initial delay after startup before the first background PR merge patrol tick.
const PR_SYNC_INITIAL_DELAY: Duration = Duration::from_secs(30);
/// Periodic interval between background PR merge patrol sweeps.
const PR_SYNC_INTERVAL: Duration = Duration::from_secs(120);
/// Minimum cooldown between focus-triggered background PR sync wakeups.
const PR_SYNC_FOCUS_COOLDOWN: Duration = Duration::from_secs(20);
/// Cooldown applied when GitHub API reports primary or secondary rate limiting.
pub(crate) const PR_SYNC_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// Cooldown applied when `gh` CLI binary is not installed on the host.
pub(crate) const PR_SYNC_CLI_UNAVAILABLE_BACKOFF: Duration = Duration::from_secs(10 * 60);
/// Cooldown applied when the host is offline or `gh` times out.
pub(crate) const PR_SYNC_NETWORK_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// Per-host cooldown applied when `gh` is not authenticated for a GitHub host.
pub(crate) const PR_SYNC_AUTH_BACKOFF: Duration = Duration::from_secs(10 * 60);

/// Structured summary of a single PR-merge & CI sensing pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrMergeSyncReport {
    pub scanned_count: usize,
    pub cleaned: Vec<CleanedWorktreeItem>,
    pub skipped: Vec<SkippedWorktreeCleanupItem>,
    pub ci_checked_count: usize,
    pub ci_failing_count: usize,
    pub ci_heal_triggered: Vec<String>,
    pub ci_heal_blocked: Vec<(String, String)>,
    pub probe_errors: usize,
    pub rate_limited: bool,
    pub cli_unavailable: bool,
    pub network_unavailable: bool,
    pub skipped_due_to_backoff: bool,
    pub errors: Vec<String>,
}

/// Explicit dependency bundle for constructing [`PrSyncService`].
pub struct PrSyncServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub git_service: Arc<GitService>,
    pub task_service: Arc<TaskService>,
    pub team_service: Arc<TeamService>,
    pub continuation_service: Arc<ContinuationService>,
    pub shutting_down: Arc<AtomicBool>,
}

/// Pure eligibility predicate determining whether a task should be polled for remote PR merge.
///
/// Eligible ONLY when:
/// - Worktree has not yet been cleaned (`isolation_type == ISOLATION_WORKTREE`)
/// - Task is strictly in a known terminal state (`done | error | stopped | archived`;
///   non-terminal `queued | running | waiting_input | standby` and unknown states fail closed)
/// - Project is a user git repository (not built-in general workspace)
/// - Project does NOT use `DeliveryPolicy::LocalMergeAndCleanup`
/// - Task has an explicit `http://` or `https://` `pr_url` without whitespace/control characters
pub fn is_task_eligible_for_pr_merge_sync(task: &Task, project: &Project) -> bool {
    if !task.owns_feature_branch_workspace() {
        return false;
    }
    if !task.is_terminal() {
        return false;
    }
    if project.is_builtin_workspace() {
        return false;
    }
    if project.delivery_policy == DeliveryPolicy::LocalMergeAndCleanup {
        return false;
    }
    task.pr_url.as_deref().is_some_and(|raw| {
        if raw.chars().any(char::is_control) {
            return false;
        }
        let url = raw.trim();
        (url.starts_with("https://") || url.starts_with("http://"))
            && !url.chars().any(char::is_whitespace)
    })
}

fn extract_pr_host(pr_url: Option<&str>) -> String {
    let raw = pr_url.map(str::trim).unwrap_or_default();
    let without_scheme = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    let authority = without_scheme.split('/').next().unwrap_or_default();
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host_and_port.split(':').next().unwrap_or_default().trim();
    if host.is_empty() {
        "github.com".to_string()
    } else {
        host.to_ascii_lowercase()
    }
}

/// Single batched GraphQL target group partitioned strictly by `(host, owner, repo, repo_dir)`
/// so Fork / cross-repo PRs never collide with local `origin` repository numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GithubPrBatchGroup {
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub repo_dir: String,
    pub targets: Vec<(String, u64)>,
}

pub(crate) fn group_github_prs_for_batch<F>(
    all_tasks: &[Task],
    projects_by_id: &HashMap<String, Project>,
    is_host_in_backoff: F,
) -> Vec<GithubPrBatchGroup>
where
    F: Fn(&str) -> bool,
{
    type GroupKey = (String, String, String, String);
    let mut index_by_key: HashMap<GroupKey, usize> = HashMap::new();
    let mut groups: Vec<GithubPrBatchGroup> = Vec::new();

    for task in all_tasks {
        let Some(project) = projects_by_id.get(&task.project_id) else {
            continue;
        };
        if !is_task_eligible_for_pr_merge_sync(task, project) {
            continue;
        }
        let Some(raw_url) = task
            .pr_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some((host, owner, repo, pr_number)) = git::parse_github_pr_url(raw_url) else {
            continue;
        };
        if is_host_in_backoff(&host) {
            continue;
        }
        let repo_dir = if Path::new(&project.path).exists() && git::is_git_repo(&project.path) {
            project.path.clone()
        } else {
            task.workdir.clone()
        };
        let key = (
            host.to_ascii_lowercase(),
            owner.to_ascii_lowercase(),
            repo.to_ascii_lowercase(),
            repo_dir.clone(),
        );
        let idx = *index_by_key.entry(key).or_insert_with(|| {
            let next = groups.len();
            groups.push(GithubPrBatchGroup {
                host: host.clone(),
                owner: owner.clone(),
                repo: repo.clone(),
                repo_dir: repo_dir.clone(),
                targets: Vec::new(),
            });
            next
        });
        if !groups[idx].targets.iter().any(|(u, _)| u == raw_url) {
            groups[idx].targets.push((raw_url.to_string(), pr_number));
        }
    }

    groups
}

pub struct PrSyncService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    git_service: Arc<GitService>,
    task_service: Arc<TaskService>,
    team_service: Arc<TeamService>,
    continuation_service: Arc<ContinuationService>,
    shutting_down: Arc<AtomicBool>,
    backoff_until: Mutex<Option<Instant>>,
    auth_backoff_by_host: Mutex<HashMap<String, Instant>>,
    sync_lock: Mutex<()>,
    wakeup_notify: Arc<Notify>,
    last_focus_wakeup: Mutex<Option<Instant>>,
}

impl PrSyncService {
    pub fn new(deps: PrSyncServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            git_service: deps.git_service,
            task_service: deps.task_service,
            team_service: deps.team_service,
            continuation_service: deps.continuation_service,
            shutting_down: deps.shutting_down,
            backoff_until: Mutex::new(None),
            auth_backoff_by_host: Mutex::new(HashMap::new()),
            sync_lock: Mutex::new(()),
            wakeup_notify: Arc::new(Notify::new()),
            last_focus_wakeup: Mutex::new(None),
        }
    }

    /// Non-blocking focus wakeup triggered when the user returns to the app window.
    /// Enforces `PR_SYNC_FOCUS_COOLDOWN` (20s) and skips work if currently in global backoff.
    pub fn notify_focus_wakeup(&self) {
        let now = Instant::now();
        if self.is_in_backoff(now) {
            return;
        }
        let mut last = self
            .last_focus_wakeup
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|prev| now.duration_since(prev) < PR_SYNC_FOCUS_COOLDOWN) {
            return;
        }
        *last = Some(now);
        drop(last);
        self.wakeup_notify.notify_one();
    }

    /// Unconditionally wakes the background loop during shutdown so it exits immediately
    /// without waiting for the periodic 120s interval.
    pub fn notify_shutdown(&self) {
        self.wakeup_notify.notify_one();
    }

    /// Runs one synchronous PR merge & CI sensing pass using batched per-repo GraphQL queries
    /// (with automatic fallback to `gh pr view` for non-standard PR URLs).
    /// Must be invoked on a blocking thread (never directly on a Tokio async worker thread).
    pub fn sync_merged_prs_once(&self) -> Result<PrMergeSyncReport> {
        let now = Instant::now();
        let batch_cache = self.prefetch_github_prs_batched(now);
        self.sync_prs_with_probers(
            now,
            false,
            |repo_dir, branch_name, pr_url| {
                if let Some(url) = pr_url.map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(cached) = batch_cache.get(url) {
                        return cached.clone();
                    }
                }
                git::probe_github_pr_info(repo_dir, branch_name, pr_url)
            },
            git::probe_github_pr_checks,
            git::fetch_github_run_failed_log,
            |promoted_id| self.task_service.launch_promoted_task(promoted_id),
            |task, project, ci_state, is_dirty, is_shared, head_match| {
                self.continuation_service.handle_ci_failure_for_task(
                    task, project, ci_state, is_dirty, is_shared, head_match,
                )
            },
        )
    }

    /// Prefetches GitHub PR metadata in 1 GraphQL call per `(host, owner, repo, repo_dir)` group,
    /// returning a lookup map keyed by normalized `pr_url` for `sync_merged_prs_once`.
    ///
    /// Preserves the exact `(owner, repo)` parsed from each task's `pr_url` so Fork / cross-repo
    /// PRs always query their real upstream repository rather than local `origin`.
    fn prefetch_github_prs_batched(
        &self,
        now: Instant,
    ) -> HashMap<String, std::result::Result<RemotePrInfo, RemotePrLookupError>> {
        let mut results: HashMap<String, std::result::Result<RemotePrInfo, RemotePrLookupError>> =
            HashMap::new();
        if self.is_in_backoff(now) || self.shutting_down.load(Ordering::SeqCst) {
            return results;
        }
        let Ok(all_tasks) = self.db.list_tasks(true) else {
            return results;
        };
        let Ok(projects) = self.db.list_projects() else {
            return results;
        };
        let projects_by_id: HashMap<String, Project> =
            projects.into_iter().map(|p| (p.id.clone(), p)).collect();

        let groups = group_github_prs_for_batch(&all_tasks, &projects_by_id, |host| {
            self.is_host_in_auth_backoff(host, now)
        });

        for group in groups {
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            match git::probe_github_prs_batch(
                &group.repo_dir,
                &group.host,
                &group.owner,
                &group.repo,
                &group.targets,
            ) {
                Ok(batch_map) => {
                    for (url, info) in batch_map {
                        results.insert(url, Ok(info));
                    }
                }
                Err(
                    err @ (RemotePrLookupError::RateLimited
                    | RemotePrLookupError::CliUnavailable
                    | RemotePrLookupError::NetworkOrTimeout
                    | RemotePrLookupError::NotAuthenticated),
                ) => {
                    for (url, _) in group.targets {
                        results.insert(url, Err(err.clone()));
                    }
                    if matches!(
                        err,
                        RemotePrLookupError::RateLimited
                            | RemotePrLookupError::CliUnavailable
                            | RemotePrLookupError::NetworkOrTimeout
                    ) {
                        break;
                    }
                }
                Err(_) => {
                    // Gracefully let individual candidates fall back to `probe_github_pr_info`.
                }
            }
        }

        results
    }

    fn set_backoff(&self, until: Instant) {
        let mut guard = self.backoff_until.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(until);
    }

    fn is_in_backoff(&self, now: Instant) -> bool {
        let guard = self.backoff_until.lock().unwrap_or_else(|e| e.into_inner());
        guard.is_some_and(|until| now < until)
    }

    fn set_host_auth_backoff(&self, host: String, until: Instant) {
        let mut guard = self
            .auth_backoff_by_host
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.insert(host, until);
    }

    fn is_host_in_auth_backoff(&self, host: &str, now: Instant) -> bool {
        let mut guard = self
            .auth_backoff_by_host
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match guard.get(host).copied() {
            Some(until) if now < until => true,
            Some(_) => {
                guard.remove(host);
                false
            }
            None => false,
        }
    }

    fn handle_remote_lookup_error(
        &self,
        err: RemotePrLookupError,
        task: &Task,
        project: &Project,
        pr_host: &str,
        now: Instant,
        report: &mut PrMergeSyncReport,
    ) -> bool {
        match err {
            RemotePrLookupError::RateLimited => {
                self.set_backoff(now + PR_SYNC_RATE_LIMIT_BACKOFF);
                report.rate_limited = true;
                report.probe_errors += 1;
                logging::warn_fields(
                    "pr-sync",
                    "gh_rate_limited_backoff",
                    &[("task_id", &task.id), ("project_id", &project.id)],
                );
                true
            }
            RemotePrLookupError::CliUnavailable => {
                self.set_backoff(now + PR_SYNC_CLI_UNAVAILABLE_BACKOFF);
                report.cli_unavailable = true;
                report.probe_errors += 1;
                logging::debug_fields(
                    "pr-sync",
                    "gh_cli_unavailable_skip",
                    &[("task_id", &task.id)],
                );
                true
            }
            RemotePrLookupError::NetworkOrTimeout => {
                self.set_backoff(now + PR_SYNC_NETWORK_BACKOFF);
                report.network_unavailable = true;
                report.probe_errors += 1;
                logging::debug_fields(
                    "pr-sync",
                    "gh_network_unavailable_skip",
                    &[("task_id", &task.id)],
                );
                true
            }
            RemotePrLookupError::NotAuthenticated => {
                self.set_host_auth_backoff(pr_host.to_string(), now + PR_SYNC_AUTH_BACKOFF);
                report.probe_errors += 1;
                logging::debug_fields(
                    "pr-sync",
                    "gh_not_authenticated_skip",
                    &[
                        ("task_id", &task.id),
                        ("project_id", &project.id),
                        ("host", pr_host),
                    ],
                );
                false
            }
            RemotePrLookupError::UnsupportedRemote | RemotePrLookupError::Other(_) => {
                report.probe_errors += 1;
                logging::debug_fields(
                    "pr-sync",
                    "gh_probe_skipped",
                    &[("task_id", &task.id), ("project_id", &project.id)],
                );
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sense_open_pr_ci<C, L, H>(
        &self,
        task: &Task,
        project: &Project,
        repo_dir: &str,
        pr_host: &str,
        remote_pr: &RemotePrInfo,
        effective_pr_url: Option<String>,
        workdir_exists: bool,
        has_shared_worktree_peer: bool,
        now: Instant,
        checks_prober: &C,
        log_prober: &L,
        on_ci_failure: &H,
        report: &mut PrMergeSyncReport,
    ) -> Result<(bool, bool)>
    where
        C: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<RemotePrChecks, RemotePrLookupError>,
        L: Fn(&str, &str) -> std::result::Result<String, RemotePrLookupError>,
        H: Fn(&Task, &Project, &mut TaskCiState, bool, bool, bool) -> CiSelfHealOutcome,
    {
        // Stage 1: read-only `gh pr checks` lookup.
        let checks = match checks_prober(
            repo_dir,
            task.branch_name.as_deref(),
            effective_pr_url.as_deref(),
        ) {
            Ok(c) => c,
            Err(err) => {
                let should_abort =
                    self.handle_remote_lookup_error(err, task, project, pr_host, now, report);
                return Ok((false, should_abort));
            }
        };
        report.ci_checked_count += 1;

        let existing = self.db.get_task_ci_state(&task.id).ok().flatten();
        let local_head_sha = if workdir_exists {
            git::head_commit_sha(Path::new(&task.workdir)).ok()
        } else {
            None
        };
        let remote_head_sha = remote_pr
            .head_ref_oid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let head_sha = remote_head_sha
            .map(str::to_string)
            .or_else(|| local_head_sha.clone())
            .unwrap_or_default();
        let head_sha_matches_local = match (remote_head_sha, local_head_sha.as_deref()) {
            (Some(remote_sha), Some(local_sha)) => remote_sha.eq_ignore_ascii_case(local_sha),
            _ => false,
        };

        // Stage 2 (lazy): fetch `gh run view --log-failed` ONLY when Stage-1 reports `Failing`
        // AND we have not already persisted a non-degraded failure summary for this exact
        // `(head_sha, failed_check_names)` snapshot.
        let mut sorted_failed_names = checks.failed_check_names.clone();
        sorted_failed_names.sort();
        sorted_failed_names.dedup();

        let mut stage2_degraded_reason: Option<CiSelfHealBlockReason> = None;
        let mut stage2_should_abort = false;
        let failure_summary = if checks.status == CiStatus::Failing {
            let can_reuse_cached_summary = existing.as_ref().is_some_and(|prev| {
                let mut prev_names = prev.failed_check_names.clone();
                prev_names.sort();
                prev_names.dedup();
                !head_sha.is_empty()
                    && prev.head_sha.eq_ignore_ascii_case(&head_sha)
                    && prev.status == CiStatus::Failing
                    && prev_names == sorted_failed_names
                    && prev.heal_blocked_reason.as_deref()
                        != Some(CiSelfHealBlockReason::LogFetchDegraded.as_str())
                    && !prev.failure_summary.trim().is_empty()
            });
            if can_reuse_cached_summary {
                existing
                    .as_ref()
                    .map(|p| p.failure_summary.clone())
                    .unwrap_or_default()
            } else if let Some(ref run_id) = checks.primary_failed_run_id {
                match log_prober(repo_dir, run_id) {
                    Ok(raw_log) => git::format_ci_failure_summary(&checks, Some(&raw_log), 4096),
                    Err(
                        err @ (RemotePrLookupError::RateLimited
                        | RemotePrLookupError::CliUnavailable
                        | RemotePrLookupError::NotAuthenticated),
                    ) => {
                        // Persist confirmed Stage-1 `Failing` state before applying backoff/abort
                        // so UI never loses visibility of the failure.
                        stage2_should_abort = self.handle_remote_lookup_error(
                            err, task, project, pr_host, now, report,
                        );
                        stage2_degraded_reason = Some(CiSelfHealBlockReason::LogFetchDegraded);
                        git::format_ci_failure_summary(&checks, None, 4096)
                    }
                    Err(RemotePrLookupError::NetworkOrTimeout) => {
                        // A single huge run log timing out must NOT trigger global network backoff
                        // or head-of-line block subsequent PRs: degrade only this task to Stage-1
                        // read-only summary and continue the sweep.
                        report.probe_errors += 1;
                        logging::debug_fields(
                            "pr-sync",
                            "gh_run_log_timeout_degraded",
                            &[
                                ("task_id", &task.id),
                                ("project_id", &project.id),
                                ("run_id", run_id),
                            ],
                        );
                        stage2_degraded_reason = Some(CiSelfHealBlockReason::LogFetchDegraded);
                        git::format_ci_failure_summary(&checks, None, 4096)
                    }
                    Err(RemotePrLookupError::UnsupportedRemote | RemotePrLookupError::Other(_)) => {
                        git::format_ci_failure_summary(&checks, None, 4096)
                    }
                }
            } else {
                git::format_ci_failure_summary(&checks, None, 4096)
            }
        } else {
            String::new()
        };

        let same_sha_as_prev = existing
            .as_ref()
            .is_some_and(|prev| !head_sha.is_empty() && prev.head_sha.eq_ignore_ascii_case(&head_sha));
        let now_ms = Utc::now().timestamp_millis();
        let mut ci_state = TaskCiState {
            task_id: task.id.clone(),
            pr_url: effective_pr_url,
            head_sha,
            status: checks.status,
            total_checks: checks.total_checks as i64,
            passed_checks: checks.passed_checks as i64,
            failed_checks: checks.failed_checks as i64,
            pending_checks: checks.pending_checks as i64,
            failed_check_names: sorted_failed_names,
            failure_summary,
            run_id: checks.primary_failed_run_id,
            heal_blocked_reason: stage2_degraded_reason.map(|r| r.as_str().to_string()),
            heal_attempts_for_sha: if same_sha_as_prev {
                existing.as_ref().map(|p| p.heal_attempts_for_sha).unwrap_or(0)
            } else {
                0
            },
            last_healed_sha: existing.as_ref().and_then(|p| p.last_healed_sha.clone()),
            checked_at: now_ms,
            updated_at: now_ms,
        };

        if checks.status == CiStatus::Failing {
            report.ci_failing_count += 1;
            if let Some(degraded) = stage2_degraded_reason {
                // Stage-2 log fetch degraded: persist confirmed Stage-1 `Failing` summary
                // conservatively as read-only without launching blind self-heal.
                self.continuation_service
                    .persist_ci_state_if_changed(existing.as_ref(), &ci_state);
                report
                    .ci_heal_blocked
                    .push((task.id.clone(), degraded.as_str().to_string()));
                return Ok((false, stage2_should_abort));
            }
            let is_worktree_dirty = workdir_exists && git::is_dirty(&task.workdir);
            let is_shared_worktree = has_shared_worktree_peer
                || task.isolation_type == ISOLATION_SHARED
                || task.inherit_workdir_from.is_some();

            match on_ci_failure(
                task,
                project,
                &mut ci_state,
                is_worktree_dirty,
                is_shared_worktree,
                head_sha_matches_local,
            ) {
                CiSelfHealOutcome::Triggered { .. } => {
                    report.ci_heal_triggered.push(task.id.clone());
                    return Ok((true, false));
                }
                CiSelfHealOutcome::Blocked(reason) => {
                    report
                        .ci_heal_blocked
                        .push((task.id.clone(), reason.as_str().to_string()));
                    return Ok((false, false));
                }
            }
        }

        // Passing / Pending / Unknown: persist state and emit UI update only on material change.
        self.continuation_service
            .persist_ci_state_if_changed(existing.as_ref(), &ci_state);
        Ok((false, false))
    }

    /// Evaluates a single candidate task:
    /// 1. Only `NotAGitRepo` skips before remote read-only lookup (`WorktreeDirty` and shared
    ///    worktrees are decoupled so open PRs still receive read-only CI sensing).
    /// 2. Probes `gh pr view --json url,state,mergedAt,headRefOid -- <target>`.
    /// 3. `state == "merged"` -> 5-step safety evaluator (`WorktreeDirty` / active shared peers
    ///    still fail-closed) + locked TOCTOU-safe cleanup.
    /// 4. `state == "open"` -> two-stage lazy CI sensing (`gh pr checks` -> `gh run view --log-failed`)
    ///    + bounded CI self-heal delegation (`ContinuationService`).
    ///
    /// Returns `(mutated, should_abort_sweep)`.
    #[allow(clippy::too_many_arguments)]
    fn process_candidate<P, C, L, F, H>(
        &self,
        task: &Task,
        project: &Project,
        has_non_terminal_peer: bool,
        has_shared_worktree_peer: bool,
        now: Instant,
        ignore_backoff: bool,
        pr_prober: &P,
        checks_prober: &C,
        log_prober: &L,
        on_promoted: &F,
        on_ci_failure: &H,
        report: &mut PrMergeSyncReport,
    ) -> Result<(bool, bool)>
    where
        P: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<RemotePrInfo, RemotePrLookupError>,
        C: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<RemotePrChecks, RemotePrLookupError>,
        L: Fn(&str, &str) -> std::result::Result<String, RemotePrLookupError>,
        F: Fn(&str),
        H: Fn(&Task, &Project, &mut TaskCiState, bool, bool, bool) -> CiSelfHealOutcome,
    {
        // 1. Minimal local pre-check BEFORE touching the network: ONLY `NotAGitRepo` skips here.
        //    `WorktreeDirty` and shared worktrees are intentionally NOT short-circuited so open
        //    PRs can still perform read-only remote CI sensing (auto-heal remains strictly blocked).
        let workdir_exists = Path::new(&task.workdir).exists();
        if workdir_exists && !git::is_git_repo(&task.workdir) {
            report.skipped.push(SkippedWorktreeCleanupItem {
                task_id: task.id.clone(),
                project: task.project_name.clone(),
                title: task.title.clone(),
                branch_name: task.branch_name.clone(),
                pr_url: task.pr_url.clone(),
                pr_state: None,
                reason: WorktreeCleanupBlockReason::NotAGitRepo,
                detail: "目录不是有效的 Git Worktree，已保留现场避免误删。".to_string(),
            });
            return Ok((false, false));
        }

        // Per-host auth cooldown prevents spawning 2N `gh` processes every 120s when unauthenticated
        // while still allowing other authenticated GitHub hosts to proceed independently.
        let pr_host = extract_pr_host(task.pr_url.as_deref());
        if !ignore_backoff && self.is_host_in_auth_backoff(&pr_host, now) {
            return Ok((false, false));
        }

        // 2. Read-only remote PR status lookup via `gh pr view --json url,state,mergedAt,headRefOid`
        //    OUTSIDE `project_git_locks`. Fail-Closed & silent on network/auth/rate-limit errors.
        let repo_dir = if Path::new(&project.path).exists() && git::is_git_repo(&project.path) {
            project.path.as_str()
        } else {
            task.workdir.as_str()
        };
        let remote_pr =
            match pr_prober(repo_dir, task.branch_name.as_deref(), task.pr_url.as_deref()) {
                Ok(info) => info,
                Err(err) => {
                    let should_abort =
                        self.handle_remote_lookup_error(err, task, project, &pr_host, now, report);
                    return Ok((false, should_abort));
                }
            };

        let effective_pr_url = remote_pr.url.clone().or_else(|| task.pr_url.clone());

        // 3. Branch by remote PR state: `open` -> CI sensing branch; `closed` -> skip; `merged` -> safe cleanup.
        if remote_pr.is_open() {
            report.skipped.push(SkippedWorktreeCleanupItem {
                task_id: task.id.clone(),
                project: task.project_name.clone(),
                title: task.title.clone(),
                branch_name: task.branch_name.clone(),
                pr_url: effective_pr_url.clone(),
                pr_state: Some(remote_pr.state.clone()),
                reason: WorktreeCleanupBlockReason::PrStillOpen,
                detail: "关联 PR 仍在审核中（open），尚未合入，已保留 Worktree。".to_string(),
            });
            return self.sense_open_pr_ci(
                task,
                project,
                repo_dir,
                &pr_host,
                &remote_pr,
                effective_pr_url,
                workdir_exists,
                has_shared_worktree_peer,
                now,
                checks_prober,
                log_prober,
                on_ci_failure,
                report,
            );
        }

        if !remote_pr.is_merged() {
            // PR is closed unmerged: clear any stale failing CI state so UI does not linger.
            self.continuation_service.clear_task_ci_state(&task.id);
            report.skipped.push(SkippedWorktreeCleanupItem {
                task_id: task.id.clone(),
                project: task.project_name.clone(),
                title: task.title.clone(),
                branch_name: task.branch_name.clone(),
                pr_url: effective_pr_url,
                pr_state: Some(remote_pr.state),
                reason: WorktreeCleanupBlockReason::PrClosedUnmerged,
                detail: "关联 PR 已关闭但未合入，已保留 Worktree 等待人工确认。".to_string(),
            });
            return Ok((false, false));
        }

        // 4. PR is confirmed MERGED -> persist `merged_pr_head_sha` immediately so synchronous
        //    local checks (`disband_team`, `delete_task`, `WorktreeCleanupService`) can verify
        //    Squash/Rebase merges in 2ms without any network `gh` calls.
        if let Some(oid) = remote_pr
            .head_ref_oid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = self.db.update_task_merged_pr_head_sha(&task.id, Some(oid));
        }

        // Clear any prior open-PR CI state first, then reuse unified 5-step safety evaluator
        // before touching disk.
        self.continuation_service.clear_task_ci_state(&task.id);
        let safety = git::evaluate_workspace_cleanup_safety_with_pr(
            &task.isolation_type,
            &task.workdir,
            task.branch_name.as_deref(),
            task.base_branch.as_deref(),
            has_non_terminal_peer,
            Some(&remote_pr),
        );
        if !safety.safe {
            report.skipped.push(SkippedWorktreeCleanupItem {
                task_id: task.id.clone(),
                project: task.project_name.clone(),
                title: task.title.clone(),
                branch_name: task.branch_name.clone(),
                pr_url: effective_pr_url,
                pr_state: safety.pr_state.or(Some(remote_pr.state)),
                reason: safety
                    .block_reason
                    .unwrap_or(WorktreeCleanupBlockReason::UnmergedChanges),
                detail: safety.detail,
            });
            return Ok((false, false));
        }

        // 5. Execute TOCTOU-locked safe cleanup, archival, backlog completion & event logging.
        let archived_step_text = if task.is_main_branch_workspace() {
            "关联 PR 已合入，已自动切回基线分支并归档"
        } else {
            "关联 PR 已合入，已自动清理 Worktree 并归档"
        };
        match self.git_service.cleanup_verified_safe_worktree_under_lock(
            task,
            project,
            &safety,
            effective_pr_url,
            archived_step_text,
            "pr_auto_sync",
            remote_pr.merged_at.as_deref(),
            true,
            on_promoted,
        )? {
            VerifiedWorktreeCleanupOutcome::Cleaned(item) => {
                logging::info_fields(
                    "pr-sync",
                    "pr_merged_worktree_cleaned",
                    &[
                        ("task_id", &item.task_id),
                        ("project_id", &project.id),
                        ("branch", item.branch_name.as_deref().unwrap_or("")),
                        ("pr_url", item.pr_url.as_deref().unwrap_or("")),
                        ("merged_at", remote_pr.merged_at.as_deref().unwrap_or("")),
                    ],
                );
                let loc = self
                    .db
                    .load_settings()
                    .map(|s| i18n::normalize_locale(&s.language))
                    .unwrap_or_default();
                let notif_detail = match (loc, task.is_main_branch_workspace()) {
                    (i18n::Locale::ZhCn, true) => {
                        "关联 PR 已合入，已自动切回基线分支并归档"
                    }
                    (i18n::Locale::ZhCn, false) => {
                        "关联 PR 已合入，已自动清理本地 Worktree 与分支并归档"
                    }
                    (i18n::Locale::EnUs, true) => {
                        "Linked PR merged; switched main repo back to baseline branch & archived"
                    }
                    (i18n::Locale::EnUs, false) => {
                        "Linked PR merged; local worktree and branch cleaned & archived"
                    }
                };
                let notif = i18n::notification_text_with_detail(
                    "pr_merged",
                    &item.project,
                    &item.title,
                    Some(notif_detail),
                    loc,
                );
                send_native_notification_if_enabled(
                    &self.db,
                    self.host.as_ref(),
                    &notif.title,
                    &notif.body,
                );
                report.cleaned.push(item);
                Ok((true, false))
            }
            VerifiedWorktreeCleanupOutcome::Skipped(item) => {
                report.skipped.push(item);
                Ok((false, false))
            }
            VerifiedWorktreeCleanupOutcome::NotApplicable => Ok((false, false)),
            VerifiedWorktreeCleanupOutcome::Error(err) => {
                report.errors.push(err);
                Ok((false, false))
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn sync_merged_prs_with_prober<P, F>(
        &self,
        now: Instant,
        ignore_backoff: bool,
        prober: P,
        on_promoted: F,
    ) -> Result<PrMergeSyncReport>
    where
        P: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<RemotePrInfo, RemotePrLookupError>,
        F: Fn(&str),
    {
        self.sync_prs_with_probers(
            now,
            ignore_backoff,
            prober,
            |_, _, _| Ok(RemotePrChecks::default()),
            |_, _| Ok(String::new()),
            on_promoted,
            |task, project, ci_state, is_dirty, is_shared, head_match| {
                self.continuation_service.handle_ci_failure_for_task(
                    task, project, ci_state, is_dirty, is_shared, head_match,
                )
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_prs_with_probers<P, C, L, F, H>(
        &self,
        now: Instant,
        ignore_backoff: bool,
        pr_prober: P,
        checks_prober: C,
        log_prober: L,
        on_promoted: F,
        on_ci_failure: H,
    ) -> Result<PrMergeSyncReport>
    where
        P: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<RemotePrInfo, RemotePrLookupError>,
        C: Fn(
            &str,
            Option<&str>,
            Option<&str>,
        ) -> std::result::Result<RemotePrChecks, RemotePrLookupError>,
        L: Fn(&str, &str) -> std::result::Result<String, RemotePrLookupError>,
        F: Fn(&str),
        H: Fn(&Task, &Project, &mut TaskCiState, bool, bool, bool) -> CiSelfHealOutcome,
    {
        let _sync_guard = self.sync_lock.lock().unwrap_or_else(|e| e.into_inner());

        if !ignore_backoff && self.is_in_backoff(now) {
            return Ok(PrMergeSyncReport {
                skipped_due_to_backoff: true,
                ..Default::default()
            });
        }

        let all_tasks = self.db.list_tasks(true)?;
        let projects_by_id: HashMap<String, Project> = self
            .db
            .list_projects()?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();

        let candidates: Vec<(Task, Project)> = all_tasks
            .iter()
            .filter_map(|task| {
                let project = projects_by_id.get(&task.project_id)?;
                if is_task_eligible_for_pr_merge_sync(task, project) {
                    Some((task.clone(), project.clone()))
                } else {
                    None
                }
            })
            .collect();

        let mut report = PrMergeSyncReport {
            scanned_count: candidates.len(),
            ..Default::default()
        };
        if candidates.is_empty() {
            return Ok(report);
        }

        let mut any_mutated = false;
        let mut any_team_mutated = false;
        let mut cleaned_workdir_keys: HashSet<String> = HashSet::new();

        for (task, project) in &candidates {
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            let target_key = git::normalize_workdir_key(&task.workdir);
            if !target_key.is_empty() && cleaned_workdir_keys.contains(&target_key) {
                continue;
            }
            let has_non_terminal_peer = all_tasks
                .iter()
                .any(|other| !other.is_terminal() && git::tasks_share_workspace(other, task));
            let has_shared_worktree_peer = all_tasks.iter().any(|other| {
                !other.has_status(TaskStatus::Archived) && git::tasks_share_workspace(other, task)
            });

            let (mutated, should_abort) = self.process_candidate(
                task,
                project,
                has_non_terminal_peer,
                has_shared_worktree_peer,
                now,
                ignore_backoff,
                &pr_prober,
                &checks_prober,
                &log_prober,
                &on_promoted,
                &on_ci_failure,
                &mut report,
            )?;
            if mutated {
                any_mutated = true;
                if !target_key.is_empty()
                    && report.cleaned.iter().any(|c| c.task_id == task.id)
                {
                    cleaned_workdir_keys.insert(target_key);
                }
                if task.team_id.is_some() {
                    any_team_mutated = true;
                }
            }
            if should_abort {
                break;
            }
        }

        if any_mutated {
            self.task_service.emit_tasks_changed();
        }
        if any_team_mutated {
            self.team_service.emit_teams_changed();
        }

        Ok(report)
    }

    /// Background patrol loop spawned by `Orchestrator::new` for primary data directories.
    /// Wakes on either periodic `PR_SYNC_INTERVAL` or `window.focus` (`wakeup_notify`).
    pub(crate) async fn run_pr_sync_loop(self: Arc<Self>) {
        tokio::select! {
            _ = tokio::time::sleep(PR_SYNC_INITIAL_DELAY) => {}
            _ = self.wakeup_notify.notified() => {}
        }
        let mut interval = tokio::time::interval(PR_SYNC_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut first_pass = true;
        loop {
            if !first_pass {
                tokio::select! {
                    _ = interval.tick() => {}
                    _ = self.wakeup_notify.notified() => {}
                }
            }
            first_pass = false;
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }

            let svc = Arc::clone(&self);
            match tokio::task::spawn_blocking(move || svc.sync_merged_prs_once()).await {
                Ok(Ok(report)) => {
                    if !report.cleaned.is_empty()
                        || !report.ci_heal_triggered.is_empty()
                        || !report.errors.is_empty()
                    {
                        let scanned = report.scanned_count.to_string();
                        let cleaned = report.cleaned.len().to_string();
                        let skipped = report.skipped.len().to_string();
                        let ci_checked = report.ci_checked_count.to_string();
                        let ci_failing = report.ci_failing_count.to_string();
                        let ci_healed = report.ci_heal_triggered.len().to_string();
                        let errors = report.errors.len().to_string();
                        logging::info_fields(
                            "pr-sync",
                            "pr_sync_sweep_finished",
                            &[
                                ("scanned", &scanned),
                                ("cleaned", &cleaned),
                                ("skipped", &skipped),
                                ("ci_checked", &ci_checked),
                                ("ci_failing", &ci_failing),
                                ("ci_healed", &ci_healed),
                                ("errors", &errors),
                            ],
                        );
                    }
                }
                Ok(Err(e)) => {
                    logging::warn("pr-sync", &format!("PR 状态巡检失败: {}", e));
                }
                Err(e) => {
                    logging::warn("pr-sync", &format!("PR 状态巡检后台任务异常: {}", e));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::{
        BacklogPriority, BacklogStatus, TaskStatus, BUILTIN_WORKSPACE_PROJECT_ID,
        ISOLATION_DIRECT, ISOLATION_SHARED, ISOLATION_WORKTREE, ISOLATION_WORKTREE_CLEANED,
    };
    use crate::orchestrator::Orchestrator;
    use crate::services::backlog_service::{
        BacklogCreateSource, CreateBacklogRequest, UpdateBacklogRequest,
    };
    use std::cell::RefCell;
    use std::process::Command;
    use uuid::Uuid;

    struct RecordingHost {
        notifications: Mutex<Vec<(String, String)>>,
    }

    impl RecordingHost {
        fn new() -> Self {
            Self {
                notifications: Mutex::new(Vec::new()),
            }
        }
    }

    impl HostBridge for RecordingHost {
        fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
        fn notify(&self, title: &str, body: &str) {
            self.notifications
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((title.to_string(), body.to_string()));
        }
    }

    fn run_git(dir: &str, args: &[&str]) {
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
    }

    fn init_repo(dir: &Path) -> String {
        std::fs::create_dir_all(dir).unwrap();
        let repo_str = dir.to_string_lossy().to_string();
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "initial"]);
        repo_str
    }

    fn sample_project(id: &str, path: &str, policy: DeliveryPolicy) -> Project {
        let now = chrono::Utc::now().timestamp_millis();
        Project {
            id: id.into(),
            name: id.into(),
            path: path.into(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: policy,
            autonomy_override: None,
            created_at: now,
        }
    }

    fn sample_task(
        id: &str,
        project_id: &str,
        status: TaskStatus,
        isolation_type: &str,
        workdir: &str,
        branch_name: Option<String>,
        base_branch: Option<String>,
        pr_url: Option<&str>,
    ) -> Task {
        let now = chrono::Utc::now().timestamp_millis();
        Task {
            id: id.into(),
            project_id: project_id.into(),
            project_name: project_id.into(),
            title: format!("Task {}", id),
            prompt: "implement feature".into(),
            status: status.as_str().into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: isolation_type.into(),
            workdir: workdir.into(),
            branch_name,
            base_branch,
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
            diff_additions: 3,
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
        }
    }

    #[test]
    fn test_is_task_eligible_for_pr_merge_sync_rules() {
        let keep_proj = sample_project("p1", "/tmp/p1", DeliveryPolicy::KeepWorktreeForReview);
        let draft_proj = sample_project("p2", "/tmp/p2", DeliveryPolicy::CreateDraftPr);
        let ready_proj = sample_project("p3", "/tmp/p3", DeliveryPolicy::CreateReadyPr);
        let local_merge_proj =
            sample_project("p4", "/tmp/p4", DeliveryPolicy::LocalMergeAndCleanup);
        let mut builtin_proj = sample_project(
            BUILTIN_WORKSPACE_PROJECT_ID,
            "/tmp/ws",
            DeliveryPolicy::KeepWorktreeForReview,
        );
        builtin_proj.kind = crate::models::PROJECT_KIND_WORKSPACE.into();

        let base_task = sample_task(
            "t1",
            "p1",
            TaskStatus::Done,
            ISOLATION_WORKTREE,
            "/tmp/wt",
            Some("feat/a".into()),
            Some("main".into()),
            Some("https://github.com/acme/repo/pull/1"),
        );

        // Eligible for non-local-merge delivery policies
        assert!(is_task_eligible_for_pr_merge_sync(&base_task, &keep_proj));
        assert!(is_task_eligible_for_pr_merge_sync(&base_task, &draft_proj));
        assert!(is_task_eligible_for_pr_merge_sync(&base_task, &ready_proj));

        // Excluded for LocalMergeAndCleanup & built-in workspace
        assert!(!is_task_eligible_for_pr_merge_sync(
            &base_task,
            &local_merge_proj
        ));
        assert!(!is_task_eligible_for_pr_merge_sync(
            &base_task,
            &builtin_proj
        ));

        // Excluded when pr_url missing, blank, non-HTTP(S), or containing whitespace/control chars
        for invalid_pr_url in [
            None,
            Some("   "),
            Some("--web"),
            Some("git@github.com:acme/repo.git"),
            Some("https://github.com/acme/repo/pull/1 --web"),
            Some("https://github.com/acme/repo/pull/1\n"),
        ] {
            let mut t = base_task.clone();
            t.pr_url = invalid_pr_url.map(str::to_string);
            assert!(
                !is_task_eligible_for_pr_merge_sync(&t, &keep_proj),
                "invalid pr_url {:?} must not be eligible",
                invalid_pr_url
            );
        }

        // Excluded on unknown/corrupted task status (Fail-Closed)
        let mut unknown_status = base_task.clone();
        unknown_status.status = "corrupted_unknown".into();
        assert!(!is_task_eligible_for_pr_merge_sync(
            &unknown_status,
            &keep_proj
        ));

        // Excluded when worktree already cleaned or non-worktree
        for iso in [ISOLATION_WORKTREE_CLEANED, ISOLATION_DIRECT, ISOLATION_SHARED] {
            let mut t = base_task.clone();
            t.isolation_type = iso.into();
            assert!(!is_task_eligible_for_pr_merge_sync(&t, &keep_proj));
        }

        // Excluded when live or standby; eligible for Done/Error/Stopped/Archived
        for blocked_status in [
            TaskStatus::Queued,
            TaskStatus::Running,
            TaskStatus::WaitingInput,
            TaskStatus::Standby,
        ] {
            let mut t = base_task.clone();
            t.status = blocked_status.as_str().into();
            assert!(!is_task_eligible_for_pr_merge_sync(&t, &keep_proj));
        }
        for allowed_status in [
            TaskStatus::Done,
            TaskStatus::Error,
            TaskStatus::Stopped,
            TaskStatus::Archived,
        ] {
            let mut t = base_task.clone();
            t.status = allowed_status.as_str().into();
            assert!(is_task_eligible_for_pr_merge_sync(&t, &keep_proj));
        }
    }

    #[tokio::test]
    async fn test_pr_sync_merges_and_guards_all_safety_boundaries() {
        let base_dir = std::env::temp_dir().join(format!("baton-pr-sync-{}", Uuid::new_v4()));
        let repo_str = init_repo(&base_dir.join("repo"));
        let local_merge_repo = init_repo(&base_dir.join("repo-local-merge"));

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let host = Arc::new(RecordingHost::new());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );

        let proj_pr = sample_project("proj-pr", &repo_str, DeliveryPolicy::CreateReadyPr);
        let proj_local = sample_project(
            "proj-local",
            &local_merge_repo,
            DeliveryPolicy::LocalMergeAndCleanup,
        );
        db.upsert_project(&proj_pr).unwrap();
        db.upsert_project(&proj_local).unwrap();

        let mk_wt = |id: &str,
                     project_id: &str,
                     repo: &str,
                     title: &str,
                     status: TaskStatus,
                     pr_url: Option<&str>| {
            let wt = git::prepare_workdir_in_root(
                repo,
                project_id,
                id,
                title,
                ISOLATION_WORKTREE,
                0,
                None,
                orch.worktrees_root(),
            )
            .unwrap();
            let task = sample_task(
                id,
                project_id,
                status,
                ISOLATION_WORKTREE,
                &wt.workdir,
                wt.branch_name.clone(),
                wt.base_branch.clone(),
                pr_url,
            );
            db.insert_task(&task).unwrap();
            task
        };

        // Task A: PR MERGED (squash-merge style) + non-live shared peer + linked backlog item -> MUST CLEAN
        let task_merged = mk_wt(
            "sync-a-merged",
            "proj-pr",
            &repo_str,
            "Ship merged PR A",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/101"),
        );
        std::fs::write(Path::new(&task_merged.workdir).join("a.txt"), "a\n").unwrap();
        run_git(&task_merged.workdir, &["add", "-A"]);
        run_git(&task_merged.workdir, &["commit", "-m", "feat: a"]);
        let head_a = git::head_commit_sha(Path::new(&task_merged.workdir)).unwrap();

        let shared_peer_done = sample_task(
            "sync-a-peer-done",
            "proj-pr",
            TaskStatus::Done,
            ISOLATION_SHARED,
            &task_merged.workdir,
            task_merged.branch_name.clone(),
            task_merged.base_branch.clone(),
            None,
        );
        db.insert_task(&shared_peer_done).unwrap();

        let backlog_item = orch
            .backlog_service
            .create_item(
                CreateBacklogRequest {
                    project: "proj-pr".into(),
                    title: "Deliver PR A".into(),
                    description: String::new(),
                    priority: BacklogPriority::P1,
                    user_commitment: "user requested".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::UserUi,
            )
            .unwrap();
        orch.backlog_service
            .update_item(
                &backlog_item.id,
                UpdateBacklogRequest {
                    status: Some(BacklogStatus::InProgress),
                    linked_task_id: Some(Some("sync-a-merged".into())),
                    ..Default::default()
                },
            )
            .unwrap();

        // Task B: PR still OPEN -> MUST SKIP
        let task_open = mk_wt(
            "sync-b-open",
            "proj-pr",
            &repo_str,
            "Open PR B",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/102"),
        );
        std::fs::write(Path::new(&task_open.workdir).join("b.txt"), "b\n").unwrap();
        run_git(&task_open.workdir, &["add", "-A"]);
        run_git(&task_open.workdir, &["commit", "-m", "feat: b"]);
        let head_b = git::head_commit_sha(Path::new(&task_open.workdir)).unwrap();

        // Task C: PR CLOSED unmerged -> MUST SKIP
        let task_closed = mk_wt(
            "sync-c-closed",
            "proj-pr",
            &repo_str,
            "Closed PR C",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/103"),
        );
        std::fs::write(Path::new(&task_closed.workdir).join("c.txt"), "c\n").unwrap();
        run_git(&task_closed.workdir, &["add", "-A"]);
        run_git(&task_closed.workdir, &["commit", "-m", "feat: c"]);
        let head_c = git::head_commit_sha(Path::new(&task_closed.workdir)).unwrap();

        // Task D: PR MERGED but worktree dirty -> probed for remote state, then safely skipped by 5-step evaluator
        let task_dirty = mk_wt(
            "sync-d-dirty",
            "proj-pr",
            &repo_str,
            "Dirty PR D",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/104"),
        );
        std::fs::write(Path::new(&task_dirty.workdir).join("d.txt"), "d\n").unwrap();
        run_git(&task_dirty.workdir, &["add", "-A"]);
        run_git(&task_dirty.workdir, &["commit", "-m", "feat: d"]);
        let head_d = git::head_commit_sha(Path::new(&task_dirty.workdir)).unwrap();
        std::fs::write(Path::new(&task_dirty.workdir).join("untracked.txt"), "wip\n").unwrap();

        // Task E: PR MERGED but local branch has extra commit after merge -> Fail-Closed SKIP
        let task_extra = mk_wt(
            "sync-e-extra",
            "proj-pr",
            &repo_str,
            "Extra commit PR E",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/105"),
        );
        std::fs::write(Path::new(&task_extra.workdir).join("e.txt"), "e1\n").unwrap();
        run_git(&task_extra.workdir, &["add", "-A"]);
        run_git(&task_extra.workdir, &["commit", "-m", "feat: e1"]);
        let head_e_pr = git::head_commit_sha(Path::new(&task_extra.workdir)).unwrap();
        std::fs::write(Path::new(&task_extra.workdir).join("e.txt"), "e2\n").unwrap();
        run_git(&task_extra.workdir, &["add", "-A"]);
        run_git(&task_extra.workdir, &["commit", "-m", "feat: e2 after merge"]);

        // Task F: PR MERGED but headRefOid missing -> Fail-Closed SKIP
        let task_no_oid = mk_wt(
            "sync-f-no-oid",
            "proj-pr",
            &repo_str,
            "No OID PR F",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/106"),
        );
        std::fs::write(Path::new(&task_no_oid.workdir).join("f.txt"), "f\n").unwrap();
        run_git(&task_no_oid.workdir, &["add", "-A"]);
        run_git(&task_no_oid.workdir, &["commit", "-m", "feat: f"]);

        // Task G: LocalMergeAndCleanup project -> EXCLUDED from PR polling
        let task_local_policy = mk_wt(
            "sync-g-local",
            "proj-local",
            &local_merge_repo,
            "Local merge G",
            TaskStatus::Done,
            Some("https://github.com/acme/local/pull/107"),
        );

        // Task I: Shared with a LIVE running peer -> probed for remote state, then safely skipped on MERGED
        let task_live_shared = mk_wt(
            "sync-i-shared",
            "proj-pr",
            &repo_str,
            "Shared live PR I",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/108"),
        );
        let head_i = git::head_commit_sha(Path::new(&task_live_shared.workdir)).unwrap();
        let live_peer = sample_task(
            "sync-i-peer-running",
            "proj-pr",
            TaskStatus::Running,
            ISOLATION_SHARED,
            &task_live_shared.workdir,
            task_live_shared.branch_name.clone(),
            task_live_shared.base_branch.clone(),
            None,
        );
        db.insert_task(&live_peer).unwrap();

        // Task J: Shared with a STANDBY peer -> probed for remote state, then safely skipped on MERGED
        let task_standby_shared = mk_wt(
            "sync-j-standby-shared",
            "proj-pr",
            &repo_str,
            "Shared standby PR J",
            TaskStatus::Done,
            Some("https://github.com/acme/repo/pull/109"),
        );
        let head_j = git::head_commit_sha(Path::new(&task_standby_shared.workdir)).unwrap();
        let standby_peer = sample_task(
            "sync-j-peer-standby",
            "proj-pr",
            TaskStatus::Standby,
            ISOLATION_SHARED,
            &task_standby_shared.workdir,
            task_standby_shared.branch_name.clone(),
            task_standby_shared.base_branch.clone(),
            None,
        );
        db.insert_task(&standby_peer).unwrap();

        // Task K: Existing directory that is NOT a git repo -> MUST STILL SKIP BEFORE CALLING PROBER
        let non_git_dir = base_dir.join("not-a-git-repo");
        std::fs::create_dir_all(&non_git_dir).unwrap();
        let task_not_git = sample_task(
            "sync-k-not-git",
            "proj-pr",
            TaskStatus::Done,
            ISOLATION_WORKTREE,
            &non_git_dir.to_string_lossy(),
            Some("feat/not-git".into()),
            Some("main".into()),
            Some("https://github.com/acme/repo/pull/110"),
        );
        db.insert_task(&task_not_git).unwrap();

        let probed_urls: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let prober = |_repo_dir: &str, _branch: Option<&str>, pr_url: Option<&str>| {
            let url = pr_url.unwrap_or_default().to_string();
            probed_urls.borrow_mut().push(url.clone());
            match url.as_str() {
                "https://github.com/acme/repo/pull/101" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T02:00:00Z".into()),
                    head_ref_oid: Some(head_a.clone()),
                }),
                "https://github.com/acme/repo/pull/102" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: Some(head_b.clone()),
                }),
                "https://github.com/acme/repo/pull/103" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "closed".into(),
                    merged_at: None,
                    head_ref_oid: Some(head_c.clone()),
                }),
                "https://github.com/acme/repo/pull/104" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T02:02:00Z".into()),
                    head_ref_oid: Some(head_d.clone()),
                }),
                "https://github.com/acme/repo/pull/105" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T02:05:00Z".into()),
                    head_ref_oid: Some(head_e_pr.clone()),
                }),
                "https://github.com/acme/repo/pull/106" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T02:10:00Z".into()),
                    head_ref_oid: None,
                }),
                "https://github.com/acme/repo/pull/108" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T02:12:00Z".into()),
                    head_ref_oid: Some(head_i.clone()),
                }),
                "https://github.com/acme/repo/pull/109" => Ok(RemotePrInfo {
                    url: Some(url),
                    state: "merged".into(),
                    merged_at: Some("2026-12-30T02:14:00Z".into()),
                    head_ref_oid: Some(head_j.clone()),
                }),
                other => panic!("unexpected PR probe for {}", other),
            }
        };

        let report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(Instant::now(), false, prober, |_| {})
            .unwrap();

        // Scanned A, B, C, D, E, F, I, J, K (9 tasks; G excluded by LocalMergeAndCleanup)
        assert_eq!(report.scanned_count, 9);
        assert_eq!(report.cleaned.len(), 1);
        assert_eq!(report.cleaned[0].task_id, "sync-a-merged");
        assert_eq!(report.skipped.len(), 8);
        assert!(report.errors.is_empty());

        // LocalMergeAndCleanup (107) and NotAGitRepo (110) were NEVER probed over network;
        // Dirty (104), live-shared (108), and standby-shared (109) ARE probed (decoupled)
        // and still safely skipped by the 5-step evaluator on MERGED!
        let probed = probed_urls.borrow();
        assert!(!probed.iter().any(|u| u.ends_with("/107")));
        assert!(!probed.iter().any(|u| u.ends_with("/110")));
        assert!(probed.iter().any(|u| u.ends_with("/104")));
        assert!(probed.iter().any(|u| u.ends_with("/108")));
        assert!(probed.iter().any(|u| u.ends_with("/109")));

        // Verify Task A cleaned + branch deleted + archived + event/audit/backlog/peer/notification updated
        assert!(!Path::new(&task_merged.workdir).exists());
        assert!(!git::branch_exists(
            &repo_str,
            task_merged.branch_name.as_deref().unwrap()
        ));
        let cleaned_a = db.get_task("sync-a-merged").unwrap().unwrap();
        assert_eq!(cleaned_a.status_enum(), Some(TaskStatus::Archived));
        assert_eq!(cleaned_a.isolation_type, ISOLATION_WORKTREE_CLEANED);
        assert_eq!(cleaned_a.workdir, repo_str);
        assert!(cleaned_a.agy_conversation_id.is_none());
        assert_eq!(cleaned_a.diff_files_count, 0);

        let peer_after = db.get_task("sync-a-peer-done").unwrap().unwrap();
        assert_eq!(peer_after.isolation_type, ISOLATION_DIRECT);
        assert_eq!(peer_after.workdir, repo_str);
        assert!(peer_after.agy_conversation_id.is_none());

        let events = db.list_task_events("sync-a-merged", 20).unwrap();
        let cleanup_ev = events
            .iter()
            .find(|e| e.event_type == "cleanup")
            .expect("cleanup task event should be recorded");
        assert!(cleanup_ev.content.contains("2026-12-30T02:00:00Z"));
        assert!(!cleanup_ev.content.contains("<TEAM_"));

        let backlog_after = db.get_backlog_item(&backlog_item.id).unwrap().unwrap();
        assert_eq!(backlog_after.status, BacklogStatus::Done);

        let notifs = host.notifications.lock().unwrap();
        assert_eq!(notifs.len(), 1);
        drop(notifs);

        // Verify all guarded tasks (B/C/D/E/F/G/I/J) preserved their worktrees and Done status
        for preserved in [
            &task_open,
            &task_closed,
            &task_dirty,
            &task_extra,
            &task_no_oid,
            &task_local_policy,
            &task_live_shared,
            &task_standby_shared,
        ] {
            assert!(
                Path::new(&preserved.workdir).exists(),
                "worktree for {} must be preserved",
                preserved.id
            );
            let t = db.get_task(&preserved.id).unwrap().unwrap();
            assert_eq!(t.status_enum(), Some(TaskStatus::Done));
            assert_eq!(t.isolation_type, ISOLATION_WORKTREE);
        }
        // Standby peer must retain ISOLATION_SHARED and isolated worktree path (never downgraded to direct)
        let standby_after = db.get_task("sync-j-peer-standby").unwrap().unwrap();
        assert_eq!(standby_after.isolation_type, ISOLATION_SHARED);
        assert_eq!(standby_after.workdir, task_standby_shared.workdir);

        // Verify specific skip reasons
        let skip_reason = |id: &str| {
            report
                .skipped
                .iter()
                .find(|s| s.task_id == id)
                .map(|s| s.reason)
        };
        assert_eq!(
            skip_reason("sync-b-open"),
            Some(WorktreeCleanupBlockReason::PrStillOpen)
        );
        assert_eq!(
            skip_reason("sync-c-closed"),
            Some(WorktreeCleanupBlockReason::PrClosedUnmerged)
        );
        assert_eq!(
            skip_reason("sync-d-dirty"),
            Some(WorktreeCleanupBlockReason::WorktreeDirty)
        );
        assert_eq!(
            skip_reason("sync-e-extra"),
            Some(WorktreeCleanupBlockReason::LocalCommitsAfterPrMerge)
        );
        assert_eq!(
            skip_reason("sync-f-no-oid"),
            Some(WorktreeCleanupBlockReason::UnmergedChanges)
        );
        assert_eq!(
            skip_reason("sync-i-shared"),
            Some(WorktreeCleanupBlockReason::SharedWithActiveTask)
        );
        assert_eq!(
            skip_reason("sync-j-standby-shared"),
            Some(WorktreeCleanupBlockReason::SharedWithActiveTask)
        );
        assert_eq!(
            skip_reason("sync-k-not-git"),
            Some(WorktreeCleanupBlockReason::NotAGitRepo)
        );

        // Idempotency: running a second sweep must NOT re-scan Task A
        let second_probed = RefCell::new(Vec::<String>::new());
        let second_report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                Instant::now(),
                true,
                |_r, _b, pr_url| {
                    second_probed
                        .borrow_mut()
                        .push(pr_url.unwrap_or_default().to_string());
                    Ok(RemotePrInfo {
                        url: pr_url.map(str::to_string),
                        state: "open".into(),
                        merged_at: None,
                        head_ref_oid: None,
                    })
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(second_report.scanned_count, 8);
        assert!(second_report.cleaned.is_empty());
        assert!(!second_probed.borrow().iter().any(|u| u.ends_with("/101")));

        for t in [
            &task_open,
            &task_closed,
            &task_dirty,
            &task_extra,
            &task_no_oid,
            &task_live_shared,
            &task_standby_shared,
        ] {
            let _ = git::cleanup_worktree(&repo_str, &t.workdir, t.branch_name.as_deref(), true);
        }
        let _ = git::cleanup_worktree(
            &local_merge_repo,
            &task_local_policy.workdir,
            task_local_policy.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_pr_sync_silent_fail_closed_on_network_auth_cli_and_rate_limit() {
        let base_dir =
            std::env::temp_dir().join(format!("baton-pr-sync-err-{}", Uuid::new_v4()));
        let repo_str = init_repo(&base_dir.join("repo"));

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost::new()),
            tokio::runtime::Handle::current(),
        );
        db.upsert_project(&sample_project(
            "proj-err",
            &repo_str,
            DeliveryPolicy::KeepWorktreeForReview,
        ))
        .unwrap();

        let mk_committed_task = |id: &str, pr_url: &str| {
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                "proj-err",
                id,
                id,
                ISOLATION_WORKTREE,
                0,
                None,
                orch.worktrees_root(),
            )
            .unwrap();
            std::fs::write(Path::new(&wt.workdir).join(format!("{}.txt", id)), "x\n").unwrap();
            run_git(&wt.workdir, &["add", "-A"]);
            run_git(&wt.workdir, &["commit", "-m", "feat: x"]);
            let task = sample_task(
                id,
                "proj-err",
                TaskStatus::Done,
                ISOLATION_WORKTREE,
                &wt.workdir,
                wt.branch_name.clone(),
                wt.base_branch.clone(),
                Some(pr_url),
            );
            db.insert_task(&task).unwrap();
            task
        };

        let t1 = mk_committed_task("err-t1", "https://github.com/acme/repo/pull/201");
        let t2 = mk_committed_task("err-t2", "https://github.com/acme/repo/pull/202");
        let t3_enterprise =
            mk_committed_task("err-t3", "https://github.corp.example/org/repo/pull/301");

        let t0 = Instant::now();

        // 1. NotAuthenticated -> applies per-host cooldown for github.com (skips t2 on github.com)
        //    while STILL probing t3 on a different host (github.corp.example) independently!
        let auth_probed_urls = RefCell::new(Vec::<String>::new());
        let auth_report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                t0,
                false,
                |_, _, pr_url| {
                    let url = pr_url.unwrap_or_default().to_string();
                    auth_probed_urls.borrow_mut().push(url.clone());
                    if url.contains("github.corp.example") {
                        Ok(RemotePrInfo {
                            url: Some(url),
                            state: "open".into(),
                            merged_at: None,
                            head_ref_oid: None,
                        })
                    } else {
                        Err(RemotePrLookupError::NotAuthenticated)
                    }
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(
            auth_probed_urls.borrow().len(),
            2,
            "second github.com task must be skipped by per-host auth backoff while corp host still probes"
        );
        assert!(auth_probed_urls
            .borrow()
            .iter()
            .any(|u| u.contains("github.corp.example")));
        assert_eq!(auth_report.probe_errors, 1);
        assert!(auth_report.cleaned.is_empty());
        assert!(!auth_report.rate_limited);
        assert!(Path::new(&t1.workdir).exists());
        assert!(Path::new(&t2.workdir).exists());
        assert!(Path::new(&t3_enterprise.workdir).exists());

        // 2. NetworkOrTimeout after auth backoff expires -> short-circuits after first failure & activates backoff
        let t_net = t0 + PR_SYNC_AUTH_BACKOFF + Duration::from_secs(1);
        let net_calls = RefCell::new(0usize);
        let net_report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                t_net,
                false,
                |_, _, _| {
                    *net_calls.borrow_mut() += 1;
                    Err(RemotePrLookupError::NetworkOrTimeout)
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(*net_calls.borrow(), 1);
        assert!(net_report.network_unavailable);
        assert!(net_report.cleaned.is_empty());

        // Immediate follow-up tick respects backoff without invoking prober
        let backoff_report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                t_net + Duration::from_secs(60),
                false,
                |_, _, _| panic!("prober must not be called while in backoff"),
                |_| {},
            )
            .unwrap();
        assert!(backoff_report.skipped_due_to_backoff);
        assert_eq!(backoff_report.scanned_count, 0);

        // 3. After network backoff expires, CliUnavailable short-circuits & sets CLI backoff
        let t_after_net = t_net + PR_SYNC_NETWORK_BACKOFF + Duration::from_secs(1);
        let cli_calls = RefCell::new(0usize);
        let cli_report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                t_after_net,
                false,
                |_, _, _| {
                    *cli_calls.borrow_mut() += 1;
                    Err(RemotePrLookupError::CliUnavailable)
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(*cli_calls.borrow(), 1);
        assert!(cli_report.cli_unavailable);
        assert!(cli_report.cleaned.is_empty());

        // 4. After CLI backoff expires, RateLimited short-circuits & sets 15-min backoff
        let t_after_cli = t_after_net + PR_SYNC_CLI_UNAVAILABLE_BACKOFF + Duration::from_secs(1);
        let rl_calls = RefCell::new(0usize);
        let rl_report = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                t_after_cli,
                false,
                |_, _, _| {
                    *rl_calls.borrow_mut() += 1;
                    Err(RemotePrLookupError::RateLimited)
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(*rl_calls.borrow(), 1);
        assert!(rl_report.rate_limited);
        assert!(rl_report.cleaned.is_empty());

        // Still in rate-limit backoff after 5 minutes
        let still_backed_off = orch
            .pr_sync_service
            .sync_merged_prs_with_prober(
                t_after_cli + Duration::from_secs(5 * 60),
                false,
                |_, _, _| panic!("prober must remain paused during rate-limit backoff"),
                |_| {},
            )
            .unwrap();
        assert!(still_backed_off.skipped_due_to_backoff);

        // All worktrees remain completely untouched across all failure modes
        assert!(Path::new(&t1.workdir).exists());
        assert!(Path::new(&t2.workdir).exists());
        assert!(Path::new(&t3_enterprise.workdir).exists());
        assert_eq!(
            db.get_task("err-t1").unwrap().unwrap().status_enum(),
            Some(TaskStatus::Done)
        );
        assert_eq!(
            db.get_task("err-t2").unwrap().unwrap().status_enum(),
            Some(TaskStatus::Done)
        );
        assert_eq!(
            db.get_task("err-t3").unwrap().unwrap().status_enum(),
            Some(TaskStatus::Done)
        );

        let _ = git::cleanup_worktree(&repo_str, &t1.workdir, t1.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(&repo_str, &t2.workdir, t2.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(
            &repo_str,
            &t3_enterprise.workdir,
            t3_enterprise.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_pr_sync_two_stage_lazy_ci_sensing_and_bounded_self_heal() {
        let base_dir =
            std::env::temp_dir().join(format!("baton-pr-sync-ci-{}", Uuid::new_v4()));
        let repo_str = init_repo(&base_dir.join("repo"));

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost::new()),
            tokio::runtime::Handle::current(),
        );
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 1;
        settings.default_autonomy_level = crate::models::AutonomyLevel::Milestone;
        db.save_settings(&settings).unwrap();

        let proj = sample_project("proj-ci-sync", &repo_str, DeliveryPolicy::CreateReadyPr);
        db.upsert_project(&proj).unwrap();

        let mk_committed_wt = |id: &str, file: &str, pr_url: &str| {
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                "proj-ci-sync",
                id,
                id,
                ISOLATION_WORKTREE,
                0,
                None,
                orch.worktrees_root(),
            )
            .unwrap();
            std::fs::write(Path::new(&wt.workdir).join(file), "content\n").unwrap();
            run_git(&wt.workdir, &["add", "-A"]);
            run_git(&wt.workdir, &["commit", "-m", "feat: ci test"]);
            let head = git::head_commit_sha(Path::new(&wt.workdir)).unwrap();
            let task = sample_task(
                id,
                "proj-ci-sync",
                TaskStatus::Done,
                ISOLATION_WORKTREE,
                &wt.workdir,
                wt.branch_name.clone(),
                wt.base_branch.clone(),
                Some(pr_url),
            );
            db.insert_task(&task).unwrap();
            (task, head)
        };

        // 1. Passing PR -> Stage-1 runs, Stage-2 log fetch NEVER called
        let (t_pass, head_pass) =
            mk_committed_wt("ci-pass", "pass.txt", "https://github.com/acme/repo/pull/501");
        // 2. Pending PR -> Stage-1 runs, Stage-2 log fetch NEVER called
        let (t_pend, head_pend) =
            mk_committed_wt("ci-pend", "pend.txt", "https://github.com/acme/repo/pull/502");
        // 3. Dirty worktree + Failing PR -> read-only CI sensing persisted, auto-heal strictly blocked
        let (t_dirty, head_dirty) =
            mk_committed_wt("ci-dirty", "dirty.txt", "https://github.com/acme/repo/pull/503");
        std::fs::write(Path::new(&t_dirty.workdir).join("wip.txt"), "dirty\n").unwrap();
        // 4. Shared worktree + Failing PR -> read-only CI sensing persisted, auto-heal strictly blocked
        let (t_shared, head_shared) =
            mk_committed_wt("ci-shared", "shared.txt", "https://github.com/acme/repo/pull/504");
        let shared_peer = sample_task(
            "ci-shared-peer",
            "proj-ci-sync",
            TaskStatus::Done,
            ISOLATION_SHARED,
            &t_shared.workdir,
            t_shared.branch_name.clone(),
            t_shared.base_branch.clone(),
            None,
        );
        db.insert_task(&shared_peer).unwrap();
        // 5. Clean isolated worktree + Failing PR -> Stage-1 & Stage-2 run, bounded self-heal triggered!
        let (t_heal, head_heal) =
            mk_committed_wt("ci-heal", "heal.txt", "https://github.com/acme/repo/pull/505");

        let log_calls: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let healed_tasks: RefCell<Vec<String>> = RefCell::new(Vec::new());

        let pr_prober = |_: &str, _: Option<&str>, pr_url: Option<&str>| {
            let url = pr_url.unwrap_or_default().to_string();
            let head = match url.as_str() {
                u if u.ends_with("/501") => head_pass.clone(),
                u if u.ends_with("/502") => head_pend.clone(),
                u if u.ends_with("/503") => head_dirty.clone(),
                u if u.ends_with("/504") => head_shared.clone(),
                u if u.ends_with("/505") => head_heal.clone(),
                other => panic!("unexpected PR {}", other),
            };
            Ok(RemotePrInfo {
                url: Some(url),
                state: "open".into(),
                merged_at: None,
                head_ref_oid: Some(head),
            })
        };

        let checks_prober = |_: &str, _: Option<&str>, pr_url: Option<&str>| {
            let url = pr_url.unwrap_or_default();
            if url.ends_with("/501") {
                Ok(RemotePrChecks {
                    status: CiStatus::Passing,
                    total_checks: 2,
                    passed_checks: 2,
                    ..Default::default()
                })
            } else if url.ends_with("/502") {
                Ok(RemotePrChecks {
                    status: CiStatus::Pending,
                    total_checks: 2,
                    passed_checks: 1,
                    pending_checks: 1,
                    ..Default::default()
                })
            } else {
                let run_id = if url.ends_with("/503") {
                    "9003"
                } else if url.ends_with("/504") {
                    "9004"
                } else {
                    "9005"
                };
                Ok(RemotePrChecks {
                    status: CiStatus::Failing,
                    total_checks: 2,
                    passed_checks: 1,
                    failed_checks: 1,
                    failed_check_names: vec!["CI / test".into()],
                    primary_failed_run_id: Some(run_id.into()),
                    ..Default::default()
                })
            }
        };

        let log_prober = |_: &str, run_id: &str| {
            log_calls.borrow_mut().push(run_id.to_string());
            Ok(format!("run {} error: assertion failed in module_x", run_id))
        };

        let report = orch
            .pr_sync_service
            .sync_prs_with_probers(
                Instant::now(),
                true,
                pr_prober,
                checks_prober,
                log_prober,
                |_| {},
                |task, project, ci_state, is_dirty, is_shared, head_match| {
                    orch.continuation_service
                        .handle_ci_failure_for_task_with_dispatcher(
                            task,
                            project,
                            ci_state,
                            is_dirty,
                            is_shared,
                            head_match,
                            |tid, _prompt| {
                                healed_tasks.borrow_mut().push(tid.to_string());
                                Ok(())
                            },
                        )
                },
            )
            .unwrap();

        assert_eq!(report.ci_checked_count, 5);
        assert_eq!(report.ci_failing_count, 3);
        assert_eq!(report.ci_heal_triggered, vec!["ci-heal".to_string()]);
        assert_eq!(*healed_tasks.borrow(), vec!["ci-heal".to_string()]);

        // Stage-2 lazy log fetch ONLY invoked for the 3 failing PRs (never for passing/pending)!
        let logs = log_calls.borrow().clone();
        assert_eq!(logs.len(), 3);
        assert!(logs.contains(&"9003".to_string()));
        assert!(logs.contains(&"9004".to_string()));
        assert!(logs.contains(&"9005".to_string()));

        // Verify persisted `task_ci_states`
        let s_pass = db.get_task_ci_state("ci-pass").unwrap().unwrap();
        assert_eq!(s_pass.status, CiStatus::Passing);
        assert!(s_pass.failure_summary.is_empty());

        let s_pend = db.get_task_ci_state("ci-pend").unwrap().unwrap();
        assert_eq!(s_pend.status, CiStatus::Pending);

        let s_dirty = db.get_task_ci_state("ci-dirty").unwrap().unwrap();
        assert_eq!(s_dirty.status, CiStatus::Failing);
        assert!(s_dirty.failure_summary.contains("9003"));
        assert_eq!(s_dirty.heal_blocked_reason.as_deref(), Some("worktree_dirty"));

        let s_shared = db.get_task_ci_state("ci-shared").unwrap().unwrap();
        assert_eq!(s_shared.status, CiStatus::Failing);
        assert!(s_shared.failure_summary.contains("9004"));
        assert_eq!(
            s_shared.heal_blocked_reason.as_deref(),
            Some("shared_worktree")
        );

        let s_heal = db.get_task_ci_state("ci-heal").unwrap().unwrap();
        assert_eq!(s_heal.status, CiStatus::Failing);
        assert_eq!(s_heal.heal_blocked_reason, None);
        assert_eq!(s_heal.last_healed_sha.as_deref(), Some(head_heal.as_str()));
        assert_eq!(s_heal.heal_attempts_for_sha, 1);

        // Second sweep on the exact same failing SHAs:
        // - Stage-2 log prober MUST NOT be re-called (cached summary reused!)
        // - `ci-heal` MUST NOT re-trigger self-heal (`already_healed_for_sha`)!
        let second_log_calls = RefCell::new(0usize);
        let second_report = orch
            .pr_sync_service
            .sync_prs_with_probers(
                Instant::now(),
                true,
                pr_prober,
                checks_prober,
                |_, _| {
                    *second_log_calls.borrow_mut() += 1;
                    Ok("should not be called".into())
                },
                |_| {},
                |task, project, ci_state, is_dirty, is_shared, head_match| {
                    orch.continuation_service
                        .handle_ci_failure_for_task_with_dispatcher(
                            task,
                            project,
                            ci_state,
                            is_dirty,
                            is_shared,
                            head_match,
                            |_, _| panic!("must not re-trigger self-heal on second tick"),
                        )
                },
            )
            .unwrap();
        assert_eq!(*second_log_calls.borrow(), 0);
        assert!(second_report.ci_heal_triggered.is_empty());

        for t in [&t_pass, &t_pend, &t_dirty, &t_shared, &t_heal] {
            let _ = git::cleanup_worktree(&repo_str, &t.workdir, t.branch_name.as_deref(), true);
        }
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_pr_sync_stage2_timeout_degrades_without_hol_blocking_and_merge_clears_ci_state() {
        let base_dir =
            std::env::temp_dir().join(format!("baton-pr-sync-stage2-{}", Uuid::new_v4()));
        let repo_str = init_repo(&base_dir.join("repo"));

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost::new()),
            tokio::runtime::Handle::current(),
        );
        let proj = sample_project("proj-s2", &repo_str, DeliveryPolicy::CreateReadyPr);
        db.upsert_project(&proj).unwrap();

        let mk_wt = |id: &str, file: &str, pr_url: &str| {
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                "proj-s2",
                id,
                id,
                ISOLATION_WORKTREE,
                0,
                None,
                orch.worktrees_root(),
            )
            .unwrap();
            std::fs::write(Path::new(&wt.workdir).join(file), "x\n").unwrap();
            run_git(&wt.workdir, &["add", "-A"]);
            run_git(&wt.workdir, &["commit", "-m", "feat: x"]);
            let head = git::head_commit_sha(Path::new(&wt.workdir)).unwrap();
            let task = sample_task(
                id,
                "proj-s2",
                TaskStatus::Done,
                ISOLATION_WORKTREE,
                &wt.workdir,
                wt.branch_name.clone(),
                wt.base_branch.clone(),
                Some(pr_url),
            );
            db.insert_task(&task).unwrap();
            (task, head)
        };

        let (_t_timeout, head_1) =
            mk_wt("s2-timeout", "t1.txt", "https://github.com/acme/repo/pull/601");
        let (t_next, head_2) =
            mk_wt("s2-next", "t2.txt", "https://github.com/acme/repo/pull/602");

        // Stage-2 log fetch times out on PR 601 -> must persist confirmed Stage-1 `Failing`
        // degraded state AND still proceed to scan PR 602 without global network backoff!
        let report = orch
            .pr_sync_service
            .sync_prs_with_probers(
                Instant::now(),
                true,
                |_, _, pr_url| {
                    let url = pr_url.unwrap_or_default().to_string();
                    let head = if url.ends_with("/601") {
                        head_1.clone()
                    } else {
                        head_2.clone()
                    };
                    Ok(RemotePrInfo {
                        url: Some(url),
                        state: "open".into(),
                        merged_at: None,
                        head_ref_oid: Some(head),
                    })
                },
                |_, _, pr_url| {
                    let url = pr_url.unwrap_or_default();
                    if url.ends_with("/601") {
                        Ok(RemotePrChecks {
                            status: CiStatus::Failing,
                            total_checks: 2,
                            passed_checks: 1,
                            failed_checks: 1,
                            failed_check_names: vec!["CI / huge-log".into()],
                            primary_failed_run_id: Some("60100".into()),
                            ..Default::default()
                        })
                    } else {
                        Ok(RemotePrChecks {
                            status: CiStatus::Passing,
                            total_checks: 2,
                            passed_checks: 2,
                            ..Default::default()
                        })
                    }
                },
                |_, run_id| {
                    assert_eq!(run_id, "60100");
                    Err(RemotePrLookupError::NetworkOrTimeout)
                },
                |_| {},
                |_, _, _, _, _, _| panic!("degraded Stage-2 must stay read-only without blind heal"),
            )
            .unwrap();

        assert!(!report.network_unavailable, "single huge log timeout must not trip global backoff");
        assert_eq!(report.ci_checked_count, 2, "second PR must not be head-of-line blocked");
        let s1 = db
            .get_task_ci_state("s2-timeout")
            .unwrap()
            .expect("confirmed Stage-1 Failing must be persisted despite Stage-2 timeout");
        assert_eq!(s1.status, CiStatus::Failing);
        assert_eq!(s1.heal_blocked_reason.as_deref(), Some("log_fetch_degraded"));
        assert!(s1.failure_summary.contains("CI / huge-log"));

        let s2 = db.get_task_ci_state("s2-next").unwrap().unwrap();
        assert_eq!(s2.status, CiStatus::Passing);

        // Once PR 601 merges and PR 602 closes, both `task_ci_states` rows MUST be cleared!
        let merge_report = orch
            .pr_sync_service
            .sync_prs_with_probers(
                Instant::now(),
                true,
                |_, _, pr_url| {
                    let url = pr_url.unwrap_or_default().to_string();
                    if url.ends_with("/601") {
                        Ok(RemotePrInfo {
                            url: Some(url),
                            state: "merged".into(),
                            merged_at: Some("2026-12-30T03:00:00Z".into()),
                            head_ref_oid: Some(head_1.clone()),
                        })
                    } else {
                        Ok(RemotePrInfo {
                            url: Some(url),
                            state: "closed".into(),
                            merged_at: None,
                            head_ref_oid: Some(head_2.clone()),
                        })
                    }
                },
                |_, _, _| Ok(RemotePrChecks::default()),
                |_, _| Ok(String::new()),
                |_| {},
                |_, _, _, _, _, _| panic!("merged/closed PRs must not invoke CI failure handler"),
            )
            .unwrap();
        assert_eq!(merge_report.cleaned.len(), 1);
        assert_eq!(merge_report.cleaned[0].task_id, "s2-timeout");
        assert_eq!(
            db.get_task("s2-timeout")
                .unwrap()
                .unwrap()
                .merged_pr_head_sha
                .as_deref(),
            Some(head_1.as_str()),
            "merged PR must persist tasks.merged_pr_head_sha for 2ms local verification"
        );
        assert!(
            db.get_task_ci_state("s2-timeout").unwrap().is_none(),
            "merged PR must clear stale task_ci_states row"
        );
        assert!(
            db.get_task_ci_state("s2-next").unwrap().is_none(),
            "closed PR must clear stale task_ci_states row"
        );

        let _ = git::cleanup_worktree(&repo_str, &t_next.workdir, t_next.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn test_group_github_prs_for_batch_separates_fork_and_upstream_repos() {
        let base_dir =
            std::env::temp_dir().join(format!("baton-pr-fork-group-{}", Uuid::new_v4()));
        let repo_str = init_repo(&base_dir.join("fork-repo"));
        run_git(
            &repo_str,
            &["remote", "add", "origin", "https://github.com/alice/demo.git"],
        );

        let proj = sample_project("p-fork", &repo_str, DeliveryPolicy::KeepWorktreeForReview);
        let mut projects = HashMap::new();
        projects.insert(proj.id.clone(), proj);

        let t_upstream_42 = sample_task(
            "t-up-42",
            "p-fork",
            TaskStatus::Done,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/a".into()),
            Some("main".into()),
            Some("https://github.com/upstream-org/demo/pull/42"),
        );
        let t_fork_42 = sample_task(
            "t-fork-42",
            "p-fork",
            TaskStatus::Done,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/b".into()),
            Some("main".into()),
            Some("https://github.com/alice/demo/pull/42"),
        );
        let t_upstream_99 = sample_task(
            "t-up-99",
            "p-fork",
            TaskStatus::Done,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/c".into()),
            Some("main".into()),
            Some("https://github.com/upstream-org/demo/pull/99"),
        );

        let groups = group_github_prs_for_batch(
            &[t_upstream_42, t_fork_42, t_upstream_99],
            &projects,
            |_| false,
        );
        assert_eq!(groups.len(), 2, "fork and upstream repos must never share a GraphQL batch");

        let upstream = groups
            .iter()
            .find(|g| g.owner == "upstream-org" && g.repo == "demo")
            .expect("expected upstream-org/demo group");
        assert_eq!(upstream.host, "github.com");
        assert_eq!(upstream.targets.len(), 2);
        assert_eq!(upstream.targets[0].1, 42);
        assert_eq!(upstream.targets[1].1, 99);

        let fork = groups
            .iter()
            .find(|g| g.owner == "alice" && g.repo == "demo")
            .expect("expected alice/demo group");
        assert_eq!(fork.targets.len(), 1);
        assert_eq!(fork.targets[0].1, 42);

        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
