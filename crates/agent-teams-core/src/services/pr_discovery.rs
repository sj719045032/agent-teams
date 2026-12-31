//! Authoritative remote PR/MR discovery, shared lookup backoff, and idempotent `pr_url` backfill.
//!
//! Covers scenarios where a sub-agent (or the user in an external terminal) manually runs
//! `git push` + `gh pr create` / `glab mr create` outside Baton's structured delivery flow:
//! - Runs a ~1ms local pre-check (`has_remote_tracking_branch`) or current-turn output signal
//!   check before ever invoking a remote CLI subprocess.
//! - For GitHub remotes, treats `probe_github_pr_info` (`gh pr view -- <branch>`) as the single
//!   authoritative source of truth (never blindly persists unverified URLs scraped from prose).
//! - For GitLab / Bitbucket remotes, requires both a pushed remote-tracking branch and strict
//!   same-origin `(host, repo_path, MR/PR path)` validation.
//! - Always resolves team `shared` members to their authoritative workspace owner task, performs
//!   TOCTOU re-read verification before writing via `Database::update_task_pr_url`, broadcasts
//!   `task-updated` (and `teams-updated` for team workspaces), and strictly preserves all
//!   `VerificationReceipt` invariants (`AGENTS.md §1.10`).

use crate::db::Database;
use crate::git::{self, GitHostKind, RemotePrLookupError};
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::models::{RemotePrInfo, TaskStatus};
use crate::services::team_service::emit_teams_changed_for_db;
use crate::services::workspace_deliverable_service::resolve_workspace_owner_task_in_db;
use anyhow::Result;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Cooldown applied when GitHub API reports primary or secondary rate limiting.
pub(crate) const PR_SYNC_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// Cooldown applied when `gh` CLI binary is not installed on the host.
pub(crate) const PR_SYNC_CLI_UNAVAILABLE_BACKOFF: Duration = Duration::from_secs(10 * 60);
/// Cooldown applied when the host is offline or `gh` times out.
pub(crate) const PR_SYNC_NETWORK_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// Per-host cooldown applied when `gh` is not authenticated for a GitHub host.
pub(crate) const PR_SYNC_AUTH_BACKOFF: Duration = Duration::from_secs(10 * 60);

/// Thread-safe shared backoff tracker preventing repeated failing `gh` subprocesses across
/// `PrSyncService`, `GitService::get_task_git_context`, and post-settlement PR discovery.
#[derive(Default)]
pub struct RemotePrBackoffState {
    global_backoff_until: Mutex<Option<Instant>>,
    auth_backoff_by_host: Mutex<HashMap<String, Instant>>,
}

impl RemotePrBackoffState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_global_backoff(&self, until: Instant) {
        let mut guard = self
            .global_backoff_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(until);
    }

    pub fn is_in_global_backoff(&self, now: Instant) -> bool {
        let guard = self
            .global_backoff_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.is_some_and(|until| now < until)
    }

    pub fn set_host_auth_backoff(&self, host: &str, until: Instant) {
        let mut guard = self
            .auth_backoff_by_host
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.insert(host.trim().to_ascii_lowercase(), until);
    }

    pub fn is_host_in_auth_backoff(&self, host: &str, now: Instant) -> bool {
        let key = host.trim().to_ascii_lowercase();
        let mut guard = self
            .auth_backoff_by_host
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match guard.get(&key).copied() {
            Some(until) if now < until => true,
            Some(_) => {
                guard.remove(&key);
                false
            }
            None => false,
        }
    }

    /// Applies global or per-host cooldown corresponding to `err`.
    pub fn record_lookup_error(&self, err: &RemotePrLookupError, host: &str, now: Instant) {
        match err {
            RemotePrLookupError::RateLimited => {
                self.set_global_backoff(now + PR_SYNC_RATE_LIMIT_BACKOFF);
            }
            RemotePrLookupError::CliUnavailable => {
                self.set_global_backoff(now + PR_SYNC_CLI_UNAVAILABLE_BACKOFF);
            }
            RemotePrLookupError::NetworkOrTimeout => {
                self.set_global_backoff(now + PR_SYNC_NETWORK_BACKOFF);
            }
            RemotePrLookupError::NotAuthenticated => {
                self.set_host_auth_backoff(host, now + PR_SYNC_AUTH_BACKOFF);
            }
            RemotePrLookupError::UnsupportedRemote | RemotePrLookupError::Other(_) => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveredPrSource {
    GithubBranchProbe,
    SameOriginTextFallback,
}

impl DiscoveredPrSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GithubBranchProbe => "github_branch_probe",
            Self::SameOriginTextFallback => "same_origin_text_fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPr {
    pub owner_task_id: String,
    pub url: String,
    pub state: Option<String>,
    pub head_ref_oid: Option<String>,
    pub is_merged: bool,
    pub source: DiscoveredPrSource,
}

/// Collects text snippets from the settled worker turn (recent `"step"` events up to
/// `max_event_id` after the previous turn boundary plus the final `response`) for PR/MR signal
/// detection and same-origin fallback.
///
/// Passing `max_event_id` (the row id of the settled terminal event) prevents concurrent
/// follow-up `"user"` or `"team_handoff"` events appended right after settlement from hiding
/// the settled turn's step outputs.
pub(crate) fn collect_current_turn_hint_texts(
    db: &Database,
    task_id: &str,
    response: &str,
    max_event_id: Option<i64>,
) -> Vec<String> {
    const MAX_STEP_HINTS: usize = 30;
    let events = db.list_task_events(task_id, 80).unwrap_or_default();
    let mut step_hints: Vec<String> = Vec::new();
    let mut skipped_trailing_terminal = false;

    for ev in events.iter().rev() {
        if let Some(ceiling) = max_event_id {
            if ev.id > ceiling {
                continue;
            }
            if ev.id == ceiling {
                skipped_trailing_terminal = true;
                continue;
            }
        }
        let et = ev.event_type.as_str();
        if !skipped_trailing_terminal
            && (et == TaskStatus::Done.as_str() || et == TaskStatus::WaitingInput.as_str())
        {
            skipped_trailing_terminal = true;
            continue;
        }
        if et == "step" {
            let trimmed = ev.content.trim();
            if !trimmed.is_empty() {
                step_hints.push(trimmed.to_string());
                if step_hints.len() >= MAX_STEP_HINTS {
                    break;
                }
            }
            continue;
        }
        if matches!(et, "user" | "init" | "team_handoff")
            || et == TaskStatus::Done.as_str()
            || et == TaskStatus::WaitingInput.as_str()
            || et == TaskStatus::Error.as_str()
            || et == TaskStatus::Stopped.as_str()
        {
            break;
        }
    }

    step_hints.reverse();
    let trimmed_response = response.trim();
    if !trimmed_response.is_empty() {
        step_hints.push(trimmed_response.to_string());
    }
    step_hints
}

/// Production entry point using `git::probe_github_pr_info` for authoritative GitHub PR lookups.
pub fn discover_and_backfill_task_pr_url(
    db: &Database,
    host: &dyn HostBridge,
    backoff: &RemotePrBackoffState,
    task_id: &str,
    hint_texts: &[&str],
) -> Result<Option<DiscoveredPr>> {
    discover_and_backfill_task_pr_url_with_prober(
        db,
        host,
        backoff,
        task_id,
        hint_texts,
        Instant::now(),
        git::probe_github_pr_info,
    )
}

/// Discovers a manually created remote PR/MR for `task_id`'s authoritative workspace owner when
/// `pr_url` is empty, backfills `tasks.pr_url` via `Database::update_task_pr_url`, and emits
/// `task-updated` (plus `teams-updated` for team workspaces).
pub(crate) fn discover_and_backfill_task_pr_url_with_prober<P>(
    db: &Database,
    host: &dyn HostBridge,
    backoff: &RemotePrBackoffState,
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
    ) -> std::result::Result<RemotePrInfo, RemotePrLookupError>,
{
    let Some(raw_task) = db.get_task(task_id)? else {
        return Ok(None);
    };
    let owner = resolve_workspace_owner_task_in_db(db, &raw_task);

    // 1. Preconditions on authoritative workspace owner (Fail-Closed).
    if owner
        .pr_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
    {
        return Ok(None);
    }
    if !owner.owns_feature_branch_workspace() || owner.is_workspace_cleaned() {
        return Ok(None);
    }
    let Some(branch) = owner
        .branch_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if owner
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        == Some(branch)
    {
        return Ok(None);
    }
    let Some(project) = db.get_project(&owner.project_id)? else {
        return Ok(None);
    };
    if project.is_builtin_workspace() {
        return Ok(None);
    }

    let repo_dir = if Path::new(&project.path).exists() && git::is_git_repo(&project.path) {
        project.path.as_str()
    } else if Path::new(&owner.workdir).exists() && git::is_git_repo(&owner.workdir) {
        owner.workdir.as_str()
    } else {
        return Ok(None);
    };

    let Some(remote_url) = git::get_origin_remote_url(repo_dir) else {
        return Ok(None);
    };
    let Some(parsed_remote) = git::parse_git_remote(&remote_url) else {
        return Ok(None);
    };

    // 2. Low-overhead local/signal gate (~1ms) to avoid unnecessary remote CLI spawns.
    let branch_pushed = git::has_remote_tracking_branch(repo_dir, branch);
    let has_text_hint = hint_texts.iter().any(|t| git::text_hints_pr_creation(t));
    if !branch_pushed && !has_text_hint {
        return Ok(None);
    }

    // 3. Authoritative discovery per host kind.
    let discovered = match parsed_remote.kind {
        GitHostKind::GitHub => {
            if backoff.is_in_global_backoff(now)
                || backoff.is_host_in_auth_backoff(&parsed_remote.host, now)
            {
                return Ok(None);
            }
            match prober(repo_dir, Some(branch), None) {
                Ok(info) => {
                    let Some(url) = info
                        .url
                        .as_deref()
                        .map(str::trim)
                        .filter(|u| git::is_valid_pr_url(u) && git::parse_github_pr_url(u).is_some())
                        .map(str::to_string)
                    else {
                        return Ok(None);
                    };
                    let is_merged = info.is_merged();
                    DiscoveredPr {
                        owner_task_id: owner.id.clone(),
                        url,
                        state: Some(info.state),
                        head_ref_oid: info.head_ref_oid,
                        is_merged,
                        source: DiscoveredPrSource::GithubBranchProbe,
                    }
                }
                Err(err) => {
                    backoff.record_lookup_error(&err, &parsed_remote.host, now);
                    logging::debug_fields(
                        "pr-discovery",
                        "github_branch_probe_skipped",
                        &[
                            ("task_id", &owner.id),
                            ("branch", branch),
                            ("host", &parsed_remote.host),
                        ],
                    );
                    return Ok(None);
                }
            }
        }
        GitHostKind::GitLab | GitHostKind::Bitbucket => {
            // Fail-Closed for non-GitHub hosts: require confirmed remote tracking branch so
            // historical/referenced MR URLs in prose are never attached to an unpushed task.
            if !branch_pushed {
                return Ok(None);
            }
            let Some(url) = hint_texts
                .iter()
                .rev()
                .find_map(|t| git::extract_same_origin_pr_url_from_text(t, &remote_url))
            else {
                return Ok(None);
            };
            DiscoveredPr {
                owner_task_id: owner.id.clone(),
                url,
                state: None,
                head_ref_oid: None,
                is_merged: false,
                source: DiscoveredPrSource::SameOriginTextFallback,
            }
        }
        GitHostKind::Other => return Ok(None),
    };

    // 4. TOCTOU re-read verification BEFORE mutating SQLite to guard against concurrent
    //    `create_task_pr`, worktree cleanup, archival, or branch recreation.
    let Some(latest_owner) = db.get_task(&owner.id)? else {
        return Ok(None);
    };
    if latest_owner
        .pr_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
        || !latest_owner.owns_feature_branch_workspace()
        || latest_owner.is_workspace_cleaned()
        || latest_owner.branch_name.as_deref().map(str::trim) != Some(branch)
    {
        logging::debug_fields(
            "pr-discovery",
            "backfill_skipped_stale_task_state",
            &[("task_id", &owner.id), ("branch", branch)],
        );
        return Ok(None);
    }

    // 5. Persist remote factual metadata via the single DB write entry point and broadcast UI refresh.
    db.update_task_pr_url(&latest_owner.id, Some(&discovered.url))?;
    if discovered.is_merged {
        if let Some(oid) = discovered
            .head_ref_oid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = db.update_task_merged_pr_head_sha(&latest_owner.id, Some(oid));
        }
    }

    if let Ok(Some(updated)) = db.get_task(&latest_owner.id) {
        emit_serialized(host, "task-updated", &updated);
    }
    if latest_owner.team_id.is_some() {
        emit_teams_changed_for_db(db, host);
    }

    logging::info_fields(
        "pr-discovery",
        "task_pr_url_backfilled",
        &[
            ("task_id", &latest_owner.id),
            ("source_task_id", task_id),
            ("branch", branch),
            ("pr_url", &discovered.url),
            ("source", discovered.source.as_str()),
        ],
    );

    Ok(Some(discovered))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        DeliveryPolicy, Project, Task, Team, TeamConclusionSource, TeamStatus,
        WorkspaceAccessMode, ISOLATION_SHARED, ISOLATION_WORKTREE, ISOLATION_WORKTREE_CLEANED,
    };
    use crate::orchestrator::Orchestrator;
    use std::cell::Cell;
    use std::process::Command;
    use std::sync::Arc;
    use uuid::Uuid;

    struct RecordingHost {
        events: Mutex<Vec<(String, serde_json::Value)>>,
    }

    impl RecordingHost {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }

        fn events_named(&self, name: &str) -> Vec<serde_json::Value> {
            self.events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|(ev, _)| ev == name)
                .map(|(_, payload)| payload.clone())
                .collect()
        }
    }

    impl HostBridge for RecordingHost {
        fn emit_event(&self, event: &str, payload: serde_json::Value) {
            self.events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((event.to_string(), payload));
        }
        fn notify(&self, _title: &str, _body: &str) {}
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

    fn init_repo_with_origin(name: &str, origin_url: &str) -> (std::path::PathBuf, String) {
        let root = std::env::temp_dir().join(format!("agent-teams-pr-disc-{}-{}", name, Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let repo_str = root.to_string_lossy().to_string();
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(root.join("README.md"), "base\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "init"]);
        run_git(&repo_str, &["remote", "add", "origin", origin_url]);
        (root, repo_str)
    }

    fn open_temp_db(name: &str) -> (std::path::PathBuf, Database) {
        let dir = std::env::temp_dir().join(format!("agent-teams-pr-disc-db-{}-{}", name, Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();
        (dir, db)
    }

    fn make_project(id: &str, path: &str) -> Project {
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
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: chrono::Utc::now().timestamp_millis(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_task(
        id: &str,
        project_id: &str,
        team_id: Option<&str>,
        isolation_type: &str,
        workdir: &str,
        branch_name: Option<&str>,
        pr_url: Option<&str>,
        created_at: i64,
    ) -> Task {
        Task {
            id: id.into(),
            project_id: project_id.into(),
            project_name: project_id.into(),
            title: format!("Task {}", id),
            prompt: "work".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: isolation_type.into(),
            workdir: workdir.into(),
            branch_name: branch_name.map(str::to_string),
            base_branch: Some("main".into()),
            pr_url: pr_url.map(str::to_string),
            merged_pr_head_sha: None,
            agy_conversation_id: Some("conv-1".into()),
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 5,
            diff_deletions: 1,
            team_id: team_id.map(str::to_string),
            member_name: id.into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: created_at,
            created_at,
            updated_at: created_at,
        }
    }

    #[test]
    fn test_discover_and_backfill_github_pr_on_pushed_branch_and_emits_task_updated() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("gh-backfill", "https://github.com/acme/repo.git");
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/manual-pr", "HEAD"],
        );
        let (db_dir, db) = open_temp_db("gh-backfill");
        db.upsert_project(&make_project("p1", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_task(&make_task(
            "t-manual",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/manual-pr"),
            None,
            now_ms,
        ))
        .unwrap();

        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let probe_calls = Cell::new(0usize);
        let now = Instant::now();

        let res = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-manual",
            &[],
            now,
            |_dir, branch, pr_ref| {
                probe_calls.set(probe_calls.get() + 1);
                assert_eq!(branch, Some("feat/manual-pr"));
                assert_eq!(pr_ref, None);
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/88".into()),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: Some("deadbeef".into()),
                })
            },
        )
        .unwrap()
        .expect("should discover PR");

        assert_eq!(probe_calls.get(), 1);
        assert_eq!(res.url, "https://github.com/acme/repo/pull/88");
        assert_eq!(res.state.as_deref(), Some("open"));
        assert_eq!(res.source, DiscoveredPrSource::GithubBranchProbe);

        let persisted = db.get_task("t-manual").unwrap().unwrap();
        assert_eq!(
            persisted.pr_url.as_deref(),
            Some("https://github.com/acme/repo/pull/88")
        );
        // VerificationReceipt invariant: backfilling pr_url must NOT create a verification receipt.
        assert!(db.get_latest_verification_receipt("t-manual").unwrap().is_none());

        let emitted = host.events_named("task-updated");
        assert_eq!(emitted.len(), 1);
        assert_eq!(
            emitted[0].get("prUrl").and_then(|v| v.as_str()),
            Some("https://github.com/acme/repo/pull/88")
        );

        // Idempotent: second call does not invoke prober again
        let second = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-manual",
            &[],
            now,
            |_, _, _| {
                probe_calls.set(probe_calls.get() + 1);
                unreachable!("must not probe when pr_url is already populated")
            },
        )
        .unwrap();
        assert!(second.is_none());
        assert_eq!(probe_calls.get(), 1);

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_discover_github_skips_unpushed_without_hint_and_rejects_unverified_prose_url() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("gh-unpushed", "git@github.com:acme/repo.git");
        let (db_dir, db) = open_temp_db("gh-unpushed");
        db.upsert_project(&make_project("p1", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_task(&make_task(
            "t-unpushed",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/not-pushed"),
            None,
            now_ms,
        ))
        .unwrap();

        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let probe_calls = Cell::new(0usize);
        let now = Instant::now();

        // 1. Neither pushed nor PR hint -> zero remote probes
        let res = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-unpushed",
            &["已完成重构并通过测试"],
            now,
            |_, _, _| {
                probe_calls.set(probe_calls.get() + 1);
                unreachable!("must not probe unpushed branch without PR hint")
            },
        )
        .unwrap();
        assert!(res.is_none());
        assert_eq!(probe_calls.get(), 0);

        // 2. Prose references an unrelated PR URL + `gh pr create`, but authoritative probe finds
        //    no PR for this branch -> MUST fail closed and NOT write the prose URL!
        let res = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-unpushed",
            &["参考历史 PR https://github.com/acme/repo/pull/12，尝试 gh pr create 失败"],
            now,
            |_, _, _| {
                probe_calls.set(probe_calls.get() + 1);
                Err(RemotePrLookupError::Other(
                    "no pull requests found for branch".into(),
                ))
            },
        )
        .unwrap();
        assert!(res.is_none());
        assert_eq!(probe_calls.get(), 1);
        assert!(db.get_task("t-unpushed").unwrap().unwrap().pr_url.is_none());

        // 3. Authoritative probe succeeds with PR #99 -> persists #99 (NOT #12 from prose)
        let res = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-unpushed",
            &["参考 https://github.com/acme/repo/pull/12，执行了 gh pr create"],
            now,
            |_, _, _| {
                probe_calls.set(probe_calls.get() + 1);
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/99".into()),
                    state: "merged".into(),
                    merged_at: Some("2026-12-31T01:00:00Z".into()),
                    head_ref_oid: Some("cafebabe".into()),
                })
            },
        )
        .unwrap()
        .expect("should persist authoritative PR #99");
        assert_eq!(res.url, "https://github.com/acme/repo/pull/99");
        assert!(res.is_merged);
        let persisted = db.get_task("t-unpushed").unwrap().unwrap();
        assert_eq!(
            persisted.pr_url.as_deref(),
            Some("https://github.com/acme/repo/pull/99")
        );
        assert_eq!(persisted.merged_pr_head_sha.as_deref(), Some("cafebabe"));

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_discover_shared_team_member_backfills_workspace_owner_and_emits_teams_updated() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("team-shared", "https://github.com/acme/repo.git");
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/team-branch", "HEAD"],
        );
        let (db_dir, db) = open_temp_db("team-shared");
        db.upsert_project(&make_project("p1", &repo_str)).unwrap();

        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_team(&Team {
            id: "team-1".into(),
            title: "Team".into(),
            goal: "Ship PR".into(),
            status: TeamStatus::Active.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now_ms,
            updated_at: now_ms,
        })
        .unwrap();

        db.insert_task(&make_task(
            "owner-task",
            "p1",
            Some("team-1"),
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/team-branch"),
            None,
            now_ms,
        ))
        .unwrap();
        db.insert_task(&make_task(
            "shared-peer",
            "p1",
            Some("team-1"),
            ISOLATION_SHARED,
            &repo_str,
            Some("feat/team-branch"),
            None,
            now_ms + 1,
        ))
        .unwrap();

        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let res = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "shared-peer",
            &["gh pr create"],
            Instant::now(),
            |_, branch, _| {
                assert_eq!(branch, Some("feat/team-branch"));
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/501".into()),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: None,
                })
            },
        )
        .unwrap()
        .expect("should backfill owner task");

        assert_eq!(res.owner_task_id, "owner-task");
        assert_eq!(
            db.get_task("owner-task").unwrap().unwrap().pr_url.as_deref(),
            Some("https://github.com/acme/repo/pull/501")
        );
        // Shared peer itself stays clean; UI reads owner.pr_url
        assert!(db.get_task("shared-peer").unwrap().unwrap().pr_url.is_none());
        assert_eq!(host.events_named("task-updated").len(), 1);
        assert_eq!(host.events_named("teams-updated").len(), 1);

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_discover_toctou_race_guard_skips_stale_overwrite() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("toctou", "https://github.com/acme/repo.git");
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/race", "HEAD"],
        );
        let (db_dir, db) = open_temp_db("toctou");
        db.upsert_project(&make_project("p1", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();

        // Case A: worktree cleaned concurrently while probe is in flight
        db.insert_task(&make_task(
            "t-cleaned",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/race"),
            None,
            now_ms,
        ))
        .unwrap();
        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let res_a = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-cleaned",
            &[],
            Instant::now(),
            |_, _, _| {
                db.update_task_workspace(
                    "t-cleaned",
                    ISOLATION_WORKTREE_CLEANED,
                    &repo_str,
                    Some("feat/race"),
                    Some("main"),
                )
                .unwrap();
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/70".into()),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: None,
                })
            },
        )
        .unwrap();
        assert!(res_a.is_none());
        assert!(db.get_task("t-cleaned").unwrap().unwrap().pr_url.is_none());

        // Case B: branch changed concurrently while probe is in flight
        db.insert_task(&make_task(
            "t-rebranched",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/race"),
            None,
            now_ms + 1,
        ))
        .unwrap();
        let res_b = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-rebranched",
            &[],
            Instant::now(),
            |_, _, _| {
                db.update_task_workspace(
                    "t-rebranched",
                    ISOLATION_WORKTREE,
                    &repo_str,
                    Some("feat/rebuilt-branch"),
                    Some("main"),
                )
                .unwrap();
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/71".into()),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: None,
                })
            },
        )
        .unwrap();
        assert!(res_b.is_none());
        assert!(db
            .get_task("t-rebranched")
            .unwrap()
            .unwrap()
            .pr_url
            .is_none());

        // Case C: another path wrote `pr_url` concurrently while probe is in flight
        db.insert_task(&make_task(
            "t-concurrent-pr",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/race"),
            None,
            now_ms + 2,
        ))
        .unwrap();
        let res_c = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-concurrent-pr",
            &[],
            Instant::now(),
            |_, _, _| {
                db.update_task_pr_url(
                    "t-concurrent-pr",
                    Some("https://github.com/acme/repo/pull/100"),
                )
                .unwrap();
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/72".into()),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: None,
                })
            },
        )
        .unwrap();
        assert!(res_c.is_none());
        assert_eq!(
            db.get_task("t-concurrent-pr")
                .unwrap()
                .unwrap()
                .pr_url
                .as_deref(),
            Some("https://github.com/acme/repo/pull/100")
        );
        assert!(host.events_named("task-updated").is_empty());

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_discover_respects_per_host_auth_and_global_rate_limit_backoff() {
        let (repo_gh, repo_gh_str) =
            init_repo_with_origin("backoff-gh", "https://github.com/acme/repo.git");
        run_git(
            &repo_gh_str,
            &["update-ref", "refs/remotes/origin/feat/auth", "HEAD"],
        );
        let (repo_ghe, repo_ghe_str) =
            init_repo_with_origin("backoff-ghe", "https://github.corp.local/acme/repo.git");
        run_git(
            &repo_ghe_str,
            &["update-ref", "refs/remotes/origin/feat/auth", "HEAD"],
        );
        let (db_dir, db) = open_temp_db("backoff");
        db.upsert_project(&make_project("p-gh", &repo_gh_str)).unwrap();
        db.upsert_project(&make_project("p-ghe", &repo_ghe_str))
            .unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_task(&make_task(
            "t-gh",
            "p-gh",
            None,
            ISOLATION_WORKTREE,
            &repo_gh_str,
            Some("feat/auth"),
            None,
            now_ms,
        ))
        .unwrap();
        db.insert_task(&make_task(
            "t-ghe",
            "p-ghe",
            None,
            ISOLATION_WORKTREE,
            &repo_ghe_str,
            Some("feat/auth"),
            None,
            now_ms + 1,
        ))
        .unwrap();

        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let t0 = Instant::now();
        let calls = Cell::new(0usize);

        // 1. NotAuthenticated on github.com -> puts ONLY github.com into auth backoff
        assert!(discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-gh",
            &[],
            t0,
            |_, _, _| {
                calls.set(calls.get() + 1);
                Err(RemotePrLookupError::NotAuthenticated)
            },
        )
        .unwrap()
        .is_none());
        assert_eq!(calls.get(), 1);

        // Second call within auth backoff window skips prober
        assert!(discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-gh",
            &[],
            t0 + Duration::from_secs(60),
            |_, _, _| {
                calls.set(calls.get() + 1);
                unreachable!("github.com must be in auth backoff")
            },
        )
        .unwrap()
        .is_none());
        assert_eq!(calls.get(), 1);

        // Different host (github.corp.local) is NOT blocked by github.com auth backoff,
        // and returning RateLimited applies global backoff across all hosts.
        assert!(discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-ghe",
            &[],
            t0 + Duration::from_secs(60),
            |_, _, _| {
                calls.set(calls.get() + 1);
                Err(RemotePrLookupError::RateLimited)
            },
        )
        .unwrap()
        .is_none());
        assert_eq!(calls.get(), 2);

        // Global rate-limit backoff blocks subsequent probes on github.corp.local too
        assert!(discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-ghe",
            &[],
            t0 + Duration::from_secs(120),
            |_, _, _| {
                calls.set(calls.get() + 1);
                unreachable!("global rate limit backoff must skip probe")
            },
        )
        .unwrap()
        .is_none());
        assert_eq!(calls.get(), 2);

        let _ = std::fs::remove_dir_all(&repo_gh);
        let _ = std::fs::remove_dir_all(&repo_ghe);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_discover_gitlab_same_origin_fallback_requires_pushed_branch() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("gitlab-fb", "git@gitlab.com:org/sub/service.git");
        let (db_dir, db) = open_temp_db("gitlab-fb");
        db.upsert_project(&make_project("p-gl", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_task(&make_task(
            "t-gl",
            "p-gl",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/gl-mr"),
            None,
            now_ms,
        ))
        .unwrap();

        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let now = Instant::now();

        // 1. Unpushed branch -> MUST NOT backfill even if MR URL is in response
        let unpushed = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-gl",
            &["已创建 MR：https://gitlab.com/org/sub/service/-/merge_requests/42"],
            now,
            |_, _, _| unreachable!("GitLab must not invoke gh prober"),
        )
        .unwrap();
        assert!(unpushed.is_none());

        // 2. Push branch locally (`refs/remotes/origin/feat/gl-mr`)
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/gl-mr", "HEAD"],
        );

        // Cross-repo MR URL still rejected
        let cross_repo = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-gl",
            &["参考 https://gitlab.com/other/service/-/merge_requests/99"],
            now,
            |_, _, _| unreachable!("GitLab must not invoke gh prober"),
        )
        .unwrap();
        assert!(cross_repo.is_none());

        // Same-origin MR URL succeeds and canonicalizes
        let matched = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-gl",
            &["已创建 MR：https://gitlab.com/org/sub/service/-/merge_requests/42/diffs，请审阅。"],
            now,
            |_, _, _| unreachable!("GitLab must not invoke gh prober"),
        )
        .unwrap()
        .expect("should backfill same-origin GitLab MR");
        assert_eq!(
            matched.url,
            "https://gitlab.com/org/sub/service/-/merge_requests/42"
        );
        assert_eq!(matched.source, DiscoveredPrSource::SameOriginTextFallback);
        assert_eq!(
            db.get_task("t-gl").unwrap().unwrap().pr_url.as_deref(),
            Some("https://gitlab.com/org/sub/service/-/merge_requests/42")
        );

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_collect_current_turn_hint_texts_respects_turn_boundaries() {
        let (db_dir, db) = open_temp_db("turn-hints");
        db.upsert_project(&make_project("p1", "/tmp/p1")).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_task(&make_task(
            "t-hints",
            "p1",
            None,
            ISOLATION_WORKTREE,
            "/tmp/p1",
            Some("feat/hints"),
            None,
            now_ms,
        ))
        .unwrap();

        // Turn 1 (old) — intentionally omit a `done` event before `team_handoff` so the test
        // proves `team_handoff` itself acts as a hard turn boundary.
        db.append_task_event("t-hints", "user", None, None, "turn 1 prompt")
            .unwrap();
        db.append_task_event(
            "t-hints",
            "step",
            Some(1),
            Some("tool"),
            "old step https://gitlab.com/org/repo/-/merge_requests/1",
        )
        .unwrap();

        // Turn 2 (team handoff boundary — must isolate from Turn 1 and from Turn 3)
        db.append_task_event("t-hints", "team_handoff", None, None, "handoff prompt")
            .unwrap();
        db.append_task_event(
            "t-hints",
            "step",
            Some(2),
            Some("tool"),
            "current step gh pr create",
        )
        .unwrap();
        let settled_ev = db
            .append_task_event("t-hints", TaskStatus::Done.as_str(), None, None, "turn 2 done")
            .unwrap();

        // Simulate queued follow-up / next team handoff arriving immediately after settlement
        db.append_task_event("t-hints", "user", None, None, "follow-up prompt")
            .unwrap();
        db.append_task_event("t-hints", "team_handoff", None, None, "next handoff")
            .unwrap();
        db.append_task_event("t-hints", "step", Some(3), Some("tool"), "next turn step")
            .unwrap();

        let hints = collect_current_turn_hint_texts(
            &db,
            "t-hints",
            "final reply",
            Some(settled_ev.id),
        );
        assert_eq!(hints, vec!["current step gh pr create", "final reply"]);

        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_discover_skips_branch_equal_base_and_rejects_non_canonical_github_url() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("gh-guard", "https://github.com/acme/repo.git");
        run_git(&repo_str, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/non-canon", "HEAD"],
        );
        let (db_dir, db) = open_temp_db("gh-guard");
        db.upsert_project(&make_project("p1", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();

        // 1. branch_name == base_branch ("main") -> must NOT probe
        db.insert_task(&make_task(
            "t-same-base",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("main"),
            None,
            now_ms,
        ))
        .unwrap();
        let host = RecordingHost::new();
        let backoff = RemotePrBackoffState::new();
        let res = discover_and_backfill_task_pr_url_with_prober(
            &db,
            &host,
            &backoff,
            "t-same-base",
            &["gh pr create"],
            Instant::now(),
            |_, _, _| unreachable!("must not probe when branch == base_branch"),
        )
        .unwrap();
        assert!(res.is_none());

        // 2. Non-canonical GitHub URL (e.g. compare or issues URL) returned by prober -> rejected
        db.insert_task(&make_task(
            "t-non-canon",
            "p1",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/non-canon"),
            None,
            now_ms + 1,
        ))
        .unwrap();
        for bad_url in [
            "https://github.com/acme/repo/compare/main...feat/non-canon",
            "https://github.com/acme/repo/issues/12",
        ] {
            let res = discover_and_backfill_task_pr_url_with_prober(
                &db,
                &host,
                &backoff,
                "t-non-canon",
                &[],
                Instant::now(),
                |_, _, _| {
                    Ok(RemotePrInfo {
                        url: Some(bad_url.into()),
                        state: "open".into(),
                        merged_at: None,
                        head_ref_oid: None,
                    })
                },
            )
            .unwrap();
            assert!(res.is_none(), "must reject non-canonical URL {:?}", bad_url);
        }
        assert!(db.get_task("t-non-canon").unwrap().unwrap().pr_url.is_none());

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[tokio::test]
    async fn test_git_service_get_task_git_context_backfills_pr_url_and_sets_pr_state() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("git-ctx", "https://github.com/acme/repo.git");
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/ctx-pr", "HEAD"],
        );
        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-pr-disc-orch-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let host = Arc::new(RecordingHost::new());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );
        db.upsert_project(&make_project("p-ctx", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        db.insert_task(&make_task(
            "t-ctx",
            "p-ctx",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/ctx-pr"),
            None,
            now_ms,
        ))
        .unwrap();

        let probe_calls = Cell::new(0usize);
        let ctx = orch
            .git_service
            .get_task_git_context_with_prober("t-ctx", Instant::now(), |_, branch, _| {
                probe_calls.set(probe_calls.get() + 1);
                assert_eq!(branch, Some("feat/ctx-pr"));
                Ok(RemotePrInfo {
                    url: Some("https://github.com/acme/repo/pull/321".into()),
                    state: "open".into(),
                    merged_at: None,
                    head_ref_oid: None,
                })
            })
            .unwrap();

        assert_eq!(probe_calls.get(), 1);
        assert_eq!(ctx.pr_state.as_deref(), Some("open"));
        assert_eq!(
            db.get_task("t-ctx").unwrap().unwrap().pr_url.as_deref(),
            Some("https://github.com/acme/repo/pull/321")
        );
        assert_eq!(host.events_named("task-updated").len(), 1);

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_worker_done_triggers_post_turn_pr_backfill_and_emits_task_updated() {
        let (repo_dir, repo_str) =
            init_repo_with_origin("worker-done-mr", "git@gitlab.com:acme/demo.git");
        run_git(
            &repo_str,
            &["checkout", "-b", "feat/worker-mr"],
        );
        run_git(
            &repo_str,
            &["update-ref", "refs/remotes/origin/feat/worker-mr", "HEAD"],
        );
        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-worker-done-pr-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let host = Arc::new(RecordingHost::new());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::clone(&host) as Arc<dyn HostBridge>,
            tokio::runtime::Handle::current(),
        );
        db.upsert_project(&make_project("p-wd", &repo_str)).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut running = make_task(
            "t-wd",
            "p-wd",
            None,
            ISOLATION_WORKTREE,
            &repo_str,
            Some("feat/worker-mr"),
            None,
            now_ms,
        );
        running.status = TaskStatus::Running.as_str().into();
        db.insert_task(&running).unwrap();

        let (cancel_tx, _cancel_rx) = tokio::sync::oneshot::channel();
        let run_id = orch.workers.start_new_run("t-wd".into(), cancel_tx);

        orch.worker_event_tx
            .send(crate::worker::WorkerEvent::Done {
                task_id: "t-wd".into(),
                run_id,
                response: "已完成并手动创建 MR：https://gitlab.com/acme/demo/-/merge_requests/77，请审核。".into(),
                total_tokens: Some(42),
                denied_actions: vec![],
            })
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut backfilled_url = None;
        while Instant::now() < deadline {
            if let Some(t) = db.get_task("t-wd").unwrap() {
                if t.pr_url.is_some() {
                    backfilled_url = t.pr_url;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert_eq!(
            backfilled_url.as_deref(),
            Some("https://gitlab.com/acme/demo/-/merge_requests/77")
        );
        let emitted = host.events_named("task-updated");
        assert!(
            emitted.iter().any(|p| {
                p.get("id").and_then(|v| v.as_str()) == Some("t-wd")
                    && p.get("prUrl").and_then(|v| v.as_str())
                        == Some("https://gitlab.com/acme/demo/-/merge_requests/77")
            }),
            "expected task-updated event with backfilled prUrl, got: {:?}",
            emitted
        );

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_file(&db_path);
    }
}
