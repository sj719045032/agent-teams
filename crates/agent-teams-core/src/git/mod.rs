//! Git repository helpers, worktree lifecycle management, diffs, remote auth, and PR flows.

mod cache;
mod diff;
mod naming;
mod pr;
mod remote;
mod worktree;

pub use cache::{
    build_worktree_build_env, caches_root_for_worktrees_root, cleanup_project_build_cache,
    cleanup_worktree_shared_links, default_caches_root, detect_rust_cargo_project,
    is_isolated_worktree_dir, prepare_worktree_shared_caches, project_cache_dir,
    project_cache_key, project_cargo_target_dir, scan_and_gc_orphan_build_caches,
    BuildCacheGcReport, BuildCacheSkipReason, DepLinkStrategy, SharedDepLink, SkippedBuildCache,
    SkippedDepLink, WorktreeCacheReport,
};
pub use diff::{
    get_diff, get_diff_since_baseline, has_valid_merge_base, is_feature_branch_locally_merged,
    is_worktree_branch_locally_merged, truncate_utf8_safely, TaskDiffOutcome,
};
pub use naming::{build_feature_branch_name, build_workspace_subdir_name, infer_branch_prefix};
pub use pr::{
    collect_pr_branch_snapshot, execute_pr_push_and_create,
    execute_pr_push_and_create_with_existing, execute_worktree_branch_update_push,
    prepare_worktree_branch_update, prepare_worktree_for_pr, push_branch_and_create_pr,
    push_worktree_branch_update, PrBranchCommit, PrBranchSnapshot, PrChangedFileStat,
    PreparedPrPush, PreparedWorktreeUpdate,
};
pub use remote::{
    build_web_pr_url, execute_current_branch_push, extract_github_actions_run_id,
    extract_same_origin_pr_url_from_text, fetch_github_run_failed_log, format_ci_failure_summary,
    get_origin_remote_url, has_remote_tracking_branch, inspect_git_context, inspect_github_pr_info,
    is_existing_pr_or_mr_url, is_valid_pr_url, parse_gh_pr_checks_json, parse_git_remote,
    parse_github_pr_url,
    parse_github_prs_batch_graphql_json, prepare_current_branch_push, probe_github_pr_checks,
    probe_github_pr_info, probe_github_prs_batch, push_current_branch, strip_ansi_escape_codes,
    text_hints_pr_creation, GitHostKind, ParsedGitRemote, PreparedBranchPush, RemotePrLookupError,
};
pub use worktree::{
    checkout_existing_branch, checkout_main_branch_workspace, cleanup_main_branch_workspace,
    cleanup_worktree, create_worktree_dir, evaluate_workspace_cleanup_safety,
    evaluate_workspace_cleanup_safety_with_pr, evaluate_worktree_cleanup_safety,
    evaluate_worktree_cleanup_safety_with_pr, is_commit_ancestor,
    is_main_branch_workspace_safe_to_clean_local, is_workspace_safe_to_clean_local,
    is_worktree_safe_to_clean_local, merge_main_branch_workspace, merge_worktree,
    normalize_workdir_key, plan_unified_workdir_in_root, plan_workdir_with_prompt,
    plan_workdir_with_prompt_in_root, prepare_workdir, prepare_workdir_in_root,
    prepare_workdir_with_prompt, prune_worktrees, recreate_worktree_from_base_in_root,
    repair_missing_worktree, run_worktree_init_script, run_worktree_init_script_with_env,
    task_shares_cleanup_job_workspace, tasks_share_workspace, worktree_has_unmerged_changes,
    PreparedWorkdir, WorkdirPlan, WorktreeRepairOutcome,
};

use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(super) const LOCAL_GIT_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const GH_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const GH_CLI_TIMEOUT: Duration = Duration::from_secs(45);
pub(super) const GIT_PUSH_TIMEOUT: Duration = Duration::from_secs(120);

/// Executes a child command with bounded wall-clock timeout and concurrent stdout/stderr draining
/// so stuck network/credential prompts can never hang a thread or deadlock pipe buffers.
pub(crate) fn run_cmd_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    label: &str,
) -> std::io::Result<std::process::Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn()?;
    let pid = child.id();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout_pipe {
            let _ = out.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut err) = stderr_pipe {
            let _ = err.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(st) => break st,
            None => {
                if Instant::now() >= deadline {
                    crate::worker::kill_process_group(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("{} 执行超时（超过 {} 秒）", label, timeout.as_secs()),
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

pub(super) fn git_cmd(dir: &str, args: &[&str]) -> Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("PATH", crate::shell_env::enriched_path_env_nonblocking())
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = run_cmd_with_timeout(cmd, LOCAL_GIT_TIMEOUT, &format!("git {:?}", args))
        .with_context(|| format!("Failed to execute git {:?} in {}", args, dir))?;
    Ok(out)
}

pub fn is_git_repo(path: &str) -> bool {
    git_cmd(path, &["rev-parse", "--is-inside-work-tree"])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn branch_exists(project_path: &str, branch_name: &str) -> bool {
    let trimmed = branch_name.trim();
    if trimmed.is_empty() || !is_git_repo(project_path) {
        return false;
    }
    let ref_name = format!("refs/heads/{}", trimmed);
    git_cmd(project_path, &["rev-parse", "--verify", &ref_name])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn current_branch(path: &str) -> Option<String> {
    let out = git_cmd(path, &["rev-parse", "--abbrev-ref", "HEAD"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() || s == "HEAD" {
        None
    } else {
        Some(s)
    }
}

pub fn is_dirty(path: &str) -> bool {
    git_cmd(path, &["status", "--porcelain"])
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

/// Returns the full 40-character `HEAD` commit SHA for a git working directory.
pub fn head_commit_sha(workdir: &Path) -> Result<String, String> {
    if !workdir.exists() {
        return Err(format!("工作目录不存在: {}", workdir.display()));
    }
    let dir = workdir.to_string_lossy();
    let out = git_cmd(&dir, &["rev-parse", "HEAD"])
        .map_err(|e| format!("获取 HEAD commit SHA 失败: {}", e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "获取 HEAD commit SHA 失败: {}",
            if stderr.is_empty() {
                format!("exit {:?}", out.status.code())
            } else {
                stderr
            }
        ));
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() {
        return Err("获取到的 HEAD commit SHA 为空".to_string());
    }
    Ok(sha)
}

/// Computes a deterministic Git tree hash representing the exact on-disk working tree state
/// (HEAD + staged + unstaged + untracked non-ignored files) WITHOUT mutating the worktree's
/// real `.git/index`, working files, or stash stack.
pub fn compute_worktree_tree_hash(workdir: &Path) -> Result<String, String> {
    if !workdir.exists() {
        return Err(format!("工作目录不存在: {}", workdir.display()));
    }
    let dir_str = workdir.to_string_lossy().to_string();
    if !is_git_repo(&dir_str) {
        return Err(format!("目标目录不是 Git 仓库: {}", workdir.display()));
    }
    let has_head = git_cmd(&dir_str, &["rev-parse", "--verify", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false);
    compute_worktree_tree_hash_inner(&dir_str, has_head)
}

fn compute_worktree_tree_hash_inner(dir_str: &str, has_head: bool) -> Result<String, String> {
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let tmp_dir = std::env::temp_dir().join(format!("baton-tree-hash-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("创建临时索引目录失败: {}", e))?;
    let _guard = TempDirGuard(tmp_dir.clone());
    // Intentionally leave `index` non-existent before git creates it (0-byte file causes git error).
    let tmp_index = tmp_dir.join("index");

    let run_with_tmp_index = |args: &[&str]| -> Result<std::process::Output, String> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(dir_str)
            .args(args)
            .env("PATH", crate::shell_env::enriched_path_env_nonblocking())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_INDEX_FILE", &tmp_index);
        run_cmd_with_timeout(cmd, LOCAL_GIT_TIMEOUT, &format!("git {:?}", args))
            .map_err(|e| format!("执行 git {:?} 失败: {}", args, e))
    };

    // Seed temporary index from HEAD if present so deletions and mode bits are tracked cleanly.
    if has_head {
        let read_out = run_with_tmp_index(&["read-tree", "HEAD"])?;
        if !read_out.status.success() {
            let stderr = String::from_utf8_lossy(&read_out.stderr).trim().to_string();
            return Err(format!("初始化临时索引失败 (read-tree HEAD): {}", stderr));
        }
    }

    // Stage all current working tree files (modified, deleted, untracked non-ignored) into temp index.
    let add_out = run_with_tmp_index(&["add", "-A"])?;
    if !add_out.status.success() {
        let stderr = String::from_utf8_lossy(&add_out.stderr).trim().to_string();
        return Err(format!("快照工作区文件失败 (git add -A): {}", stderr));
    }

    // Materialize deterministic tree object hash from temp index.
    let tree_out = run_with_tmp_index(&["write-tree"])?;
    if !tree_out.status.success() {
        let stderr = String::from_utf8_lossy(&tree_out.stderr).trim().to_string();
        return Err(format!("计算工作区树哈希失败 (git write-tree): {}", stderr));
    }

    let hash = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();
    if hash.is_empty() {
        return Err("计算得到的工作区树哈希为空".to_string());
    }
    Ok(hash)
}

/// Non-mutating snapshot of a Git workspace's exact state (`HEAD` commit SHA + full
/// working-tree hash covering staged, unstaged, and untracked non-ignored files)
/// captured when a task starts running so post-task diffing and verification gating
/// distinguish changes authored by the task from pre-existing external dirty files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBaseline {
    /// 40-character `HEAD` commit SHA, or empty string for an unborn repository with no commits.
    pub head_commit_sha: String,
    /// 40-character Git tree hash from [`compute_worktree_tree_hash`].
    pub worktree_tree_hash: String,
}

/// Captures a non-mutating [`WorkspaceBaseline`] for `workdir` in a single pass
/// (without duplicating `is_git_repo` / `rev-parse HEAD` subprocesses).
pub fn snapshot_workspace_baseline(workdir: &Path) -> Result<WorkspaceBaseline, String> {
    if !workdir.exists() {
        return Err(format!("工作目录不存在: {}", workdir.display()));
    }
    let dir_str = workdir.to_string_lossy().to_string();
    if !is_git_repo(&dir_str) {
        return Err(format!("目标目录不是 Git 仓库: {}", workdir.display()));
    }
    // Single `rev-parse HEAD` determines both `head_commit_sha` and `has_head` (unborn repo -> "").
    let head_commit_sha = head_commit_sha(workdir).unwrap_or_default();
    let has_head = !head_commit_sha.is_empty();
    let worktree_tree_hash = compute_worktree_tree_hash_inner(&dir_str, has_head)?;
    Ok(WorkspaceBaseline {
        head_commit_sha,
        worktree_tree_hash,
    })
}

/// Compares `workdir`'s live state against `baseline`.
///
/// Fast-path avoids spawning `git read-tree + git add -A + git write-tree` in the common cases:
/// 1. `git rev-parse HEAD` differs from `baseline.head_commit_sha` -> immediately `Some(true)`.
/// 2. `git status --porcelain` is empty -> compares `git rev-parse HEAD^{tree}` against
///    `baseline.worktree_tree_hash` in ~1ms (zero temp index / zero working-tree staging).
/// 3. Only when `HEAD` matches AND the working tree is currently dirty does it fall back to
///    `compute_worktree_tree_hash_inner` to verify exact byte-level equivalence.
///
/// Returns `None` when the workspace state cannot be inspected (Fail-Closed fallback).
pub fn workspace_changed_since_baseline(
    workdir: &Path,
    baseline: &WorkspaceBaseline,
) -> Option<bool> {
    if !workdir.exists() {
        return None;
    }
    let dir_str = workdir.to_string_lossy();

    // Step 1: Fast HEAD commit SHA check (1ms).
    let head_out = git_cmd(&dir_str, &["rev-parse", "HEAD"]).ok()?;
    let current_head = if head_out.status.success() {
        String::from_utf8_lossy(&head_out.stdout).trim().to_string()
    } else {
        if !is_git_repo(&dir_str) {
            return None;
        }
        String::new()
    };

    if current_head != baseline.head_commit_sha {
        return Some(true);
    }

    // Step 2: Check cleanliness via `git status --porcelain` (1ms).
    let status_out = git_cmd(&dir_str, &["status", "--porcelain"]).ok()?;
    if !status_out.status.success() {
        return None;
    }
    let is_clean = String::from_utf8_lossy(&status_out.stdout).trim().is_empty();
    let has_head = !current_head.is_empty();

    if is_clean && has_head {
        let tree_out = git_cmd(&dir_str, &["rev-parse", "HEAD^{tree}"]).ok()?;
        if tree_out.status.success() {
            let tree_hash = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();
            if !tree_hash.is_empty() {
                return Some(tree_hash != baseline.worktree_tree_hash);
            }
        }
    }

    // Step 3: HEAD matches baseline and working tree is dirty -> exact non-mutating tree hash compare.
    let current_tree = compute_worktree_tree_hash_inner(&dir_str, has_head).ok()?;
    Some(current_tree != baseline.worktree_tree_hash)
}

/// Resolves the common `.git` directory for a standard repository or linked worktree
/// purely via filesystem inspection (zero subprocesses).
fn resolve_common_git_dir_fast(project_path: &Path) -> Option<PathBuf> {
    let dot_git = project_path.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if !dot_git.is_file() {
        return None;
    }
    let content = std::fs::read_to_string(&dot_git).ok()?;
    let raw_dir = content
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let git_dir = if Path::new(raw_dir).is_absolute() {
        PathBuf::from(raw_dir)
    } else {
        project_path.join(raw_dir)
    };
    let commondir_file = git_dir.join("commondir");
    if commondir_file.is_file() {
        if let Ok(rel) = std::fs::read_to_string(&commondir_file) {
            let trimmed = rel.trim();
            if !trimmed.is_empty() {
                let common = if Path::new(trimmed).is_absolute() {
                    PathBuf::from(trimmed)
                } else {
                    git_dir.join(trimmed)
                };
                return Some(common);
            }
        }
    }
    Some(git_dir)
}

fn read_ref_from_common_dir(common_dir: &Path, full_ref: &str, depth: u8) -> Option<String> {
    if depth > 4 {
        return None;
    }
    let loose_path = common_dir.join(full_ref);
    if loose_path.is_file() {
        if let Ok(content) = std::fs::read_to_string(&loose_path) {
            let trimmed = content.trim();
            if let Some(target) = trimmed.strip_prefix("ref:") {
                let next_ref = target.trim();
                if !next_ref.is_empty() && !next_ref.contains("..") {
                    return read_ref_from_common_dir(common_dir, next_ref, depth + 1);
                }
            } else if trimmed.len() >= 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(trimmed.to_string());
            }
        }
    }

    let packed_path = common_dir.join("packed-refs");
    if packed_path.is_file() {
        if let Ok(content) = std::fs::read_to_string(&packed_path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
                    continue;
                }
                let mut parts = trimmed.split_whitespace();
                let (Some(sha), Some(ref_name)) = (parts.next(), parts.next()) else {
                    continue;
                };
                if ref_name == full_ref
                    && sha.len() >= 40
                    && sha.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Some(sha.to_string());
                }
            }
        }
    }

    None
}

/// Zero-subprocess local branch tip SHA reader (<0.1ms).
/// Reads `.git/refs/heads/<branch>` first and falls back to `.git/packed-refs`.
pub fn read_local_branch_head_fast(project_path: &Path, branch: &str) -> Option<String> {
    let br = branch.trim();
    if br.is_empty()
        || br.starts_with('-')
        || br.starts_with('/')
        || br.contains("..")
        || br.chars().any(char::is_control)
    {
        return None;
    }
    let common_dir = resolve_common_git_dir_fast(project_path)?;
    let full_ref = format!("refs/heads/{}", br);
    read_ref_from_common_dir(&common_dir, &full_ref, 0)
}

/// Executes a single `git branch --merged <base_branch> --format=%(refname:short) %(objectname)`
/// command to return all local branches already merged into `base_branch` with their tip SHAs.
pub fn list_merged_local_branches(
    project_path: &str,
    base_branch: &str,
) -> Result<HashMap<String, String>> {
    let base = base_branch.trim();
    if base.is_empty() || base.starts_with('-') {
        return Err(anyhow!("无效的基线分支名: {:?}", base_branch));
    }
    let out = git_cmd(
        project_path,
        &[
            "branch",
            "--merged",
            base,
            "--format=%(refname:short) %(objectname)",
        ],
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("查询已合并本地分支失败: {}", stderr));
    }
    let mut map = HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(name), Some(sha)) = (parts.next(), parts.next()) {
            if !name.is_empty() && !sha.is_empty() {
                map.insert(name.to_string(), sha.to_string());
            }
        }
    }
    Ok(map)
}

/// Detects the repository's true baseline branch for occupancy-based main-directory allocation
/// (Fail-Closed: never mistakes a user's checked-out feature branch for the repo baseline):
/// 1. `refs/remotes/origin/HEAD` (when the corresponding local branch exists)
/// 2. Well-known local baseline branch names (`main`, `master`, `develop`, `trunk`)
/// 3. If the repository has exactly one local branch and it is not an auto-generated feature branch
///    (`feat/...`, `fix/...`, etc.), returns that sole branch.
/// 4. Otherwise returns `None` (caller backs off to an isolated worktree).
pub fn detect_baseline_branch(repo_dir: &str) -> Option<String> {
    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return None;
    }
    if let Ok(out) = git_cmd(repo_dir, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stripped = raw.strip_prefix("origin/").unwrap_or(&raw).trim();
            if !stripped.is_empty() && stripped != "HEAD" && branch_exists(repo_dir, stripped) {
                return Some(stripped.to_string());
            }
        }
    }
    for candidate in ["main", "master", "develop", "trunk"] {
        if branch_exists(repo_dir, candidate) {
            return Some(candidate.to_string());
        }
    }
    if let Ok(out) = git_cmd(repo_dir, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]) {
        if out.status.success() {
            let branches: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if branches.len() == 1 && !naming::is_auto_feature_branch(&branches[0]) {
                return Some(branches[0].clone());
            }
        }
    }
    None
}

/// Detects the repository's real default base branch without hardcoded `"main"` assumptions:
/// 1. `git symbolic-ref --short refs/remotes/origin/HEAD` (stripping `origin/`)
/// 2. Currently checked-out branch (`current_branch`)
/// 3. Existing local `main`, then local `master`
/// 4. Fallback `"main"`
pub fn detect_default_base_branch(repo_dir: &str) -> String {
    if Path::new(repo_dir).exists() && is_git_repo(repo_dir) {
        if let Ok(out) = git_cmd(repo_dir, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stripped = raw.strip_prefix("origin/").unwrap_or(&raw).trim();
                if !stripped.is_empty() && stripped != "HEAD" {
                    return stripped.to_string();
                }
            }
        }
        if let Some(cur) = current_branch(repo_dir) {
            if !cur.is_empty() {
                return cur;
            }
        }
        for candidate in ["main", "master"] {
            let ref_name = format!("refs/heads/{}", candidate);
            if git_cmd(repo_dir, &["rev-parse", "--verify", &ref_name])
                .map(|o| o.status.success())
                .unwrap_or(false)
            {
                return candidate.to_string();
            }
        }
    }
    "main".to_string()
}

#[cfg(test)]
pub(super) fn init_temp_repo(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{}-{}", prefix, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.to_string_lossy().to_string();
    assert!(git_cmd(&d, &["init", "-b", "main"]).unwrap().status.success());
    assert!(git_cmd(&d, &["config", "user.email", "test@local"]).unwrap().status.success());
    assert!(git_cmd(&d, &["config", "user.name", "Test"]).unwrap().status.success());
    std::fs::write(dir.join("hello.txt"), "line1\n").unwrap();
    assert!(git_cmd(&d, &["add", "-A"]).unwrap().status.success());
    assert!(git_cmd(&d, &["commit", "-m", "init"]).unwrap().status.success());
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn test_run_cmd_with_timeout_kills_hanging_process() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 10"]);
        let err = run_cmd_with_timeout(cmd, Duration::from_millis(120), "test-sleep").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
    }

    #[cfg(unix)]
    #[test]
    fn test_run_cmd_with_timeout_kills_process_group_including_grandchild() {
        let started = Instant::now();
        let mut cmd = Command::new("sh");
        // Grandchild inherits stdout/stderr pipes; killing only the parent shell would hang join()
        cmd.args(["-c", "sleep 30 & wait"]);
        let err =
            run_cmd_with_timeout(cmd, Duration::from_millis(150), "test-pgroup-sleep").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "process group kill must not hang waiting on grandchild pipe handles"
        );
    }

    #[test]
    fn test_head_commit_sha_and_compute_worktree_tree_hash_non_mutating() {
        let repo = init_temp_repo("agent-teams-tree-hash");
        let repo_str = repo.to_string_lossy().to_string();

        // Add a .gitignore rule so we can confirm ignored files do not alter tree hash
        fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", ".gitignore"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "add gitignore"]).unwrap().status.success());

        // 1. head_commit_sha returns exact 40-char hex SHA matching git rev-parse HEAD
        let sha = head_commit_sha(&repo).unwrap();
        assert_eq!(sha.len(), 40);
        assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));
        let expected_sha = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["rev-parse", "HEAD"]).unwrap().stdout,
        )
        .trim()
        .to_string();
        assert_eq!(sha, expected_sha);

        // Non-existent dir returns clean Err
        assert!(head_commit_sha(&repo.join("does-not-exist")).is_err());
        assert!(compute_worktree_tree_hash(&repo.join("does-not-exist")).is_err());

        // 2. Clean repo: deterministic tree hash across repeated calls
        let hash_clean_1 = compute_worktree_tree_hash(&repo).unwrap();
        let hash_clean_2 = compute_worktree_tree_hash(&repo).unwrap();
        assert_eq!(hash_clean_1.len(), 40);
        assert_eq!(hash_clean_1, hash_clean_2);
        assert!(!is_dirty(&repo_str));

        // 3. Ignored file does NOT change tree hash
        fs::write(repo.join("ignored.log"), "ephemeral build noise\n").unwrap();
        assert_eq!(compute_worktree_tree_hash(&repo).unwrap(), hash_clean_1);

        // 4. Editing a tracked file changes tree hash; restoring reverts to exact original hash
        let original_hello = fs::read_to_string(repo.join("hello.txt")).unwrap();
        fs::write(repo.join("hello.txt"), format!("{}edited\n", original_hello)).unwrap();
        let hash_edited = compute_worktree_tree_hash(&repo).unwrap();
        assert_ne!(hash_edited, hash_clean_1);
        fs::write(repo.join("hello.txt"), &original_hello).unwrap();
        assert_eq!(compute_worktree_tree_hash(&repo).unwrap(), hash_clean_1);

        // 5. Adding an untracked non-ignored file changes tree hash; removing restores it
        fs::write(repo.join("untracked.rs"), "fn main() {}\n").unwrap();
        let hash_untracked = compute_worktree_tree_hash(&repo).unwrap();
        assert_ne!(hash_untracked, hash_clean_1);

        // 6. Real .git/index and `git status --porcelain` MUST NOT be mutated even with
        //    simultaneous staged, unstaged, and untracked files!
        fs::write(repo.join("staged.txt"), "staged v1\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "staged.txt"]).unwrap().status.success());
        fs::write(repo.join("hello.txt"), format!("{}unstaged\n", original_hello)).unwrap();

        let status_before = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["status", "--porcelain"]).unwrap().stdout,
        )
        .to_string();
        let cached_before = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["diff", "--cached"]).unwrap().stdout,
        )
        .to_string();
        let stash_before = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["stash", "list"]).unwrap().stdout,
        )
        .to_string();

        let hash_mixed = compute_worktree_tree_hash(&repo).unwrap();
        assert_ne!(hash_mixed, hash_untracked);

        let status_after = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["status", "--porcelain"]).unwrap().stdout,
        )
        .to_string();
        let cached_after = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["diff", "--cached"]).unwrap().stdout,
        )
        .to_string();
        let stash_after = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["stash", "list"]).unwrap().stdout,
        )
        .to_string();

        assert_eq!(status_before, status_after, "git status must be completely untouched");
        assert_eq!(cached_before, cached_after, "real .git/index must be completely untouched");
        assert_eq!(stash_before, stash_after, "git stash list must be completely untouched");

        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_workspace_baseline_ignores_preexisting_dirty_and_detects_new_edits_or_commits() {
        let repo = init_temp_repo("agent-teams-baseline");
        let repo_str = repo.to_string_lossy().to_string();

        // Pre-existing external dirty changes (tracked edit + untracked file) BEFORE task starts
        fs::write(repo.join("hello.txt"), "line1\nexternal dirty edit\n").unwrap();
        fs::write(repo.join("external_wip.txt"), "user wip\n").unwrap();

        let baseline = snapshot_workspace_baseline(&repo).unwrap();
        assert_eq!(baseline.head_commit_sha.len(), 40);
        assert_eq!(baseline.worktree_tree_hash.len(), 40);

        // Unchanged relative to baseline: zero task diff despite dirty repo!
        assert_eq!(workspace_changed_since_baseline(&repo, &baseline), Some(false));
        let unchanged = get_diff_since_baseline(&repo_str, Some("main"), "direct", Some(&baseline))
            .unwrap();
        assert_eq!(unchanged.changed_since_baseline, Some(false));
        assert!(unchanged.diff.files.is_empty());
        assert_eq!(unchanged.diff.total_additions, 0);
        assert_eq!(unchanged.diff.total_deletions, 0);

        // Task edits a file -> detected as changed
        fs::write(repo.join("task_added.rs"), "pub fn added() {}\n").unwrap();
        assert_eq!(workspace_changed_since_baseline(&repo, &baseline), Some(true));
        let changed = get_diff_since_baseline(&repo_str, Some("main"), "direct", Some(&baseline))
            .unwrap();
        assert_eq!(changed.changed_since_baseline, Some(true));
        assert!(!changed.diff.files.is_empty());

        // Reverting task's file restores exact baseline match
        fs::remove_file(repo.join("task_added.rs")).unwrap();
        assert_eq!(workspace_changed_since_baseline(&repo, &baseline), Some(false));

        // Committing the pre-existing dirty files advances HEAD even though tree hash is identical
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "commit wip"])
            .unwrap()
            .status
            .success());
        assert_eq!(
            workspace_changed_since_baseline(&repo, &baseline),
            Some(true),
            "HEAD advancement must be detected as a workspace mutation even when tree hash matches"
        );

        // Clean baseline fast-path parity: clean repo matches clean baseline (`HEAD^{tree}` path)
        let clean_baseline = snapshot_workspace_baseline(&repo).unwrap();
        assert_eq!(
            workspace_changed_since_baseline(&repo, &clean_baseline),
            Some(false)
        );
        // Clean repo compared against earlier dirty baseline -> Some(true)
        assert_eq!(
            workspace_changed_since_baseline(&repo, &baseline),
            Some(true)
        );

        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_read_local_branch_head_fast_loose_and_packed_refs_and_list_merged() {
        let repo = init_temp_repo("agent-teams-ref-sentinel");
        let repo_str = repo.to_string_lossy().to_string();

        let expected_main = head_commit_sha(&repo).unwrap();
        // 1. Loose ref `.git/refs/heads/main`
        assert_eq!(
            read_local_branch_head_fast(&repo, "main").as_deref(),
            Some(expected_main.as_str())
        );
        assert_eq!(read_local_branch_head_fast(&repo, "../HEAD"), None);
        assert_eq!(read_local_branch_head_fast(&repo, "-main"), None);

        // Create two feature branches: merge one into main, leave the other unmerged.
        assert!(git_cmd(&repo_str, &["checkout", "-b", "feat/merged-fast"])
            .unwrap()
            .status
            .success());
        fs::write(repo.join("m1.txt"), "merged\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "feat: merged"])
            .unwrap()
            .status
            .success());
        let merged_sha = head_commit_sha(&repo).unwrap();

        assert!(git_cmd(&repo_str, &["checkout", "main"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["merge", "--no-ff", "feat/merged-fast", "-m", "merge"])
            .unwrap()
            .status
            .success());
        let new_main = head_commit_sha(&repo).unwrap();
        assert_ne!(new_main, expected_main);

        assert!(git_cmd(&repo_str, &["checkout", "-b", "feat/unmerged-fast"])
            .unwrap()
            .status
            .success());
        fs::write(repo.join("u1.txt"), "unmerged\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "feat: unmerged"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["checkout", "main"]).unwrap().status.success());

        // 2. Pack all refs so `.git/refs/heads/main` is removed and lives in `.git/packed-refs`
        assert!(git_cmd(&repo_str, &["pack-refs", "--all", "--prune"])
            .unwrap()
            .status
            .success());
        assert!(!repo.join(".git/refs/heads/main").exists());
        assert_eq!(
            read_local_branch_head_fast(&repo, "main").as_deref(),
            Some(new_main.as_str())
        );

        // 3. Single `list_merged_local_branches` returns merged branch + main, excluding unmerged
        let merged_map = list_merged_local_branches(&repo_str, "main").unwrap();
        assert_eq!(
            merged_map.get("feat/merged-fast").map(String::as_str),
            Some(merged_sha.as_str())
        );
        assert!(merged_map.contains_key("main"));
        assert!(!merged_map.contains_key("feat/unmerged-fast"));

        let _ = fs::remove_dir_all(&repo);
    }
}
