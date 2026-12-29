use crate::models::{
    data_dir, CreatePrResult, DiffFile, DiffResult, MergeResult, PushBranchResult, TaskGitContext,
};
use anyhow::{anyhow, Context, Result};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LOCAL_GIT_TIMEOUT: Duration = Duration::from_secs(30);
const GH_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const GH_CLI_TIMEOUT: Duration = Duration::from_secs(45);
const GIT_PUSH_TIMEOUT: Duration = Duration::from_secs(120);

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

fn git_cmd(dir: &str, args: &[&str]) -> Result<std::process::Output> {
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

/// Prunes stale git worktree administrative metadata in `project_path` (no-op if not a git repo).
pub fn prune_worktrees(project_path: &str) -> Result<()> {
    if !Path::new(project_path).exists() || !is_git_repo(project_path) {
        return Ok(());
    }
    let out = git_cmd(project_path, &["worktree", "prune"])?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("清理过期 Worktree 元数据失败: {}", stderr));
    }
    Ok(())
}

/// Outcome of validating or repairing an interrupted task's git worktree on startup recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeRepairOutcome {
    /// Existing worktree directory is present and a valid git working tree.
    Healthy,
    /// Missing/empty worktree was re-materialized onto its existing branch (preserving commits).
    ReattachedExistingBranch { branch: String },
    /// Missing/empty worktree was freshly created on its planned branch from `HEAD`.
    CreatedFreshBranch { branch: String },
}

/// Safely validates or repairs a `worktree`-isolated task directory after an unexpected restart.
///
/// Guarantees:
/// - Never deletes non-empty directories (prevents any risk of losing uncommitted user files).
/// - Runs `git worktree prune` before re-attaching so stale `.git/worktrees/*` records never block repair.
/// - Re-attaches an existing branch if present (preserving prior commits), otherwise creates the
///   planned branch from `HEAD` (handling crashes during async worktree materialization).
pub fn repair_missing_worktree(
    project_path: &str,
    workdir: &str,
    branch_name: Option<&str>,
    worktrees_root: &Path,
) -> Result<WorktreeRepairOutcome> {
    let wt_path = Path::new(workdir);
    if wt_path.is_dir() && wt_path.join(".git").exists() && is_git_repo(workdir) {
        return Ok(WorktreeRepairOutcome::Healthy);
    }

    if !Path::new(project_path).is_dir() || !is_git_repo(project_path) {
        return Err(anyhow!(
            "主仓库目录不存在或不是有效的 Git 仓库: {}",
            project_path
        ));
    }

    // Refuse to delete any non-empty corrupted directory so user files are never lost.
    if wt_path.exists() {
        let meta = std::fs::symlink_metadata(wt_path)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(anyhow!(
                "工作区路径不是有效目录（已保留现场以防数据损坏）: {}",
                workdir
            ));
        }
        let is_empty = std::fs::read_dir(wt_path)?.next().is_none();
        if !is_empty {
            return Err(anyhow!(
                "Worktree 目录缺少有效 .git 元数据且非空，已保留现场待人工核查: {}",
                workdir
            ));
        }
        // Only remove an empty broken placeholder directory if strictly contained inside worktrees_root.
        let root_canon = std::fs::canonicalize(worktrees_root).ok();
        let wt_canon = std::fs::canonicalize(wt_path).ok();
        let inside_root = match (root_canon, wt_canon) {
            (Some(root), Some(wt)) => wt.starts_with(&root) && wt != root,
            _ => false,
        };
        if !inside_root {
            return Err(anyhow!(
                "异常 Worktree 目录位于受管 worktrees 根目录之外，拒绝自动重建: {}",
                workdir
            ));
        }
        std::fs::remove_dir(wt_path)?;
    }

    let branch = branch_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("中断任务的 Worktree 缺少分支名，无法自动重建"))?;

    prune_worktrees(project_path)?;

    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if branch_exists(project_path, branch) {
        let out = git_cmd(project_path, &["worktree", "add", workdir, branch])?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(anyhow!(
                "按已有分支 {} 重挂 Worktree 失败: {}",
                branch,
                stderr
            ));
        }
        Ok(WorktreeRepairOutcome::ReattachedExistingBranch {
            branch: branch.to_string(),
        })
    } else {
        let out = git_cmd(project_path, &["worktree", "add", "-b", branch, workdir, "HEAD"])?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(anyhow!(
                "重建缺失 Worktree 分支 {} 失败: {}",
                branch,
                stderr
            ));
        }
        Ok(WorktreeRepairOutcome::CreatedFreshBranch {
            branch: branch.to_string(),
        })
    }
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
            .arg(&dir_str)
            .args(args)
            .env("PATH", crate::shell_env::enriched_path_env_nonblocking())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_INDEX_FILE", &tmp_index);
        run_cmd_with_timeout(cmd, LOCAL_GIT_TIMEOUT, &format!("git {:?}", args))
            .map_err(|e| format!("执行 git {:?} 失败: {}", args, e))
    };

    // Seed temporary index from HEAD if present so deletions and mode bits are tracked cleanly.
    let has_head = git_cmd(&dir_str, &["rev-parse", "--verify", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false);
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

fn match_explicit_conventional_prefix(text: &str) -> Option<&'static str> {
    let lower = text.trim_start().to_ascii_lowercase();
    for (prefix, canonical) in [
        ("feat", "feat"),
        ("fix", "fix"),
        ("docs", "docs"),
        ("doc", "docs"),
        ("refactor", "refactor"),
        ("test", "test"),
        ("chore", "chore"),
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.starts_with(':') || rest.starts_with('(') || rest.starts_with('/') {
                return Some(canonical);
            }
        }
    }
    None
}

fn strip_explicit_conventional_prefix(text: &str) -> &str {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["feat", "fix", "docs", "doc", "refactor", "test", "chore"] {
        if let Some(rest_lower) = lower.strip_prefix(prefix) {
            let prefix_len = prefix.len();
            if rest_lower.starts_with(':') {
                return trimmed[prefix_len + 1..].trim();
            }
            if rest_lower.starts_with('(') {
                if let Some(close_idx) = rest_lower.find("):") {
                    return trimmed[prefix_len + close_idx + 2..].trim();
                }
            }
            if rest_lower.starts_with('/') {
                return trimmed[prefix_len + 1..].trim();
            }
        }
    }
    trimmed
}

fn infer_prefix_from_text(text: &str) -> Option<&'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(explicit) = match_explicit_conventional_prefix(trimmed) {
        return Some(explicit);
    }

    let lower = trimmed.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let has_token = |candidates: &[&str]| tokens.iter().any(|t| candidates.contains(t));
    let has_cjk = |candidates: &[&str]| candidates.iter().any(|c| trimmed.contains(c));

    if has_token(&[
        "fix", "fixes", "fixed", "fixing", "hotfix", "bug", "bugs", "bugfix", "error", "errors",
        "crash", "crashes", "broken",
    ]) || has_cjk(&["修复", "报错", "崩溃", "缺陷", "故障", "修补"])
    {
        return Some("fix");
    }
    if has_token(&["readme", "doc", "docs", "documentation", "changelog"])
        || has_cjk(&["文档", "说明文档"])
    {
        return Some("docs");
    }
    if has_token(&[
        "refactor",
        "refactoring",
        "slim",
        "clean",
        "cleanup",
        "simplify",
        "optimize",
        "optimization",
    ]) || has_cjk(&["重构", "瘦身", "优化", "精简", "清理"])
    {
        return Some("refactor");
    }
    if has_token(&["test", "tests", "testing", "spec", "specs", "unittest", "e2e"])
        || has_cjk(&["单测", "测试"])
    {
        return Some("test");
    }
    if has_token(&[
        "ci",
        "cd",
        "build",
        "config",
        "configs",
        "configuration",
        "deps",
        "dep",
        "dependency",
        "dependencies",
        "chore",
        "bump",
        "upgrade",
        "lint",
    ]) || has_cjk(&["配置", "依赖", "构建", "脚手架"])
    {
        return Some("chore");
    }
    None
}

/// Infers a standard engineering conventional branch prefix (`fix` / `docs` / `refactor` /
/// `test` / `chore` / default `feat`) from the task title and optional prompt intent.
pub fn infer_branch_prefix(title: &str, prompt: Option<&str>) -> &'static str {
    if let Some(p) = infer_prefix_from_text(title) {
        return p;
    }
    if let Some(prompt_text) = prompt {
        let excerpt: String = prompt_text.chars().take(240).collect();
        if let Some(p) = infer_prefix_from_text(&excerpt) {
            return p;
        }
    }
    "feat"
}

/// Builds a clean conventional feature branch name without any `agent/` prefix, e.g.
/// `docs/update-readme-127d` or `feat/oauth-login-a3b2` (with a 4-char short ID suffix).
pub fn build_feature_branch_name(
    task_title: &str,
    task_prompt: Option<&str>,
    task_id: &str,
) -> String {
    let prefix = infer_branch_prefix(task_title, task_prompt);
    let stripped_title = strip_explicit_conventional_prefix(task_title);
    let slug_source = if stripped_title.is_empty() {
        task_title
    } else {
        stripped_title
    };
    let task_slug = slugify(slug_source, 24);
    let short_branch_id: String = task_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect::<String>()
        .to_ascii_lowercase();
    let suffix = if short_branch_id.is_empty() {
        "0000"
    } else {
        short_branch_id.as_str()
    };
    format!("{}/{}-{}", prefix, task_slug, suffix)
}

/// Builds a clean, collision-resistant per-task subfolder name inside the built-in
/// general workspace (`~/.agent-teams/workspace/<slug>-<short_id>`).
pub fn build_workspace_subdir_name(task_id: &str, task_title: &str) -> String {
    let task_slug = slugify(task_title, 28);
    let short_id: String = task_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    let suffix = if short_id.is_empty() {
        "00000000"
    } else {
        short_id.as_str()
    };
    format!("{}-{}", task_slug, suffix)
}

fn is_auto_feature_branch(branch: &str) -> bool {
    let b = branch.trim();
    const ALLOWED_PREFIXES: &[&str] = &[
        "agent/",
        "feat/",
        "fix/",
        "docs/",
        "refactor/",
        "test/",
        "chore/",
    ];
    ALLOWED_PREFIXES
        .iter()
        .any(|p| b.starts_with(p) && b.len() > p.len())
}

fn slugify(input: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        let mut hasher = DefaultHasher::new();
        input.hash(&mut hasher);
        let h = hasher.finish();
        format!("item-{:06x}", h & 0xFFFFFF)
    } else {
        trimmed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkdirPlan {
    pub isolation_type: String, // direct | worktree
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    pub needs_materialization: bool,
}

pub struct PreparedWorkdir {
    pub isolation_type: String, // direct | worktree
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    pub init_warning: Option<String>,
}

/// Fast, read-only workspace planning without running `git worktree add` or `init_script`.
/// Computes deterministic worktree path under `worktrees_root` and conventional feature branch
/// name so task insertion and MCP responses never block on slow filesystem/script setup.
pub fn plan_workdir_with_prompt_in_root(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    task_prompt: Option<&str>,
    requested_isolation: &str,
    running_tasks_count: i64,
    worktrees_root: &Path,
) -> Result<WorkdirPlan> {
    if !Path::new(project_path).exists() {
        return Err(anyhow!("项目目录不存在: {}", project_path));
    }

    if !is_git_repo(project_path) {
        return Ok(WorkdirPlan {
            isolation_type: "direct".to_string(),
            workdir: project_path.to_string(),
            branch_name: None,
            base_branch: None,
            needs_materialization: false,
        });
    }

    let base_branch =
        current_branch(project_path).unwrap_or_else(|| detect_default_base_branch(project_path));
    let use_worktree = match requested_isolation {
        "worktree" => true,
        "direct" => false,
        _ => running_tasks_count > 0 || is_dirty(project_path),
    };

    if !use_worktree {
        return Ok(WorkdirPlan {
            isolation_type: "direct".to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(base_branch.clone()),
            base_branch: Some(base_branch),
            needs_materialization: false,
        });
    }

    // Ensure repo has at least one commit before creating a worktree
    let has_head = git_cmd(project_path, &["rev-parse", "--verify", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_head {
        return Ok(WorkdirPlan {
            isolation_type: "direct".to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(base_branch.clone()),
            base_branch: Some(base_branch),
            needs_materialization: false,
        });
    }

    let short_id: String = task_id.chars().take(8).collect();
    let proj_slug = slugify(project_name, 24);
    let branch_name = build_feature_branch_name(task_title, task_prompt, task_id);

    let base_dir: PathBuf = worktrees_root.join(&proj_slug);
    let wt_path = base_dir.join(&short_id);
    let wt_path_str = wt_path.to_string_lossy().to_string();

    Ok(WorkdirPlan {
        isolation_type: "worktree".to_string(),
        workdir: wt_path_str,
        branch_name: Some(branch_name),
        base_branch: Some(base_branch),
        needs_materialization: true,
    })
}

pub fn plan_workdir_with_prompt(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    task_prompt: Option<&str>,
    requested_isolation: &str,
    running_tasks_count: i64,
) -> Result<WorkdirPlan> {
    let default_root = data_dir().join("worktrees");
    plan_workdir_with_prompt_in_root(
        project_path,
        project_name,
        task_id,
        task_title,
        task_prompt,
        requested_isolation,
        running_tasks_count,
        &default_root,
    )
}

/// Materializes the git worktree directory on disk for a planned worktree (without running
/// `init_script`, so callers can release per-project git locks before slow script execution).
/// Idempotent if the worktree `.git` entry already exists at `plan.workdir`.
pub fn create_worktree_dir(project_path: &str, plan: &WorkdirPlan) -> Result<PreparedWorkdir> {
    if !plan.needs_materialization || plan.isolation_type != "worktree" {
        return Ok(PreparedWorkdir {
            isolation_type: plan.isolation_type.clone(),
            workdir: plan.workdir.clone(),
            branch_name: plan.branch_name.clone(),
            base_branch: plan.base_branch.clone(),
            init_warning: None,
        });
    }

    let wt_path = Path::new(&plan.workdir);
    if wt_path.join(".git").exists() {
        return Ok(PreparedWorkdir {
            isolation_type: "worktree".to_string(),
            workdir: plan.workdir.clone(),
            branch_name: plan.branch_name.clone(),
            base_branch: plan.base_branch.clone(),
            init_warning: None,
        });
    }

    let branch_name = plan
        .branch_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("创建 git worktree 失败: 缺少目标分支名"))?;

    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let out = git_cmd(
        project_path,
        &["worktree", "add", "-b", branch_name, &plan.workdir, "HEAD"],
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("创建 git worktree 失败: {}", stderr.trim()));
    }

    Ok(PreparedWorkdir {
        isolation_type: "worktree".to_string(),
        workdir: plan.workdir.clone(),
        branch_name: Some(branch_name.to_string()),
        base_branch: plan.base_branch.clone(),
        init_warning: None,
    })
}

/// Runs a project's `init_script` inside a materialized worktree with timeout and optional
/// cooperative cancellation flag (which terminates the child process group promptly).
pub fn run_worktree_init_script(
    script: &str,
    workdir: &str,
    project_path: &str,
    timeout: Duration,
    cancel_flag: Option<&AtomicBool>,
) -> Option<String> {
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return None;
    }
    run_init_script_with_timeout(trimmed, Path::new(workdir), project_path, timeout, cancel_flag)
}

pub fn prepare_workdir_in_root(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    requested_isolation: &str,
    running_tasks_count: i64,
    init_script: Option<&str>,
    worktrees_root: &Path,
) -> Result<PreparedWorkdir> {
    let plan = plan_workdir_with_prompt_in_root(
        project_path,
        project_name,
        task_id,
        task_title,
        None,
        requested_isolation,
        running_tasks_count,
        worktrees_root,
    )?;

    let mut prepared = create_worktree_dir(project_path, &plan)?;
    if plan.needs_materialization {
        if let Some(script) = init_script {
            prepared.init_warning = run_worktree_init_script(
                script,
                &prepared.workdir,
                project_path,
                Duration::from_secs(60),
                None,
            );
        }
    }

    Ok(prepared)
}

pub fn prepare_workdir(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    requested_isolation: &str,
    running_tasks_count: i64,
    init_script: Option<&str>,
) -> Result<PreparedWorkdir> {
    prepare_workdir_with_prompt(
        project_path,
        project_name,
        task_id,
        task_title,
        None,
        requested_isolation,
        running_tasks_count,
        init_script,
    )
}

pub fn prepare_workdir_with_prompt(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    task_prompt: Option<&str>,
    requested_isolation: &str,
    running_tasks_count: i64,
    init_script: Option<&str>,
) -> Result<PreparedWorkdir> {
    let plan = plan_workdir_with_prompt(
        project_path,
        project_name,
        task_id,
        task_title,
        task_prompt,
        requested_isolation,
        running_tasks_count,
    )?;

    let mut prepared = create_worktree_dir(project_path, &plan)?;
    if plan.needs_materialization {
        if let Some(script) = init_script {
            prepared.init_warning = run_worktree_init_script(
                script,
                &prepared.workdir,
                project_path,
                Duration::from_secs(60),
                None,
            );
        }
    }

    Ok(prepared)
}

fn run_init_script_with_timeout(
    script: &str,
    wt_path: &Path,
    project_path: &str,
    timeout: Duration,
    cancel_flag: Option<&AtomicBool>,
) -> Option<String> {
    if cancel_flag.map(|f| f.load(Ordering::SeqCst)).unwrap_or(false) {
        return Some("init_script 已因任务取消而跳过".to_string());
    }

    let mut cmd = crate::shell_env::build_std_shell_command(script, wt_path);
    cmd.env("REPO_ROOT", project_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("init_script 启动失败: {}", e);
            crate::logging::warn("git", &msg);
            return Some(msg);
        }
    };

    let pid = child.id();
    // Concurrently drain stdout (discarded) and bounded stderr (up to 8 KiB) so verbose
    // init scripts (e.g. `pnpm install`) cannot fill the 64 KiB OS pipe buffer and deadlock.
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        if let Some(mut r) = stdout_pipe {
            let _ = std::io::copy(&mut r, &mut std::io::sink());
        }
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            use std::io::Read;
            let _ = r.by_ref().take(8192).read_to_end(&mut buf);
            // Keep draining any remaining stderr bytes so the pipe never fills and deadlocks.
            let _ = std::io::copy(&mut r, &mut std::io::sink());
        }
        buf
    });

    let start = Instant::now();
    loop {
        if cancel_flag.map(|f| f.load(Ordering::SeqCst)).unwrap_or(false) {
            crate::worker::kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            let msg = "init_script 已因任务取消而中止".to_string();
            crate::logging::warn("git", &msg);
            return Some(msg);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = stdout_handle.join();
                let stderr_bytes = stderr_handle.join().unwrap_or_default();
                if status.success() {
                    return None;
                }
                let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                let msg = if stderr.is_empty() {
                    format!("init_script 执行失败 (exit: {:?})", status.code())
                } else {
                    format!(
                        "init_script 执行失败 (exit: {:?}): {}",
                        status.code(),
                        stderr.chars().take(240).collect::<String>()
                    )
                };
                crate::logging::warn("git", &msg);
                return Some(msg);
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    crate::worker::kill_process_group(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    let msg = format!(
                        "init_script 执行超过 {}s 已强制中止",
                        timeout.as_secs()
                    );
                    crate::logging::warn("git", &msg);
                    return Some(msg);
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                crate::worker::kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                let msg = format!("等待 init_script 失败: {}", e);
                crate::logging::warn("git", &msg);
                return Some(msg);
            }
        }
    }
}

pub fn get_diff(
    workdir: &str,
    base_branch: Option<&str>,
    isolation_type: &str,
) -> Result<DiffResult> {
    if !Path::new(workdir).exists() || !is_git_repo(workdir) {
        return Ok(DiffResult {
            files: vec![],
            raw_diff: String::new(),
            total_additions: 0,
            total_deletions: 0,
            branch: String::new(),
            is_git_repo: false,
        });
    }

    let branch = current_branch(workdir).unwrap_or_else(|| "HEAD".to_string());

    // Determine diff base reference
    let mut base_ref = "HEAD".to_string();
    if matches!(isolation_type, "worktree" | "shared") {
        if let Some(base) = base_branch {
            if let Ok(out) = git_cmd(workdir, &["merge-base", base, "HEAD"]) {
                if out.status.success() {
                    let mb = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !mb.is_empty() {
                        base_ref = mb;
                    }
                }
            }
        }
    }

    let mut files: Vec<DiffFile> = Vec::new();
    let mut total_additions: i64 = 0;
    let mut total_deletions: i64 = 0;

    // 1. Tracked changes (committed on branch + staged + unstaged vs base_ref)
    let numstat = git_cmd(workdir, &["diff", "--numstat", &base_ref])?;
    let name_status = git_cmd(workdir, &["diff", "--name-status", &base_ref])?;

    let mut status_map = std::collections::HashMap::<String, String>::new();
    if name_status.status.success() {
        for line in String::from_utf8_lossy(&name_status.stdout).lines() {
            let mut parts = line.splitn(2, '\t');
            if let (Some(st), Some(p)) = (parts.next(), parts.next()) {
                status_map.insert(p.trim().to_string(), st.trim().to_string());
            }
        }
    }

    if numstat.status.success() {
        for line in String::from_utf8_lossy(&numstat.stdout).lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                let add = parts[0].parse::<i64>().unwrap_or(0);
                let del = parts[1].parse::<i64>().unwrap_or(0);
                let path = parts[2].to_string();
                let st = status_map
                    .get(&path)
                    .cloned()
                    .unwrap_or_else(|| "M".to_string());
                total_additions += add;
                total_deletions += del;
                files.push(DiffFile {
                    path,
                    status: st,
                    additions: add,
                    deletions: del,
                });
            }
        }
    }

    let mut raw_diff = String::new();
    if let Ok(diff_out) = git_cmd(workdir, &["diff", &base_ref]) {
        if diff_out.status.success() {
            raw_diff = String::from_utf8_lossy(&diff_out.stdout).to_string();
        }
    }

    // 2. Untracked files
    if let Ok(untracked) = git_cmd(workdir, &["ls-files", "--others", "--exclude-standard"]) {
        if untracked.status.success() {
            for rel_path in String::from_utf8_lossy(&untracked.stdout).lines() {
                let rel = rel_path.trim();
                if rel.is_empty() {
                    continue;
                }
                let full_path = Path::new(workdir).join(rel);
                let mut line_count: i64 = 0;
                if let Ok(bytes) = std::fs::read(&full_path) {
                    if bytes.len() <= 200_000 && !bytes.contains(&0) {
                        let text = String::from_utf8_lossy(&bytes);
                        let lines: Vec<&str> = text.lines().collect();
                        line_count = lines.len() as i64;
                        total_additions += line_count;
                        if line_count > 0 {
                            raw_diff.push_str(&format!(
                                "\ndiff --git a/{0} b/{0}\nnew file mode 100644\n--- /dev/null\n+++ b/{0}\n@@ -0,0 +1,{1} @@\n",
                                rel, line_count
                            ));
                            for l in lines {
                                raw_diff.push('+');
                                raw_diff.push_str(l);
                                raw_diff.push('\n');
                            }
                        }
                    }
                }
                files.push(DiffFile {
                    path: rel.to_string(),
                    status: "A".to_string(),
                    additions: line_count,
                    deletions: 0,
                });
            }
        }
    }

    // Cap raw diff at ~300KB using UTF-8 char-boundary-safe truncation
    truncate_utf8_safely(&mut raw_diff, 300_000);

    Ok(DiffResult {
        files,
        raw_diff,
        total_additions,
        total_deletions,
        branch,
        is_git_repo: true,
    })
}

pub fn truncate_utf8_safely(s: &mut String, max_bytes: usize) {
    if s.len() > max_bytes {
        let boundary = s.floor_char_boundary(max_bytes);
        s.truncate(boundary);
        s.push_str("\n\n... [Diff 过大，已截断，请在 IDE/终端中查看完整变更] ...\n");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitHostKind {
    GitHub,
    GitLab,
    Bitbucket,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedGitRemote {
    scheme: String,
    host: String,
    authority: String,
    repo_path: String,
    kind: GitHostKind,
}

fn classify_git_host(host: &str) -> GitHostKind {
    let lower = host.to_ascii_lowercase();
    if lower == "github.com" || lower.ends_with(".github.com") || lower.contains("github") {
        GitHostKind::GitHub
    } else if lower == "gitlab.com" || lower.ends_with(".gitlab.com") || lower.contains("gitlab") {
        GitHostKind::GitLab
    } else if lower == "bitbucket.org"
        || lower.ends_with(".bitbucket.org")
        || lower.contains("bitbucket")
    {
        GitHostKind::Bitbucket
    } else {
        GitHostKind::Other
    }
}

fn normalize_repo_path(raw_path: &str) -> Option<String> {
    let mut path = raw_path.trim().trim_matches('/');
    if let Some(stripped) = path.strip_suffix(".git") {
        path = stripped.trim_end_matches('/');
    }
    if path.is_empty() {
        return None;
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() < 2
        || segments.iter().any(|s| {
            s.is_empty()
                || *s == "."
                || *s == ".."
                || s.chars().any(|c| c.is_whitespace() || c.is_control())
        })
    {
        return None;
    }
    Some(segments.join("/"))
}

fn parse_git_remote(remote_url: &str) -> Option<ParsedGitRemote> {
    let trimmed = remote_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }

    let (scheme, raw_authority, raw_path, keep_port) =
        if let Some(rest) = trimmed.strip_prefix("https://") {
            let (auth, path) = rest.split_once('/')?;
            ("https", auth, path, true)
        } else if let Some(rest) = trimmed.strip_prefix("http://") {
            let (auth, path) = rest.split_once('/')?;
            ("http", auth, path, true)
        } else if let Some(rest) = trimmed.strip_prefix("ssh://") {
            let (auth, path) = rest.split_once('/')?;
            ("https", auth, path, false)
        } else if !trimmed.contains("://") {
            // SCP-style SSH: e.g. git@github.com:org/repo.git
            let (user_host, path) = trimmed.split_once(':')?;
            if !user_host.contains('@') || user_host.contains('/') {
                return None;
            }
            ("https", user_host, path, false)
        } else {
            return None;
        };

    // Strip any embedded credentials (`user:token@`) so secrets are never leaked into browser URLs
    let host_and_port = match raw_authority.rsplit_once('@') {
        Some((_, after_at)) => after_at,
        None => raw_authority,
    };
    if host_and_port.is_empty() {
        return None;
    }

    let (host, port_opt) = match host_and_port.split_once(':') {
        Some((h, p)) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (h, Some(p))
        }
        None => (host_and_port, None),
    };
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    {
        return None;
    }

    let authority = match (keep_port, port_opt) {
        (true, Some(port)) => format!("{}:{}", host, port),
        _ => host.to_string(),
    };
    let repo_path = normalize_repo_path(raw_path)?;
    let kind = classify_git_host(host);

    Some(ParsedGitRemote {
        scheme: scheme.to_string(),
        host: host.to_string(),
        authority,
        repo_path,
        kind,
    })
}

fn percent_encode(input: &str, preserve_slash: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let is_unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved || (preserve_slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Builds a browser PR / MR creation URL for GitHub, GitLab, or Bitbucket remotes
/// (supporting both SSH `git@host:org/repo.git` / `ssh://...` and HTTPS/HTTP remotes).
pub fn build_web_pr_url(
    remote_url: &str,
    base_branch: &str,
    branch_name: &str,
    title: &str,
) -> Option<String> {
    let base = base_branch.trim();
    let branch = branch_name.trim();
    if base.is_empty() || branch.is_empty() {
        return None;
    }
    let parsed = parse_git_remote(remote_url)?;
    let title_trimmed = title.trim();
    let enc_title = percent_encode(title_trimmed, false);

    match parsed.kind {
        GitHostKind::GitHub => {
            let enc_base = percent_encode(base, true);
            let enc_branch = percent_encode(branch, true);
            let mut url = format!(
                "{}://{}/{}/compare/{}...{}?expand=1",
                parsed.scheme, parsed.authority, parsed.repo_path, enc_base, enc_branch
            );
            if !enc_title.is_empty() {
                url.push_str("&title=");
                url.push_str(&enc_title);
            }
            Some(url)
        }
        GitHostKind::GitLab => {
            let enc_base = percent_encode(base, false);
            let enc_branch = percent_encode(branch, false);
            let mut url = format!(
                "{}://{}/{}/-/merge_requests/new?merge_request%5Bsource_branch%5D={}&merge_request%5Btarget_branch%5D={}",
                parsed.scheme, parsed.authority, parsed.repo_path, enc_branch, enc_base
            );
            if !enc_title.is_empty() {
                url.push_str("&merge_request%5Btitle%5D=");
                url.push_str(&enc_title);
            }
            Some(url)
        }
        GitHostKind::Bitbucket => {
            let enc_base = percent_encode(base, false);
            let enc_branch = percent_encode(branch, false);
            let mut url = format!(
                "{}://{}/{}/pull-requests/new?source={}&dest={}&t=1",
                parsed.scheme, parsed.authority, parsed.repo_path, enc_branch, enc_base
            );
            if !enc_title.is_empty() {
                url.push_str("&title=");
                url.push_str(&enc_title);
            }
            Some(url)
        }
        GitHostKind::Other => None,
    }
}

fn sanitize_remote_for_display(remote_url: &str) -> String {
    if let Some(parsed) = parse_git_remote(remote_url) {
        format!("{}://{}/{}", parsed.scheme, parsed.authority, parsed.repo_path)
    } else {
        remote_url.trim().to_string()
    }
}

fn count_commits_ahead(worktree_dir: &str, base_branch: &str) -> Option<u64> {
    let candidates = [
        format!("{}..HEAD", base_branch),
        format!("origin/{}..HEAD", base_branch),
    ];
    for range in &candidates {
        if let Ok(out) = git_cmd(worktree_dir, &["rev-list", "--count", range]) {
            if out.status.success() {
                if let Ok(n) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn extract_github_owner(remote_url: &str) -> Option<(String, String)> {
    let parsed = parse_git_remote(remote_url)?;
    if parsed.kind != GitHostKind::GitHub {
        return None;
    }
    let owner = parsed
        .repo_path
        .split('/')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if !owner
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }
    Some((parsed.host, owner.to_string()))
}

/// Read-only lookup of a matching `gh` token for the remote's GitHub owner.
/// NEVER runs `gh auth switch` or mutates global `gh` active account state.
fn resolve_github_token_for_remote(repo_dir: &str, remote_url: &str) -> Option<String> {
    let (host, owner) = extract_github_owner(remote_url)?;
    let mut cmd = Command::new("gh");
    cmd.args(["auth", "token", "--hostname", &host, "--user", &owner])
        .current_dir(repo_dir)
        .env("PATH", crate::worker::enriched_path_env());
    let out = run_cmd_with_timeout(cmd, GH_AUTH_TIMEOUT, "gh auth token").ok()?;
    if !out.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

/// Runs `git push` with per-subprocess GitHub token injection when the repo owner
/// matches a locally authenticated `gh` user (token lives ONLY in child env, never argv/logs).
fn git_push_with_auto_auth(
    repo_dir: &str,
    args: &[&str],
    remote_url: &str,
) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(repo_dir)
        .env("PATH", crate::worker::enriched_path_env())
        .env("GIT_TERMINAL_PROMPT", "0");

    if let Some(token) = resolve_github_token_for_remote(repo_dir, remote_url) {
        cmd.env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "credential.helper")
            .env("GIT_CONFIG_VALUE_0", "")
            .env("GIT_CONFIG_KEY_1", "credential.helper")
            .env(
                "GIT_CONFIG_VALUE_1",
                "!f() { [ \"$1\" = get ] && printf \"username=x-access-token\\npassword=%s\\n\" \"$AT_GH_PUSH_TOKEN\"; }; f",
            )
            .env("AT_GH_PUSH_TOKEN", token);
    }

    run_cmd_with_timeout(cmd, GIT_PUSH_TIMEOUT, "git push")
}

fn run_gh_cmd(
    worktree_dir: &str,
    args: &[&str],
    gh_token: Option<&str>,
) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("gh");
    cmd.args(args)
        .current_dir(worktree_dir)
        .env("PATH", crate::worker::enriched_path_env());
    if let Some(token) = gh_token {
        cmd.env("GH_TOKEN", token);
    }
    run_cmd_with_timeout(cmd, GH_CLI_TIMEOUT, "gh")
}

/// Result of fast local git validation/commit before releasing `project_git_lock` for network push.
pub struct PreparedBranchPush {
    pub branch: String,
    pub remote_url: String,
    pub ahead: Option<u64>,
}

/// Local validation before network `git push` on `repo_dir` (safe to run under short `project_git_lock`).
pub fn prepare_current_branch_push(repo_dir: &str) -> Result<PreparedBranchPush> {
    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return Err(anyhow!("目标目录不存在或不是有效的 Git 仓库。"));
    }
    let branch = current_branch(repo_dir)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with('-'))
        .ok_or_else(|| anyhow!("当前处于游离 HEAD 状态，无法直接推送分支。"))?;

    if is_dirty(repo_dir) {
        return Err(anyhow!(
            "当前工作区存在未提交改动，请先提交后再推送分支 '{}'。",
            branch
        ));
    }

    let remote_out = git_cmd(repo_dir, &["remote", "get-url", "origin"])?;
    if !remote_out.status.success() {
        let stderr = String::from_utf8_lossy(&remote_out.stderr).trim().to_string();
        return Err(anyhow!("未配置 origin 远程仓库: {}", stderr));
    }
    let remote_url = String::from_utf8_lossy(&remote_out.stdout).trim().to_string();

    let ahead = git_cmd(repo_dir, &["rev-list", "--count", "@{u}..HEAD"])
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());

    Ok(PreparedBranchPush {
        branch,
        remote_url,
        ahead,
    })
}

/// Network push step for `push_current_branch` (runs WITHOUT holding `project_git_lock`).
pub fn execute_current_branch_push(
    repo_dir: &str,
    prepared: PreparedBranchPush,
) -> Result<PushBranchResult> {
    let PreparedBranchPush {
        branch,
        remote_url,
        ahead,
    } = prepared;

    if ahead == Some(0) {
        return Ok(PushBranchResult {
            branch_name: branch.clone(),
            remote_name: "origin".to_string(),
            pushed_commits: 0,
            message: format!("分支 {} 已与远端 origin 同步，无需重复推送。", branch),
        });
    }

    let push = git_push_with_auto_auth(repo_dir, &["push", "-u", "origin", &branch], &remote_url)?;
    if !push.status.success() {
        let stderr = String::from_utf8_lossy(&push.stderr).trim().to_string();
        return Err(anyhow!("推送分支 '{}' 到 origin 失败: {}", branch, stderr));
    }

    let count = ahead.unwrap_or(1);
    let message = match ahead {
        Some(n) => format!("已将分支 {} 推送至 origin（{} 个提交）。", branch, n),
        None => format!("已将新分支 {} 推送至 origin。", branch),
    };
    Ok(PushBranchResult {
        branch_name: branch,
        remote_name: "origin".to_string(),
        pushed_commits: count,
        message,
    })
}

/// Pushes the currently checked-out branch of `repo_dir` to `origin` without `--force`.
/// Auto-matches local `gh` multi-account tokens per-subprocess without mutating global `gh` state.
pub fn push_current_branch(repo_dir: &str) -> Result<PushBranchResult> {
    let prepared = prepare_current_branch_push(repo_dir)?;
    execute_current_branch_push(repo_dir, prepared)
}

fn extract_http_url_from_text(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("https://") || line.starts_with("http://"))
        .map(str::to_string)
}

fn parse_gh_pr_state_json(stdout: &[u8]) -> Option<String> {
    let val = serde_json::from_slice::<serde_json::Value>(stdout).ok()?;
    let raw = val.get("state").and_then(|v| v.as_str())?.trim();
    match raw.to_ascii_uppercase().as_str() {
        "OPEN" => Some("open".to_string()),
        "MERGED" => Some("merged".to_string()),
        "CLOSED" => Some("closed".to_string()),
        _ => None,
    }
}

fn is_priority_target_branch(name: &str) -> bool {
    matches!(
        name,
        "main" | "master" | "develop" | "dev" | "trunk" | "staging" | "production"
    ) || name.starts_with("release/")
}

/// Inspects a repository's Git context for the PR Lifecycle UI:
/// - Whether `origin` remote is configured (`has_remote`)
/// - Real `default_base_branch` (never hardcoded `"main"`)
/// - Deduplicated `target_branches` (capped at 15, excluding `HEAD`, current feature `branch_name`,
///   and any legacy `agent/*` branches)
/// - Read-only GitHub PR state (`open` | `merged` | `closed`) when `pr_url` is set on a GitHub repo.
pub fn inspect_git_context(
    repo_dir: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    pr_url: Option<&str>,
) -> TaskGitContext {
    let fallback_base = base_branch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string();

    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return TaskGitContext {
            has_remote: false,
            default_base_branch: fallback_base,
            target_branches: vec![],
            pr_state: None,
        };
    }

    let remote_url = git_cmd(repo_dir, &["remote", "get-url", "origin"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let has_remote = remote_url.is_some();

    let excluded_branch = branch_name.map(str::trim).filter(|s| !s.is_empty());
    let mut default_base_branch = detect_default_base_branch(repo_dir);
    if excluded_branch == Some(default_base_branch.as_str()) {
        // Avoid treating the task's own feature branch (e.g. when `repo_dir` is a worktree
        // and `origin/HEAD` is unset) as the repository's default base branch.
        if let Some(base) = base_branch
            .map(str::trim)
            .filter(|s| !s.is_empty() && excluded_branch != Some(*s))
        {
            default_base_branch = base.to_string();
        } else {
            default_base_branch = ["main", "master"]
                .into_iter()
                .find(|candidate| {
                    let ref_name = format!("refs/heads/{}", candidate);
                    git_cmd(repo_dir, &["rev-parse", "--verify", &ref_name])
                        .map(|o| o.status.success())
                        .unwrap_or(false)
                })
                .unwrap_or("main")
                .to_string();
        }
    }

    let mut target_branches: Vec<String> = Vec::new();
    let mut push_branch = |raw: &str| {
        if target_branches.len() >= 15 {
            return;
        }
        let name = raw.trim();
        if name.is_empty()
            || name == "HEAD"
            || name == "origin"
            || name.contains("->")
            || name.starts_with("agent/")
        {
            return;
        }
        if excluded_branch == Some(name) {
            return;
        }
        if !target_branches.iter().any(|existing| existing == name) {
            target_branches.push(name.to_string());
        }
    };

    if let Some(base) = base_branch.map(str::trim).filter(|s| !s.is_empty()) {
        push_branch(base);
    }
    push_branch(&default_base_branch);

    let mut collected_candidates: Vec<String> = Vec::new();
    if let Ok(out) = git_cmd(
        repo_dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes/origin"],
    ) {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let trimmed = line.trim();
                if let Some(stripped) = trimmed.strip_prefix("origin/") {
                    collected_candidates.push(stripped.to_string());
                }
            }
        }
    }
    if let Ok(out) = git_cmd(
        repo_dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    ) {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                collected_candidates.push(line.trim().to_string());
            }
        }
    }

    // Prioritize standard integration/release branches before other branches so the 15-item cap
    // always keeps real target branches (`main`/`master`/`develop`/`release/*`).
    for candidate in &collected_candidates {
        if is_priority_target_branch(candidate) {
            push_branch(candidate);
        }
    }
    for candidate in &collected_candidates {
        if !is_priority_target_branch(candidate) {
            push_branch(candidate);
        }
    }

    let pr_state = match (
        remote_url.as_deref(),
        pr_url.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(url), Some(pr_ref)) => {
            let is_github = parse_git_remote(url)
                .map(|p| p.kind == GitHostKind::GitHub)
                .unwrap_or(false);
            if is_github {
                let target = excluded_branch.unwrap_or(pr_ref);
                let token = resolve_github_token_for_remote(repo_dir, url);
                run_gh_cmd(
                    repo_dir,
                    &["pr", "view", target, "--json", "state"],
                    token.as_deref(),
                )
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| parse_gh_pr_state_json(&o.stdout))
            } else {
                None
            }
        }
        _ => None,
    };

    TaskGitContext {
        has_remote,
        default_base_branch,
        target_branches,
        pr_state,
    }
}

/// Prepared local state for pushing a worktree branch update (network push runs lock-free).
pub struct PreparedWorktreeUpdate {
    pub branch: String,
    pub base: String,
    pub remote_url: String,
    pub ahead: Option<u64>,
}

/// Validates and auto-commits dirty worktree changes locally (safe under short `project_git_lock`).
pub fn prepare_worktree_branch_update(
    worktree_dir: &str,
    base_branch: &str,
    branch_name: &str,
    commit_message: Option<&str>,
) -> Result<PreparedWorktreeUpdate> {
    let branch = branch_name.trim();
    let base = base_branch.trim();

    if branch.is_empty()
        || branch.eq_ignore_ascii_case("main")
        || branch.eq_ignore_ascii_case("master")
        || branch == base
    {
        return Err(anyhow!(
            "安全保护：禁止直接对空分支、主分支或基线分支（{}）执行 PR 更新推送。",
            if branch.is_empty() { "<empty>" } else { branch }
        ));
    }
    if base.is_empty() || branch.starts_with('-') || base.starts_with('-') {
        return Err(anyhow!("分支名参数非法，无法推送更新。"));
    }
    if !Path::new(worktree_dir).exists() || !is_git_repo(worktree_dir) {
        return Err(anyhow!("任务 Worktree 目录不存在或不是有效的 Git 仓库。"));
    }
    if let Some(checked_out) = current_branch(worktree_dir) {
        if checked_out != branch {
            return Err(anyhow!(
                "安全保护：Worktree 当前检出分支为 '{}'，与预期特性分支 '{}' 不一致，已中止推送。",
                checked_out,
                branch
            ));
        }
    }

    let resolved_commit_msg = commit_message
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Update PR changes");

    if is_dirty(worktree_dir) {
        let add = git_cmd(worktree_dir, &["add", "-A"])?;
        if !add.status.success() {
            let err = String::from_utf8_lossy(&add.stderr);
            return Err(anyhow!("在 worktree 中暂存变更失败: {}", err.trim()));
        }
        let commit = git_cmd(worktree_dir, &["commit", "-m", resolved_commit_msg])?;
        if !commit.status.success() {
            let err = String::from_utf8_lossy(&commit.stderr);
            let out = String::from_utf8_lossy(&commit.stdout);
            let detail = if !err.trim().is_empty() {
                err.trim()
            } else {
                out.trim()
            };
            return Err(anyhow!("在 worktree 中提交变更失败: {}", detail));
        }
    }

    let remote_out = git_cmd(worktree_dir, &["remote", "get-url", "origin"])?;
    if !remote_out.status.success() {
        let stderr = String::from_utf8_lossy(&remote_out.stderr).trim().to_string();
        return Err(anyhow!("未配置 origin 远程仓库: {}", stderr));
    }
    let remote_url = String::from_utf8_lossy(&remote_out.stdout).trim().to_string();

    let ahead = git_cmd(worktree_dir, &["rev-list", "--count", "@{u}..HEAD"])
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());

    Ok(PreparedWorktreeUpdate {
        branch: branch.to_string(),
        base: base.to_string(),
        remote_url,
        ahead,
    })
}

/// Network push step for worktree branch update (runs WITHOUT holding `project_git_lock`).
pub fn execute_worktree_branch_update_push(
    worktree_dir: &str,
    prepared: PreparedWorktreeUpdate,
) -> Result<PushBranchResult> {
    let PreparedWorktreeUpdate {
        branch,
        base,
        remote_url,
        ahead,
    } = prepared;

    if ahead == Some(0) {
        return Ok(PushBranchResult {
            branch_name: branch.clone(),
            remote_name: "origin".to_string(),
            pushed_commits: 0,
            message: format!("分支 {} 已与远端 origin 同步，无需重复推送。", branch),
        });
    }

    let push = git_push_with_auto_auth(
        worktree_dir,
        &["push", "-u", "origin", &branch],
        &remote_url,
    )?;
    if !push.status.success() {
        let stderr = String::from_utf8_lossy(&push.stderr).trim().to_string();
        return Err(anyhow!("推送分支 '{}' 到 origin 失败: {}", branch, stderr));
    }

    let count = ahead.unwrap_or_else(|| count_commits_ahead(worktree_dir, &base).unwrap_or(1));
    let message = match ahead {
        Some(n) => format!("已推送分支 {} 的最新更新至 origin（{} 个新提交）。", branch, n),
        None => format!("已推送分支 {} 的更新至 origin。", branch),
    };
    Ok(PushBranchResult {
        branch_name: branch,
        remote_name: "origin".to_string(),
        pushed_commits: count,
        message,
    })
}

/// Commits any uncommitted changes inside ONLY `worktree_dir` (if dirty) and pushes ONLY that
/// feature branch to `origin` without `--force` (auto-matching multi-account GitHub tokens).
pub fn push_worktree_branch_update(
    worktree_dir: &str,
    base_branch: &str,
    branch_name: &str,
    commit_message: Option<&str>,
) -> Result<PushBranchResult> {
    let prepared =
        prepare_worktree_branch_update(worktree_dir, base_branch, branch_name, commit_message)?;
    execute_worktree_branch_update_push(worktree_dir, prepared)
}

/// Prepared local state for creating a PR (network push + `gh pr create` run lock-free).
pub struct PreparedPrPush {
    pub branch: String,
    pub base: String,
    pub resolved_title: String,
    pub remote_url: String,
}

/// Validates worktree, commits dirty local changes, checks commits ahead of base, and reads
/// `origin` URL (fast local git operations safe under short `project_git_lock`).
pub fn prepare_worktree_for_pr(
    worktree_dir: &str,
    base_branch: &str,
    branch_name: &str,
    title: &str,
) -> Result<PreparedPrPush> {
    let branch = branch_name.trim();
    let base = base_branch.trim();

    if branch.is_empty()
        || branch.eq_ignore_ascii_case("main")
        || branch.eq_ignore_ascii_case("master")
        || branch == base
    {
        return Err(anyhow!(
            "安全保护：禁止直接对空分支、主分支或基线分支（{}）推送并创建 PR。",
            if branch.is_empty() { "<empty>" } else { branch }
        ));
    }
    if base.is_empty() || branch.starts_with('-') || base.starts_with('-') {
        return Err(anyhow!("分支名参数非法，无法创建 PR。"));
    }
    if !Path::new(worktree_dir).exists() || !is_git_repo(worktree_dir) {
        return Err(anyhow!("任务 Worktree 目录不存在或不是有效的 Git 仓库。"));
    }

    if let Some(checked_out) = current_branch(worktree_dir) {
        if checked_out != branch {
            return Err(anyhow!(
                "安全保护：Worktree 当前检出分支为 '{}'，与预期特性分支 '{}' 不一致，已中止推送。",
                checked_out,
                branch
            ));
        }
    }

    let resolved_title = if title.trim().is_empty() {
        branch
    } else {
        title.trim()
    };

    // 1. Inside ONLY `worktree_dir`, commit uncommitted changes if present
    if is_dirty(worktree_dir) {
        let add = git_cmd(worktree_dir, &["add", "-A"])?;
        if !add.status.success() {
            let err = String::from_utf8_lossy(&add.stderr);
            return Err(anyhow!("在 worktree 中暂存变更失败: {}", err.trim()));
        }
        let commit = git_cmd(worktree_dir, &["commit", "-m", resolved_title])?;
        if !commit.status.success() {
            let err = String::from_utf8_lossy(&commit.stderr);
            let out = String::from_utf8_lossy(&commit.stdout);
            let detail = if !err.trim().is_empty() {
                err.trim()
            } else {
                out.trim()
            };
            return Err(anyhow!("在 worktree 中提交变更失败: {}", detail));
        }
    }

    // 2. Verify at least 1 commit ahead of base_branch
    match count_commits_ahead(worktree_dir, base) {
        Some(count) if count > 0 => {}
        Some(_) => {
            return Err(anyhow!(
                "分支 '{}' 相对 '{}' 没有新的提交改动，无法创建 PR（no commits ahead of base branch）。",
                branch,
                base
            ));
        }
        None => {
            return Err(anyhow!(
                "无法比对分支 '{}' 与基线 '{}' 的提交差异，请确认基线分支存在。",
                branch,
                base
            ));
        }
    }

    // 3. Inspect `origin` remote URL first so push & gh can auto-select matching account token
    let remote_out = git_cmd(worktree_dir, &["remote", "get-url", "origin"])?;
    if !remote_out.status.success() {
        let stderr = String::from_utf8_lossy(&remote_out.stderr).trim().to_string();
        return Err(anyhow!(
            "读取 origin 远程地址失败，无法推送分支 '{}': {}",
            branch,
            stderr
        ));
    }
    let remote_url = String::from_utf8_lossy(&remote_out.stdout).trim().to_string();

    Ok(PreparedPrPush {
        branch: branch.to_string(),
        base: base.to_string(),
        resolved_title: resolved_title.to_string(),
        remote_url,
    })
}

/// Network push + `gh` PR creation step (runs WITHOUT holding `project_git_lock`).
pub fn execute_pr_push_and_create(
    worktree_dir: &str,
    prepared: PreparedPrPush,
    body: &str,
    draft: bool,
) -> Result<CreatePrResult> {
    let PreparedPrPush {
        branch,
        base,
        resolved_title,
        remote_url,
    } = prepared;
    let branch = branch.as_str();
    let base = base.as_str();
    let resolved_title = resolved_title.as_str();

    let is_github = parse_git_remote(&remote_url)
        .map(|p| p.kind == GitHostKind::GitHub)
        .unwrap_or(false);
    let matched_gh_token = if is_github {
        resolve_github_token_for_remote(worktree_dir, &remote_url)
    } else {
        None
    };

    // 4. Push ONLY that feature branch (never --force, never main/master)
    let push = git_push_with_auto_auth(
        worktree_dir,
        &["push", "-u", "origin", branch],
        &remote_url,
    )?;
    if !push.status.success() {
        let stderr = String::from_utf8_lossy(&push.stderr).trim().to_string();
        return Err(anyhow!("推送分支 '{}' 到 origin 失败: {}", branch, stderr));
    }

    // 5. If GitHub and `gh` CLI is available: reuse existing PR or create a new one
    let mut gh_fallback_note: Option<String> = None;
    if is_github {
        match run_gh_cmd(
            worktree_dir,
            &["pr", "view", branch, "--json", "url"],
            matched_gh_token.as_deref(),
        ) {
            Ok(view_out) if view_out.status.success() => {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&view_out.stdout) {
                    if let Some(existing_url) = val
                        .get("url")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                    {
                        return Ok(CreatePrResult {
                            pr_url: existing_url.to_string(),
                            branch_name: branch.to_string(),
                            base_branch: base.to_string(),
                            created: false,
                            used_fallback_url: false,
                            message: format!("分支 {} 已推送更新，复用已存在的 PR。", branch),
                        });
                    }
                }
            }
            Ok(_) | Err(_) => {}
        }

        let mut create_args: Vec<&str> = vec![
            "pr",
            "create",
            "--base",
            base,
            "--head",
            branch,
            "--title",
            resolved_title,
            "--body",
            body,
        ];
        if draft {
            create_args.push("--draft");
        }

        match run_gh_cmd(worktree_dir, &create_args, matched_gh_token.as_deref()) {
            Ok(create_out) if create_out.status.success() => {
                let stdout = String::from_utf8_lossy(&create_out.stdout);
                if let Some(pr_url) = extract_http_url_from_text(&stdout) {
                    return Ok(CreatePrResult {
                        pr_url,
                        branch_name: branch.to_string(),
                        base_branch: base.to_string(),
                        created: true,
                        used_fallback_url: false,
                        message: if draft {
                            format!("已推送分支 {} 并创建草稿 PR。", branch)
                        } else {
                            format!("已推送分支 {} 并创建 PR。", branch)
                        },
                    });
                }
            }
            Ok(create_out) => {
                let err = String::from_utf8_lossy(&create_out.stderr).trim().to_string();
                if !err.is_empty() {
                    gh_fallback_note = Some(err.chars().take(160).collect());
                }
            }
            Err(_) => {
                gh_fallback_note = Some("gh CLI 不可用".to_string());
            }
        }
    }

    // 6. Graceful fallback to Web Compare / New PR URL
    if let Some(fallback_url) = build_web_pr_url(&remote_url, base, branch, resolved_title) {
        let message = match gh_fallback_note {
            Some(_) => format!(
                "分支 {} 已推送，已生成浏览器 PR 创建链接（可在网页中一键确认提交）。",
                branch
            ),
            None => format!("分支 {} 已推送，请在浏览器中确认创建 PR / MR。", branch),
        };
        return Ok(CreatePrResult {
            pr_url: fallback_url,
            branch_name: branch.to_string(),
            base_branch: base.to_string(),
            created: false,
            used_fallback_url: true,
            message,
        });
    }

    Err(anyhow!(
        "分支 '{}' 已推送至 origin，但无法为远程地址（{}）自动生成浏览器 PR 链接，请前往托管平台手动创建 PR。",
        branch,
        sanitize_remote_for_display(&remote_url)
    ))
}

/// Pushes a task's isolated feature branch (auto-committing dirty files inside ONLY `worktree_dir`)
/// and creates or reuses a GitHub PR via `gh`, or gracefully falls back to a browser PR URL
/// for GitHub / GitLab / Bitbucket.
pub fn push_branch_and_create_pr(
    worktree_dir: &str,
    base_branch: &str,
    branch_name: &str,
    title: &str,
    body: &str,
    draft: bool,
) -> Result<CreatePrResult> {
    let prepared = prepare_worktree_for_pr(worktree_dir, base_branch, branch_name, title)?;
    execute_pr_push_and_create(worktree_dir, prepared, body, draft)
}

/// Returns `true` if the worktree has uncommitted working-tree changes (staged, unstaged,
/// or untracked) OR committed changes not yet merged into `base_branch`.
/// Conservative on git errors (returns `true` so data is never silently lost).
pub fn worktree_has_unmerged_changes(workdir: &str, base_branch: Option<&str>) -> bool {
    let wt_path = Path::new(workdir);
    if !wt_path.exists() {
        return false;
    }
    if !is_git_repo(workdir) {
        return true;
    }
    if is_dirty(workdir) {
        return true;
    }
    match get_diff(workdir, base_branch, "worktree") {
        Ok(diff) => !diff.files.is_empty() || !diff.raw_diff.trim().is_empty(),
        Err(_) => true,
    }
}

pub fn merge_worktree(
    project_path: &str,
    workdir: &str,
    branch_name: &str,
    base_branch: &str,
    task_title: &str,
) -> Result<MergeResult> {
    if !is_git_repo(project_path) {
        return Err(anyhow!("目标项目不是 Git 仓库"));
    }

    // 1. Ensure main repo is clean FIRST, BEFORE auto-committing anything in the worktree
    //    (so a dirty main repo never leaves unexpected auto-commits inside the worktree).
    if is_dirty(project_path) {
        return Ok(MergeResult {
            success: false,
            message: "主仓库当前有未提交的改动，请先提交或暂存（git stash）后再合并，避免覆盖本地工作区。".to_string(),
            has_conflicts: false,
            conflicted_files: vec![],
        });
    }

    // 2. Auto-commit uncommitted work inside the worktree if dirty
    if is_dirty(workdir) {
        let add = git_cmd(workdir, &["add", "-A"])?;
        if !add.status.success() {
            let err = String::from_utf8_lossy(&add.stderr);
            return Err(anyhow!("在 worktree 中暂存变更失败: {}", err.trim()));
        }
        let msg = format!("feat(agent): {}", task_title);
        let commit = git_cmd(workdir, &["commit", "-m", &msg])?;
        if !commit.status.success() {
            let err = String::from_utf8_lossy(&commit.stderr);
            return Err(anyhow!("在 worktree 中自动提交变更失败: {}", err.trim()));
        }
    }

    // 3. Checkout base branch if needed
    let cur = current_branch(project_path).unwrap_or_default();
    if cur != base_branch {
        let co = git_cmd(project_path, &["checkout", base_branch])?;
        if !co.status.success() {
            let err = String::from_utf8_lossy(&co.stderr);
            return Err(anyhow!("切换主仓库到分支 {} 失败: {}", base_branch, err.trim()));
        }
    }

    // 4. Perform merge
    let merge_msg = format!("Merge {} ({}) via Baton", branch_name, task_title);
    let merge = git_cmd(project_path, &["merge", "--no-ff", branch_name, "-m", &merge_msg])?;

    if merge.status.success() {
        return Ok(MergeResult {
            success: true,
            message: format!("已成功将 {} 合并到 {}。", branch_name, base_branch),
            has_conflicts: false,
            conflicted_files: vec![],
        });
    }

    // 5. Check conflicts and abort safely so main repo stays clean
    let conflicts_out = git_cmd(project_path, &["diff", "--name-only", "--diff-filter=U"])?;
    let conflicted_files: Vec<String> = String::from_utf8_lossy(&conflicts_out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let _ = git_cmd(project_path, &["merge", "--abort"]);

    let stderr = String::from_utf8_lossy(&merge.stderr).trim().to_string();
    Ok(MergeResult {
        success: false,
        message: if conflicted_files.is_empty() {
            format!("合并失败（已自动中止，主仓库未受影响）: {}", stderr)
        } else {
            format!(
                "检测到 {} 个冲突文件，已自动中止合并保护主仓库。建议在终端/IDE 中处理，或让子 Agent 先 rebase 主分支。",
                conflicted_files.len()
            )
        },
        has_conflicts: !conflicted_files.is_empty(),
        conflicted_files,
    })
}

pub fn normalize_workdir_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(canon) = std::fs::canonicalize(trimmed) {
        return canon.to_string_lossy().to_string();
    }
    if trimmed == "/" {
        "/".to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    }
}

pub fn cleanup_worktree(
    project_path: &str,
    workdir: &str,
    branch_name: Option<&str>,
    delete_branch: bool,
) -> Result<String> {
    let wt_key = normalize_workdir_key(workdir);
    let proj_key = normalize_workdir_key(project_path);
    if wt_key.is_empty() || wt_key == proj_key {
        return Err(anyhow!("安全保护：禁止清理主仓库目录"));
    }

    if Path::new(workdir).exists() {
        let rm = git_cmd(project_path, &["worktree", "remove", "--force", workdir])?;
        if !rm.status.success() {
            let stderr = String::from_utf8_lossy(&rm.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&rm.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            return Err(anyhow!(
                "移除 Git Worktree 失败（已保留目录以避免元数据损坏）: {}",
                detail
            ));
        }
    } else if is_git_repo(project_path) {
        let prune = git_cmd(project_path, &["worktree", "prune"])?;
        if !prune.status.success() {
            let stderr = String::from_utf8_lossy(&prune.stderr).trim().to_string();
            return Err(anyhow!("清理过期 Worktree 记录失败: {}", stderr));
        }
    }

    if delete_branch {
        if let Some(br) = branch_name {
            let main_cur = current_branch(project_path);
            if is_auto_feature_branch(br) && main_cur.as_deref() != Some(br) {
                let ref_name = format!("refs/heads/{}", br);
                let exists = git_cmd(project_path, &["rev-parse", "--verify", &ref_name])
                    .map(|o| o.status.success())
                    .unwrap_or(false);
                if exists {
                    let del = git_cmd(project_path, &["branch", "-D", br])?;
                    if !del.status.success() {
                        let stderr = String::from_utf8_lossy(&del.stderr).trim().to_string();
                        return Err(anyhow!(
                            "Worktree 已移除，但删除临时分支 {} 失败: {}",
                            br,
                            stderr
                        ));
                    }
                }
            }
        }
    }

    Ok("Worktree 已清理完成。".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn init_temp_repo(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{}-{}", prefix, uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().to_string();
        assert!(git_cmd(&d, &["init", "-b", "main"]).unwrap().status.success());
        assert!(git_cmd(&d, &["config", "user.email", "test@local"]).unwrap().status.success());
        assert!(git_cmd(&d, &["config", "user.name", "Test"]).unwrap().status.success());
        fs::write(dir.join("hello.txt"), "line1\n").unwrap();
        assert!(git_cmd(&d, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&d, &["commit", "-m", "init"]).unwrap().status.success());
        dir
    }

    #[test]
    fn test_flexible_worktree_diff_merge_and_cleanup() {
        let repo = init_temp_repo("agent-teams-git-test");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Single clean task -> direct
        let p1 = prepare_workdir_in_root(&repo_str, "demo", "11112222-aaaa", "direct task", "auto", 0, None, &wt_root).unwrap();
        assert_eq!(p1.isolation_type, "direct");
        assert_eq!(p1.workdir, repo_str);

        // 2. Concurrent task (running_tasks_count = 1) -> auto worktree
        let p2 = prepare_workdir_in_root(&repo_str, "demo", "33334444-bbbb", "parallel feature", "auto", 1, None, &wt_root).unwrap();
        assert_eq!(p2.isolation_type, "worktree");
        assert!(Path::new(&p2.workdir).exists());
        let br = p2.branch_name.clone().unwrap();
        assert!(br.starts_with("feat/"), "expected feat/ prefix, got {}", br);
        assert!(!br.starts_with("agent/"), "branch must not use agent/ prefix: {}", br);
        assert!(br.ends_with("-3333"), "expected 4-char short id suffix, got {}", br);

        // 3. Edit tracked + add untracked file in worktree, inspect diff
        fs::write(Path::new(&p2.workdir).join("hello.txt"), "line1\nline2\n").unwrap();
        fs::write(Path::new(&p2.workdir).join("new_file.txt"), "hello world\n").unwrap();
        let diff = get_diff(&p2.workdir, p2.base_branch.as_deref(), &p2.isolation_type).unwrap();
        assert!(diff.is_git_repo);
        assert_eq!(diff.files.len(), 2);
        assert!(diff.total_additions >= 2);
        assert!(diff.raw_diff.contains("line2"));
        assert!(diff.raw_diff.contains("hello world"));

        // 4. Merge worktree back to main
        let merge_res = merge_worktree(&repo_str, &p2.workdir, &br, "main", "parallel feature").unwrap();
        assert!(merge_res.success, "merge failed: {}", merge_res.message);
        let merged_content = fs::read_to_string(repo.join("new_file.txt")).unwrap();
        assert_eq!(merged_content, "hello world\n");

        // 5. Cleanup worktree + delete temp branch
        cleanup_worktree(&repo_str, &p2.workdir, Some(&br), true).unwrap();
        assert!(!Path::new(&p2.workdir).exists());

        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_truncate_utf8_safely_multibyte_chinese() {
        // Each Chinese char is 3 bytes; 300_001 bytes puts index 300_000 inside a multi-byte char
        let mut s = String::from("a");
        while s.len() < 305_000 {
            s.push_str("中文测试字符");
        }
        assert!(!s.is_char_boundary(300_000));
        truncate_utf8_safely(&mut s, 300_000);
        assert!(s.contains("已截断"));
    }

    #[test]
    fn test_slugify_distinct_non_ascii_names() {
        let a = slugify("前端项目", 24);
        let b = slugify("后端项目", 24);
        assert_ne!(a, b);
        assert!(a.starts_with("item-"));
        assert!(b.starts_with("item-"));
    }

    #[test]
    fn test_build_web_pr_url_github_gitlab_bitbucket_ssh_and_https() {
        // GitHub SSH & HTTPS
        assert_eq!(
            build_web_pr_url(
                "git@github.com:acme/agent-teams.git",
                "main",
                "agent/fix-auth-1234",
                "Fix auth & login"
            )
            .as_deref(),
            Some("https://github.com/acme/agent-teams/compare/main...agent/fix-auth-1234?expand=1&title=Fix%20auth%20%26%20login")
        );
        assert_eq!(
            build_web_pr_url(
                "https://ghp_secret@github.com/acme/agent-teams.git/",
                "main",
                "agent/pr-flow",
                "一键 PR"
            )
            .as_deref(),
            Some("https://github.com/acme/agent-teams/compare/main...agent/pr-flow?expand=1&title=%E4%B8%80%E9%94%AE%20PR")
        );
        // Credential must never leak
        let gh_url = build_web_pr_url(
            "https://user:supersecret@github.com/acme/repo.git",
            "main",
            "agent/x",
            "t",
        )
        .unwrap();
        assert!(!gh_url.contains("supersecret"));

        // GitLab SSH (nested group) & HTTPS with custom port
        assert_eq!(
            build_web_pr_url(
                "git@gitlab.com:org/sub/service.git",
                "develop",
                "agent/add-cache",
                "Add cache"
            )
            .as_deref(),
            Some("https://gitlab.com/org/sub/service/-/merge_requests/new?merge_request%5Bsource_branch%5D=agent%2Fadd-cache&merge_request%5Btarget_branch%5D=develop&merge_request%5Btitle%5D=Add%20cache")
        );
        assert_eq!(
            build_web_pr_url(
                "https://gitlab.corp.internal:8443/team/api.git",
                "main",
                "agent/feat",
                ""
            )
            .as_deref(),
            Some("https://gitlab.corp.internal:8443/team/api/-/merge_requests/new?merge_request%5Bsource_branch%5D=agent%2Ffeat&merge_request%5Btarget_branch%5D=main")
        );
        assert_eq!(
            build_web_pr_url(
                "ssh://git@gitlab.corp.internal:2222/team/api.git",
                "main",
                "agent/feat",
                "Title"
            )
            .as_deref(),
            Some("https://gitlab.corp.internal/team/api/-/merge_requests/new?merge_request%5Bsource_branch%5D=agent%2Ffeat&merge_request%5Btarget_branch%5D=main&merge_request%5Btitle%5D=Title")
        );

        // Bitbucket SSH & HTTPS
        assert_eq!(
            build_web_pr_url(
                "git@bitbucket.org:workspace/mobile-app.git",
                "main",
                "agent/ui-polish",
                "UI polish?"
            )
            .as_deref(),
            Some("https://bitbucket.org/workspace/mobile-app/pull-requests/new?source=agent%2Fui-polish&dest=main&t=1&title=UI%20polish%3F")
        );
        assert_eq!(
            build_web_pr_url(
                "https://alice@bitbucket.org/workspace/mobile-app.git",
                "main",
                "agent/ui-polish",
                "Fix"
            )
            .as_deref(),
            Some("https://bitbucket.org/workspace/mobile-app/pull-requests/new?source=agent%2Fui-polish&dest=main&t=1&title=Fix")
        );

        // Invalid / unsupported remotes or empty branches return None
        assert!(build_web_pr_url("https://git.example.org/org/repo.git", "main", "agent/a", "t").is_none());
        assert!(build_web_pr_url("/local/bare/repo.git", "main", "agent/a", "t").is_none());
        assert!(build_web_pr_url("file:///tmp/repo", "main", "agent/a", "t").is_none());
        assert!(build_web_pr_url("git@github.com:acme/repo.git", "", "agent/a", "t").is_none());
        assert!(build_web_pr_url("git@github.com:acme/repo.git", "main", "   ", "t").is_none());
    }

    #[test]
    fn test_push_branch_and_create_pr_safety_guards_and_worktree_commit() {
        let repo = init_temp_repo("agent-teams-pr-test");
        let repo_str = repo.to_string_lossy().to_string();

        // Prepare a bare local origin so push can be exercised without network
        let bare = std::env::temp_dir().join(format!(
            "agent-teams-pr-bare-{}.git",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&bare).unwrap();
        let bare_str = bare.to_string_lossy().to_string();
        assert!(git_cmd(&bare_str, &["init", "--bare"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["remote", "add", "origin", &bare_str])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["push", "-u", "origin", "main"])
            .unwrap()
            .status
            .success());

        // Reject protected / invalid branches
        for bad_branch in ["", "   ", "main", "MAIN", "master", "develop"] {
            let base = if bad_branch == "develop" { "develop" } else { "main" };
            assert!(
                push_branch_and_create_pr(&repo_str, base, bad_branch, "t", "b", false).is_err(),
                "expected branch {:?} to be rejected",
                bad_branch
            );
        }

        // Create worktree branch
        let wt_root = repo.with_extension("worktrees");
        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "aaaa1111-pr",
            "pr feature",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        // 0 commits ahead and clean worktree -> must fail cleanly
        let no_commits_err =
            push_branch_and_create_pr(&wt.workdir, "main", &br, "PR title", "body", false)
                .unwrap_err();
        assert!(
            no_commits_err.to_string().contains("没有新的提交改动")
                || no_commits_err.to_string().contains("no commits ahead")
        );

        // Add uncommitted change ONLY inside worktree; push succeeds against bare origin,
        // then fails only at URL synthesis because bare origin is a local filesystem path.
        fs::write(Path::new(&wt.workdir).join("pr_file.txt"), "hello pr\n").unwrap();
        let res = push_branch_and_create_pr(&wt.workdir, "main", &br, "feat: add pr file", "body", false);
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("已推送至 origin"));
        // Verify branch was pushed to bare remote and main repo stayed clean
        let remote_ref = format!("refs/heads/{}", br);
        assert!(git_cmd(&bare_str, &["rev-parse", "--verify", &remote_ref])
            .unwrap()
            .status
            .success());
        assert!(!is_dirty(&wt.workdir));
        assert!(!is_dirty(&repo_str));

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }

    #[test]
    fn test_merge_worktree_leaves_worktree_uncommitted_when_main_repo_is_dirty() {
        let repo = init_temp_repo("agent-teams-dirty-main-merge");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "55556666-cccc",
            "dirty main test",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        let wt_head_before = String::from_utf8_lossy(
            &git_cmd(&wt.workdir, &["rev-parse", "HEAD"]).unwrap().stdout,
        )
        .trim()
        .to_string();

        // Make uncommitted changes in worktree
        fs::write(Path::new(&wt.workdir).join("feature.txt"), "wip code\n").unwrap();
        assert!(is_dirty(&wt.workdir));

        // Dirty the main repository
        fs::write(repo.join("local_edit.txt"), "uncommitted main edit\n").unwrap();
        assert!(is_dirty(&repo_str));

        // Merge MUST fail cleanly without creating any auto-commit in the worktree
        let res = merge_worktree(&repo_str, &wt.workdir, &br, "main", "dirty main test").unwrap();
        assert!(!res.success);
        assert!(is_dirty(&wt.workdir), "worktree changes should remain uncommitted");

        let wt_head_after = String::from_utf8_lossy(
            &git_cmd(&wt.workdir, &["rev-parse", "HEAD"]).unwrap().stdout,
        )
        .trim()
        .to_string();
        assert_eq!(
            wt_head_before, wt_head_after,
            "merge_worktree must not auto-commit worktree when main repo is dirty"
        );

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_cleanup_worktree_does_not_swallow_locked_worktree_failure() {
        let repo = init_temp_repo("agent-teams-locked-wt");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "77778888-dddd",
            "locked wt",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        // Lock the worktree so `git worktree remove --force` (single -f) refuses removal
        assert!(git_cmd(&repo_str, &["worktree", "lock", &wt.workdir])
            .unwrap()
            .status
            .success());

        let err = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        assert!(
            err.is_err(),
            "cleanup_worktree must surface git worktree remove failure"
        );
        assert!(
            Path::new(&wt.workdir).exists(),
            "cleanup_worktree must NOT rm -rf a directory that failed to unregister"
        );

        // Unlock and clean up cleanly
        assert!(git_cmd(&repo_str, &["worktree", "unlock", &wt.workdir])
            .unwrap()
            .status
            .success());
        cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true).unwrap();
        assert!(!Path::new(&wt.workdir).exists());

        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_extract_github_owner_and_push_current_branch_to_local_bare_remote() {
        assert_eq!(
            extract_github_owner("https://github.com/sj719045032/agent-teams.git"),
            Some(("github.com".to_string(), "sj719045032".to_string()))
        );
        assert_eq!(
            extract_github_owner("git@github.com:tinystone007/demo.git"),
            Some(("github.com".to_string(), "tinystone007".to_string()))
        );
        assert_eq!(
            extract_github_owner("https://gitlab.com/team/repo.git"),
            None
        );

        let repo = init_temp_repo("agent-teams-push-local");
        let bare = std::env::temp_dir().join(format!(
            "agent-teams-push-bare-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&bare).unwrap();
        assert!(Command::new("git")
            .args(["init", "--bare"])
            .current_dir(&bare)
            .output()
            .unwrap()
            .status
            .success());

        let repo_str = repo.to_string_lossy().to_string();
        let bare_str = bare.to_string_lossy().to_string();
        assert!(git_cmd(&repo_str, &["remote", "add", "origin", &bare_str])
            .unwrap()
            .status
            .success());

        // Dirty repo must be rejected safely without silent auto-commit
        fs::write(repo.join("untracked.txt"), "dirty").unwrap();
        assert!(push_current_branch(&repo_str).is_err());
        fs::remove_file(repo.join("untracked.txt")).unwrap();

        // Clean repo pushes cleanly and second call detects already synced (0 commits)
        let first = push_current_branch(&repo_str).unwrap();
        assert_eq!(first.remote_name, "origin");
        assert!(first.pushed_commits >= 1);

        let second = push_current_branch(&repo_str).unwrap();
        assert_eq!(second.pushed_commits, 0);

        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }

    #[test]
    fn test_conventional_branch_naming_prefixes_and_short_id() {
        assert_eq!(
            build_feature_branch_name("OAuth login", None, "a3b29999-1111"),
            "feat/oauth-login-a3b2"
        );
        assert_eq!(
            build_feature_branch_name("Update README", None, "127d8888-2222"),
            "docs/update-readme-127d"
        );
        assert_eq!(
            build_feature_branch_name("Fix auth crash on startup", None, "deadbeef-3333"),
            "fix/fix-auth-crash-on-startu-dead"
        );
        assert_eq!(
            build_feature_branch_name("Slim down App.tsx", None, "cafe0001-4444"),
            "refactor/slim-down-app-tsx-cafe"
        );
        assert_eq!(
            build_feature_branch_name("Add unit tests for git", None, "9876abcd-5555"),
            "test/add-unit-tests-for-git-9876"
        );
        assert_eq!(
            build_feature_branch_name("Bump CI build deps", None, "f00d1234-6666"),
            "chore/bump-ci-build-deps-f00d"
        );
        // Explicit conventional prefix does not duplicate itself
        assert_eq!(
            build_feature_branch_name("fix(auth): token expiry", None, "abcd9999"),
            "fix/token-expiry-abcd"
        );
        // Chinese intent detection + prompt fallback
        assert!(build_feature_branch_name("修复登录报错", None, "11223344").starts_with("fix/"));
        assert!(build_feature_branch_name("重构状态管理", None, "11223344").starts_with("refactor/"));
        assert!(build_feature_branch_name("更新项目文档", None, "11223344").starts_with("docs/"));
        assert!(
            build_feature_branch_name("登录流程", Some("请修复 OAuth 回调报错"), "11223344")
                .starts_with("fix/")
        );
        // Ensure substring traps do not misclassify ("prefix" != "fix", "decision" != "ci")
        assert!(build_feature_branch_name("Branch prefix decision", None, "aaaa1111").starts_with("feat/"));
        assert!(!build_feature_branch_name("OAuth login", None, "a3b29999").contains("agent/"));
    }

    #[test]
    fn test_detect_default_base_branch_and_inspect_git_context() {
        // 1. Repo with `master` as sole branch (no remote) -> detects `master`
        let repo = std::env::temp_dir().join(format!("agent-teams-master-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&repo).unwrap();
        let repo_str = repo.to_string_lossy().to_string();
        assert!(git_cmd(&repo_str, &["init", "-b", "master"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["config", "user.email", "test@local"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["config", "user.name", "Test"]).unwrap().status.success());
        fs::write(repo.join("a.txt"), "hello\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "init"]).unwrap().status.success());

        assert_eq!(detect_default_base_branch(&repo_str), "master");

        // Local-only repo context: has_remote = false, default_base_branch = master
        let local_ctx = inspect_git_context(&repo_str, Some("feat/my-task-1234"), Some("master"), None);
        assert!(!local_ctx.has_remote);
        assert_eq!(local_ctx.default_base_branch, "master");
        assert_eq!(local_ctx.target_branches, vec!["master".to_string()]);
        assert_eq!(local_ctx.pr_state, None);

        // 2. Add bare remote with `origin/HEAD -> origin/develop` + extra branches + legacy agent/*
        let bare = std::env::temp_dir().join(format!("agent-teams-ctx-bare-{}.git", uuid::Uuid::new_v4()));
        fs::create_dir_all(&bare).unwrap();
        let bare_str = bare.to_string_lossy().to_string();
        assert!(git_cmd(&bare_str, &["init", "--bare"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["remote", "add", "origin", &bare_str]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "develop"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "release/v1"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "agent/legacy-1234"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "feat/current-ab12"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["push", "origin", "master", "develop", "release/v1"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/develop"]).unwrap().status.success());

        // origin/HEAD wins over current branch `master`
        assert_eq!(detect_default_base_branch(&repo_str), "develop");

        let ctx = inspect_git_context(
            &repo_str,
            Some("feat/current-ab12"),
            Some("master"),
            None,
        );
        assert!(ctx.has_remote);
        assert_eq!(ctx.default_base_branch, "develop");
        assert_eq!(ctx.target_branches[0], "master");
        assert_eq!(ctx.target_branches[1], "develop");
        assert!(ctx.target_branches.contains(&"release/v1".to_string()));
        assert!(!ctx.target_branches.contains(&"feat/current-ab12".to_string()));
        assert!(!ctx.target_branches.contains(&"agent/legacy-1234".to_string()));
        assert!(!ctx.target_branches.contains(&"HEAD".to_string()));
        assert!(ctx.target_branches.len() <= 15);

        // PR state JSON parsing helper
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"OPEN"}"#).as_deref(), Some("open"));
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"MERGED"}"#).as_deref(), Some("merged"));
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"CLOSED"}"#).as_deref(), Some("closed"));
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"UNKNOWN"}"#), None);
        assert_eq!(parse_gh_pr_state_json(b"not-json"), None);

        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }

    #[test]
    fn test_push_worktree_branch_update_commits_and_pushes_safely() {
        let repo = init_temp_repo("agent-teams-pr-update-test");
        let repo_str = repo.to_string_lossy().to_string();

        let bare = std::env::temp_dir().join(format!(
            "agent-teams-pr-update-bare-{}.git",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&bare).unwrap();
        let bare_str = bare.to_string_lossy().to_string();
        assert!(git_cmd(&bare_str, &["init", "--bare"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["remote", "add", "origin", &bare_str]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["push", "-u", "origin", "main"]).unwrap().status.success());

        // Reject main/master/base branches
        assert!(push_worktree_branch_update(&repo_str, "main", "main", None).is_err());
        assert!(push_worktree_branch_update(&repo_str, "main", "master", None).is_err());

        let unique_id = uuid::Uuid::new_v4().to_string();
        let wt_root = repo.with_extension("worktrees");
        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            &unique_id,
            "Add PR update flow",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        // 1. Dirty worktree with explicit commit message -> commits & pushes
        fs::write(Path::new(&wt.workdir).join("iter1.txt"), "round 1\n").unwrap();
        let res1 = push_worktree_branch_update(&wt.workdir, "main", &br, Some("fix: address review")).unwrap();
        assert_eq!(res1.branch_name, br);
        assert_eq!(res1.remote_name, "origin");
        assert!(res1.pushed_commits >= 1);
        assert!(!is_dirty(&wt.workdir));
        assert!(!is_dirty(&repo_str));

        let last_msg = String::from_utf8_lossy(
            &git_cmd(&wt.workdir, &["log", "-1", "--pretty=%s"]).unwrap().stdout,
        )
        .trim()
        .to_string();
        assert_eq!(last_msg, "fix: address review");

        // 2. Clean & synced worktree -> returns 0 pushed_commits cleanly
        let res2 = push_worktree_branch_update(&wt.workdir, "main", &br, None).unwrap();
        assert_eq!(res2.pushed_commits, 0);

        // 3. Dirty worktree with blank commit message -> uses fallback "Update PR changes"
        fs::write(Path::new(&wt.workdir).join("iter2.txt"), "round 2\n").unwrap();
        let res3 = push_worktree_branch_update(&wt.workdir, "main", &br, Some("   ")).unwrap();
        assert_eq!(res3.pushed_commits, 1);
        let fallback_msg = String::from_utf8_lossy(
            &git_cmd(&wt.workdir, &["log", "-1", "--pretty=%s"]).unwrap().stdout,
        )
        .trim()
        .to_string();
        assert_eq!(fallback_msg, "Update PR changes");

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }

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

    #[cfg(unix)]
    #[test]
    fn test_init_script_does_not_deadlock_on_verbose_output() {
        let dir = std::env::temp_dir().join(format!("agent-teams-init-pipe-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let dir_str = dir.to_string_lossy().to_string();
        // Emit >128 KiB on both stdout and stderr (well over macOS/Linux 64 KiB pipe buffers).
        let script = "yes 'stdout-line-0123456789' | head -n 6000; yes 'stderr-line-0123456789' | head -n 6000 >&2";
        let started = Instant::now();
        let warn = run_worktree_init_script(
            script,
            &dir_str,
            &dir_str,
            Duration::from_secs(5),
            None,
        );
        assert!(warn.is_none(), "expected verbose init_script to succeed, got: {:?}", warn);
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "init_script took too long and may have stalled on pipe buffers"
        );
        let _ = fs::remove_dir_all(&dir);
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
}

