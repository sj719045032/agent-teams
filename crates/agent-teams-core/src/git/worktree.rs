//! Git worktree planning, creation, startup repair, init scripts, merge, and cleanup.

use super::cache::{
    caches_root_for_worktrees_root, cleanup_worktree_shared_links, default_caches_root,
    prepare_worktree_shared_caches,
};
use super::naming::{build_feature_branch_name, is_auto_feature_branch, slugify};
use super::remote::inspect_github_pr_info;
use super::{
    branch_exists, current_branch, detect_baseline_branch, detect_default_base_branch, git_cmd,
    head_commit_sha, is_dirty, is_git_repo,
};
use crate::models::{
    data_dir, MergeResult, RemotePrInfo, WorktreeCleanupBlockReason, WorktreeCleanupSafeReason,
    WorktreeCleanupSafety, ISOLATION_DIRECT, ISOLATION_MAIN_BRANCH, ISOLATION_WORKTREE,
};
use anyhow::{anyhow, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkdirPlan {
    pub isolation_type: String, // main_branch | worktree | direct
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    /// Explicit Git start-point ref for `git worktree add -b <branch> <workdir> <start_point>`
    /// (prevents backed-off worktrees from branching off an occupying main-directory feature branch).
    pub start_point: Option<String>,
    pub needs_materialization: bool,
}

pub struct PreparedWorkdir {
    pub isolation_type: String, // main_branch | worktree | direct
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    pub init_warning: Option<String>,
}

fn build_unique_feature_branch_name(
    project_path: &str,
    task_title: &str,
    task_prompt: Option<&str>,
    task_id: &str,
) -> String {
    let base_name = build_feature_branch_name(task_title, task_prompt, task_id);
    let mut candidate = base_name.clone();
    let mut suffix = 2u32;
    while branch_exists(project_path, &candidate) {
        candidate = format!("{}-{}", base_name, suffix);
        suffix += 1;
        if suffix > 99 {
            let extra: String = uuid::Uuid::new_v4().to_string().chars().take(6).collect();
            candidate = format!("{}-{}", base_name, extra);
            break;
        }
    }
    candidate
}

/// Unified occupancy-based workspace allocator (`AGENTS.md §1.1, §1.2`):
/// - All writable Git development tasks are uniformly allocated as "workspace + new feature branch":
///   1. When the main repository directory is unoccupied (`!main_dir_occupied`), completely clean
///      (`git status --porcelain` empty), and currently checked out on the repository's baseline
///      branch (`current_branch == detect_baseline_branch`), allocates `ISOLATION_MAIN_BRANCH`
///      directly in `project_path` on a fresh feature branch.
///   2. Otherwise (main directory occupied, dirty, detached HEAD, or checked out on a non-baseline
///      branch), automatically backs off to an isolated Git `worktree` (`ISOLATION_WORKTREE`).
///      When backing off due to main-directory occupancy, explicitly anchors `base_branch` and
///      `start_point` to the baseline branch so sibling tasks never inherit each other's commits.
/// - Only explicit `read_only_unbranched` roles (e.g. cross-repo read-only reviewers mounting peer
///   worktrees), non-Git directories, or unborn repositories with zero commits stay unbranched
///   (`ISOLATION_DIRECT`).
#[allow(clippy::too_many_arguments)]
pub fn plan_unified_workdir_in_root(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    task_prompt: Option<&str>,
    main_dir_occupied: bool,
    occupied_base_branch: Option<&str>,
    read_only_unbranched: bool,
    worktrees_root: &Path,
) -> Result<WorkdirPlan> {
    if !Path::new(project_path).exists() {
        return Err(anyhow!("项目目录不存在: {}", project_path));
    }

    if !is_git_repo(project_path) {
        return Ok(WorkdirPlan {
            isolation_type: ISOLATION_DIRECT.to_string(),
            workdir: project_path.to_string(),
            branch_name: None,
            base_branch: None,
            start_point: None,
            needs_materialization: false,
        });
    }

    let cur_branch = current_branch(project_path);
    let fallback_base = cur_branch
        .clone()
        .unwrap_or_else(|| detect_default_base_branch(project_path));

    if read_only_unbranched {
        return Ok(WorkdirPlan {
            isolation_type: ISOLATION_DIRECT.to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(fallback_base.clone()),
            base_branch: Some(fallback_base),
            start_point: None,
            needs_materialization: false,
        });
    }

    // Ensure repo has at least one commit before creating a feature branch or worktree.
    let has_head = git_cmd(project_path, &["rev-parse", "--verify", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_head {
        return Ok(WorkdirPlan {
            isolation_type: ISOLATION_DIRECT.to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(fallback_base.clone()),
            base_branch: Some(fallback_base),
            start_point: None,
            needs_materialization: false,
        });
    }

    let baseline = detect_baseline_branch(project_path);
    let is_clean = check_worktree_clean_fast(project_path) == Ok(true);
    let on_baseline = cur_branch.is_some() && cur_branch == baseline;

    let branch_name =
        build_unique_feature_branch_name(project_path, task_title, task_prompt, task_id);

    if !main_dir_occupied && is_clean && on_baseline {
        let base_branch = baseline.unwrap_or(fallback_base);
        return Ok(WorkdirPlan {
            isolation_type: ISOLATION_MAIN_BRANCH.to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(branch_name),
            base_branch: Some(base_branch),
            start_point: None,
            needs_materialization: false,
        });
    }

    // Back off to isolated worktree.
    let (base_branch, start_point) = if main_dir_occupied {
        let resolved_base = occupied_base_branch
            .map(str::trim)
            .filter(|b| !b.is_empty() && branch_exists(project_path, b))
            .map(str::to_string)
            .or_else(|| baseline.filter(|b| branch_exists(project_path, b)))
            .unwrap_or_else(|| detect_default_base_branch(project_path));
        let sp = if branch_exists(project_path, &resolved_base) {
            resolved_base.clone()
        } else {
            "HEAD".to_string()
        };
        (resolved_base, Some(sp))
    } else {
        (fallback_base, Some("HEAD".to_string()))
    };

    let short_id: String = task_id.chars().take(8).collect();
    let proj_slug = slugify(project_name, 24);
    let base_dir: PathBuf = worktrees_root.join(&proj_slug);
    let mut wt_path = base_dir.join(&short_id);
    let mut dir_suffix = 2u32;
    while wt_path.exists() {
        wt_path = base_dir.join(format!("{}-{}", short_id, dir_suffix));
        dir_suffix += 1;
        if dir_suffix > 99 {
            let extra: String = uuid::Uuid::new_v4().to_string().chars().take(6).collect();
            wt_path = base_dir.join(format!("{}-{}", short_id, extra));
            break;
        }
    }
    let wt_path_str = wt_path.to_string_lossy().to_string();

    Ok(WorkdirPlan {
        isolation_type: ISOLATION_WORKTREE.to_string(),
        workdir: wt_path_str,
        branch_name: Some(branch_name),
        base_branch: Some(base_branch),
        start_point,
        needs_materialization: true,
    })
}

/// Checks out a new feature branch in the project's main repository directory (called under
/// `project_git_lock` when `plan_unified_workdir_in_root` allocates `ISOLATION_MAIN_BRANCH`).
pub fn checkout_main_branch_workspace(project_path: &str, branch_name: &str) -> Result<()> {
    let br = branch_name.trim();
    if br.is_empty() || br.starts_with('-') {
        return Err(anyhow!("无效的特性分支名: {:?}", branch_name));
    }
    let out = git_cmd(project_path, &["checkout", "-b", br])?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("在主目录创建并切换特性分支 {} 失败: {}", br, stderr));
    }
    Ok(())
}

/// Fast, read-only workspace planning without running `git worktree add` or `init_script`.
/// Computes deterministic worktree path under `worktrees_root` and conventional feature branch
/// name so task insertion and MCP responses never block on slow filesystem/script setup.
#[allow(clippy::too_many_arguments)]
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
    match requested_isolation {
        "direct" => plan_unified_workdir_in_root(
            project_path,
            project_name,
            task_id,
            task_title,
            task_prompt,
            false,
            None,
            true,
            worktrees_root,
        ),
        "worktree" => plan_unified_workdir_in_root(
            project_path,
            project_name,
            task_id,
            task_title,
            task_prompt,
            true,
            None,
            false,
            worktrees_root,
        ),
        _ => plan_unified_workdir_in_root(
            project_path,
            project_name,
            task_id,
            task_title,
            task_prompt,
            running_tasks_count > 0,
            None,
            false,
            worktrees_root,
        ),
    }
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

    let start_point = plan
        .start_point
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('-'))
        .unwrap_or("HEAD");

    let out = git_cmd(
        project_path,
        &[
            "worktree",
            "add",
            "-b",
            branch_name,
            &plan.workdir,
            start_point,
        ],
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
    run_worktree_init_script_with_env(script, workdir, project_path, timeout, cancel_flag, None)
}

/// Variant of [`run_worktree_init_script`] that also injects extra worktree build-cache
/// environment variables (e.g. `CARGO_TARGET_DIR`, `BATON_WORKTREE_CACHE_DIR`).
pub fn run_worktree_init_script_with_env(
    script: &str,
    workdir: &str,
    project_path: &str,
    timeout: Duration,
    cancel_flag: Option<&AtomicBool>,
    extra_env: Option<&BTreeMap<String, String>>,
) -> Option<String> {
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return None;
    }
    run_init_script_with_timeout(
        trimmed,
        Path::new(workdir),
        project_path,
        timeout,
        cancel_flag,
        extra_env,
    )
}

#[allow(clippy::too_many_arguments)]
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

    let mut prepared = if plan.isolation_type == ISOLATION_MAIN_BRANCH {
        if let Some(ref br) = plan.branch_name {
            checkout_main_branch_workspace(project_path, br)?;
        }
        PreparedWorkdir {
            isolation_type: plan.isolation_type.clone(),
            workdir: plan.workdir.clone(),
            branch_name: plan.branch_name.clone(),
            base_branch: plan.base_branch.clone(),
            init_warning: None,
        }
    } else {
        create_worktree_dir(project_path, &plan)?
    };
    if plan.needs_materialization {
        let caches_root = caches_root_for_worktrees_root(worktrees_root);
        let cache_report =
            prepare_worktree_shared_caches(project_path, &prepared.workdir, &caches_root, None);
        if let Some(script) = init_script {
            prepared.init_warning = run_worktree_init_script_with_env(
                script,
                &prepared.workdir,
                project_path,
                Duration::from_secs(60),
                None,
                Some(&cache_report.injected_env),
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

#[allow(clippy::too_many_arguments)]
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

    let mut prepared = if plan.isolation_type == ISOLATION_MAIN_BRANCH {
        if let Some(ref br) = plan.branch_name {
            checkout_main_branch_workspace(project_path, br)?;
        }
        PreparedWorkdir {
            isolation_type: plan.isolation_type.clone(),
            workdir: plan.workdir.clone(),
            branch_name: plan.branch_name.clone(),
            base_branch: plan.base_branch.clone(),
            init_warning: None,
        }
    } else {
        create_worktree_dir(project_path, &plan)?
    };
    if plan.needs_materialization {
        let caches_root = default_caches_root();
        let cache_report =
            prepare_worktree_shared_caches(project_path, &prepared.workdir, &caches_root, None);
        if let Some(script) = init_script {
            prepared.init_warning = run_worktree_init_script_with_env(
                script,
                &prepared.workdir,
                project_path,
                Duration::from_secs(60),
                None,
                Some(&cache_report.injected_env),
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
    extra_env: Option<&BTreeMap<String, String>>,
) -> Option<String> {
    if cancel_flag.map(|f| f.load(Ordering::SeqCst)).unwrap_or(false) {
        return Some("init_script 已因任务取消而跳过".to_string());
    }

    let mut cmd = crate::shell_env::build_std_shell_command(script, wt_path);
    if let Some(env_map) = extra_env {
        cmd.envs(env_map);
    }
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

/// Returns `true` if `ancestor_sha` equals `descendant_sha` or is a strict git ancestor of it.
pub fn is_commit_ancestor(repo_dir: &str, ancestor_sha: &str, descendant_sha: &str) -> bool {
    let anc = ancestor_sha.trim();
    let desc = descendant_sha.trim();
    if anc.is_empty() || desc.is_empty() {
        return false;
    }
    if anc.eq_ignore_ascii_case(desc) {
        return true;
    }
    git_cmd(repo_dir, &["merge-base", "--is-ancestor", anc, desc])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Evaluates whether `HEAD` is an ancestor of `base_branch` using a single 1ms local git call
/// (`git merge-base --is-ancestor HEAD <base_branch>`).
/// Returns `false` (Fail-Closed) when `base_branch` is missing, empty, starts with `-`, or git fails.
fn is_head_ancestor_of_base(workdir: &str, base_branch: Option<&str>) -> bool {
    let Some(base) = base_branch
        .map(str::trim)
        .filter(|b| !b.is_empty() && !b.starts_with('-'))
    else {
        return false;
    };
    git_cmd(workdir, &["merge-base", "--is-ancestor", "HEAD", base])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Checks working-tree cleanliness via a single `git status --porcelain` call (1ms):
/// - `Ok(true)`: valid git worktree with zero staged/unstaged/untracked changes.
/// - `Ok(false)`: valid git worktree with dirty/untracked changes.
/// - `Err(())`: not a valid git worktree or git execution failed (Fail-Closed).
fn check_worktree_clean_fast(workdir: &str) -> std::result::Result<bool, ()> {
    let out = git_cmd(workdir, &["status", "--porcelain"]).map_err(|_| ())?;
    if !out.status.success() {
        return Err(());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// Unified 2ms pure-local worktree cleanup safety formula (zero `get_diff`, zero `git add -A`,
/// zero synchronous `gh` network calls):
///
/// Safe to clean ⟺
/// 1. Worktree directory is already missing, OR:
///    a. `git status --porcelain` succeeds and stdout is empty (1ms), AND
///    b. Commits are safely landed (1ms), satisfying either:
///       - Remote squash/rebase merge confirmed by background `PrSyncService`:
///         `merged_pr_head_sha` is present AND `git rev-parse HEAD == merged_pr_head_sha`, OR
///       - Local ancestor check:
///         `git merge-base --is-ancestor HEAD <base_branch> == 0`
///         (naturally covers 0-commit worktrees, FF merges, and `--no-ff` merges).
///
/// Strictly Fail-Closed on missing/invalid `base_branch`, non-git directories, or git errors.
pub fn is_worktree_safe_to_clean_local(
    workdir: &str,
    base_branch: Option<&str>,
    merged_pr_head_sha: Option<&str>,
) -> bool {
    let wt_path = Path::new(workdir);
    if !wt_path.exists() {
        return true;
    }
    match check_worktree_clean_fast(workdir) {
        Ok(true) => {}
        Ok(false) | Err(()) => return false,
    }
    if let Some(expected_sha) = merged_pr_head_sha
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if head_commit_sha(wt_path)
            .ok()
            .is_some_and(|local_head| local_head.eq_ignore_ascii_case(expected_sha))
        {
            return true;
        }
    }
    is_head_ancestor_of_base(workdir, base_branch)
}

/// Pure Step-5 remote PR safety evaluation using an already-verified clean local `HEAD`.
fn evaluate_remote_pr_safety(
    workdir: &str,
    local_head: Option<String>,
    remote_pr: Option<&RemotePrInfo>,
) -> WorktreeCleanupSafety {
    let pr_url = remote_pr.and_then(|p| p.url.clone());
    let pr_state = remote_pr.map(|p| p.state.clone());

    match remote_pr {
        Some(pr) if pr.state == "merged" => {
            match (local_head.as_deref(), pr.head_ref_oid.as_deref()) {
                (Some(local), Some(pr_head)) if is_commit_ancestor(workdir, local, pr_head) => {
                    WorktreeCleanupSafety {
                        safe: true,
                        safe_reason: Some(WorktreeCleanupSafeReason::PrMerged),
                        block_reason: None,
                        detail: "关联 PR 已合入主分支，且本地工作区干净、无合入后新增提交，可安全清理。"
                            .to_string(),
                        pr_url: pr.url.clone(),
                        pr_state: Some(pr.state.clone()),
                        verified_head_sha: Some(local.to_string()),
                    }
                }
                (Some(_), Some(_)) => WorktreeCleanupSafety {
                    safe: false,
                    safe_reason: None,
                    block_reason: Some(WorktreeCleanupBlockReason::LocalCommitsAfterPrMerge),
                    detail: "关联 PR 已合入，但本地分支在 PR 合入后存在新的未推送提交，已保留 Worktree。"
                        .to_string(),
                    pr_url: pr.url.clone(),
                    pr_state: Some(pr.state.clone()),
                    verified_head_sha: local_head,
                },
                _ => WorktreeCleanupSafety {
                    safe: false,
                    safe_reason: None,
                    block_reason: Some(WorktreeCleanupBlockReason::UnmergedChanges),
                    detail: "无法核验 PR 合入提交 SHA（headRefOid 缺失），按安全底线保留 Worktree。"
                        .to_string(),
                    pr_url: pr.url.clone(),
                    pr_state: Some(pr.state.clone()),
                    verified_head_sha: local_head,
                },
            }
        }
        Some(pr) if pr.state == "open" => WorktreeCleanupSafety {
            safe: false,
            safe_reason: None,
            block_reason: Some(WorktreeCleanupBlockReason::PrStillOpen),
            detail: "关联 PR 仍在审核中（open），尚未合入，已保留 Worktree。".to_string(),
            pr_url: pr.url.clone(),
            pr_state: Some(pr.state.clone()),
            verified_head_sha: local_head,
        },
        Some(pr) if pr.state == "closed" => WorktreeCleanupSafety {
            safe: false,
            safe_reason: None,
            block_reason: Some(WorktreeCleanupBlockReason::PrClosedUnmerged),
            detail: "关联 PR 已关闭但未合入，已保留 Worktree 等待人工确认。".to_string(),
            pr_url: pr.url.clone(),
            pr_state: Some(pr.state.clone()),
            verified_head_sha: local_head,
        },
        _ => WorktreeCleanupSafety {
            safe: false,
            safe_reason: None,
            block_reason: Some(WorktreeCleanupBlockReason::UnmergedChanges),
            detail: "Worktree 存在未合并改动且未检测到已合入的远端 PR，已保留现场。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: local_head,
        },
    }
}

/// Pure local safety check for releasing an in-place `ISOLATION_MAIN_BRANCH` workspace
/// (switches main repo back to `base_branch` and optionally deletes the feature branch):
/// - If main repo is still checked out on `branch_name`: must be clean (`git status --porcelain`
///   empty) AND either `HEAD == merged_pr_head_sha` or `HEAD` is an ancestor of `base_branch`.
/// - If user already switched main repo away from `branch_name` (e.g. manually checked out `main`
///   and merged): safe if `branch_name` no longer exists OR `refs/heads/<branch_name>` is an
///   ancestor of `base_branch` or matches `merged_pr_head_sha`.
/// - Strictly Fail-Closed on non-git dirs, missing/invalid `base_branch`, or git errors.
pub fn is_main_branch_workspace_safe_to_clean_local(
    project_path: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    merged_pr_head_sha: Option<&str>,
) -> bool {
    let repo_path = Path::new(project_path);
    if !repo_path.exists() {
        return true;
    }
    if !is_git_repo(project_path) {
        return false;
    }
    let trimmed_branch = branch_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('-'));
    let cur = current_branch(project_path);

    if trimmed_branch.is_some() && cur.as_deref() == trimmed_branch {
        return is_worktree_safe_to_clean_local(project_path, base_branch, merged_pr_head_sha);
    }

    // Main directory is already on another branch (e.g. user manually switched back to `base_branch`).
    let Some(br) = trimmed_branch else {
        return true;
    };
    if !branch_exists(project_path, br) {
        return true;
    }
    let ref_name = format!("refs/heads/{}", br);
    let Ok(out) = git_cmd(project_path, &["rev-parse", "--verify", &ref_name]) else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let branch_sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if branch_sha.is_empty() {
        return false;
    }
    if let Some(expected_sha) = merged_pr_head_sha
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if branch_sha.eq_ignore_ascii_case(expected_sha) {
            return true;
        }
    }
    let Some(base) = base_branch
        .map(str::trim)
        .filter(|b| !b.is_empty() && !b.starts_with('-'))
    else {
        return false;
    };
    is_commit_ancestor(project_path, &branch_sha, base)
}

/// Unified local cleanup safety check dispatching between `ISOLATION_MAIN_BRANCH` and
/// `ISOLATION_WORKTREE` workspaces.
pub fn is_workspace_safe_to_clean_local(
    isolation_type: &str,
    workdir: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    merged_pr_head_sha: Option<&str>,
) -> bool {
    if isolation_type == ISOLATION_MAIN_BRANCH {
        is_main_branch_workspace_safe_to_clean_local(
            workdir,
            branch_name,
            base_branch,
            merged_pr_head_sha,
        )
    } else {
        is_worktree_safe_to_clean_local(workdir, base_branch, merged_pr_head_sha)
    }
}

/// Unified cleanup safety evaluation supporting both `ISOLATION_WORKTREE` and `ISOLATION_MAIN_BRANCH`.
pub fn evaluate_workspace_cleanup_safety_with_pr(
    isolation_type: &str,
    workdir: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    has_live_peer_sharing: bool,
    remote_pr: Option<&RemotePrInfo>,
) -> WorktreeCleanupSafety {
    if isolation_type != ISOLATION_MAIN_BRANCH {
        return evaluate_worktree_cleanup_safety_with_pr(
            workdir,
            base_branch,
            has_live_peer_sharing,
            remote_pr,
        );
    }

    let pr_url = remote_pr.and_then(|p| p.url.clone());
    let pr_state = remote_pr.map(|p| p.state.clone());

    if has_live_peer_sharing {
        return WorktreeCleanupSafety {
            safe: false,
            safe_reason: None,
            block_reason: Some(WorktreeCleanupBlockReason::SharedWithActiveTask),
            detail: "仍有其他活跃任务共享该工作空间，已保留现场。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    }

    let repo_path = Path::new(workdir);
    if !repo_path.exists() {
        return WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::AlreadyMissing),
            block_reason: None,
            detail: "项目目录已不存在，可安全归档并释放占用记录。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    }

    if !is_git_repo(workdir) {
        return WorktreeCleanupSafety {
            safe: false,
            safe_reason: None,
            block_reason: Some(WorktreeCleanupBlockReason::NotAGitRepo),
            detail: "目录不是有效的 Git 仓库，已保留现场避免误操作。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    }

    let trimmed_branch = branch_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('-'));
    let cur = current_branch(workdir);

    // If main dir is still checked out on this task's feature branch, enforce exact cleanliness + HEAD check.
    if trimmed_branch.is_some() && cur.as_deref() == trimmed_branch {
        return evaluate_worktree_cleanup_safety_with_pr(
            workdir,
            base_branch,
            has_live_peer_sharing,
            remote_pr,
        );
    }

    // User already switched main dir away from `branch_name`: inspect the branch ref directly.
    let Some(br) = trimmed_branch else {
        return WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::NoUnmergedChanges),
            block_reason: None,
            detail: "主目录未绑定特性分支，可安全释放占用记录。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    };
    if !branch_exists(workdir, br) {
        return WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::NoUnmergedChanges),
            block_reason: None,
            detail: format!("特性分支 {} 已不存在，可安全释放主目录占用记录。", br),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    }

    let ref_name = format!("refs/heads/{}", br);
    let branch_sha = git_cmd(workdir, &["rev-parse", "--verify", &ref_name])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    if let (Some(ref sha), Some(base)) = (
        &branch_sha,
        base_branch
            .map(str::trim)
            .filter(|b| !b.is_empty() && !b.starts_with('-')),
    ) {
        if is_commit_ancestor(workdir, sha, base) {
            return WorktreeCleanupSafety {
                safe: true,
                safe_reason: Some(WorktreeCleanupSafeReason::NoUnmergedChanges),
                block_reason: None,
                detail: "特性分支已合入基线分支，可安全清理分支并释放占用记录。".to_string(),
                pr_url,
                pr_state,
                verified_head_sha: branch_sha,
            };
        }
    }

    evaluate_remote_pr_safety(workdir, branch_sha, remote_pr)
}

/// Unified on-demand cleanup safety check (with optional GitHub PR lookup) supporting both
/// `ISOLATION_WORKTREE` and `ISOLATION_MAIN_BRANCH`.
pub fn evaluate_workspace_cleanup_safety(
    isolation_type: &str,
    project_path: &str,
    workdir: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    pr_url: Option<&str>,
    has_live_peer_sharing: bool,
) -> WorktreeCleanupSafety {
    let local_verdict = evaluate_workspace_cleanup_safety_with_pr(
        isolation_type,
        workdir,
        branch_name,
        base_branch,
        has_live_peer_sharing,
        None,
    );
    if local_verdict.safe
        || !matches!(
            local_verdict.block_reason,
            Some(WorktreeCleanupBlockReason::UnmergedChanges)
        )
    {
        return local_verdict;
    }

    let repo_dir = if Path::new(project_path).exists() && is_git_repo(project_path) {
        project_path
    } else {
        workdir
    };
    let remote_pr = inspect_github_pr_info(repo_dir, branch_name, pr_url);
    evaluate_remote_pr_safety(workdir, local_verdict.verified_head_sha, remote_pr.as_ref())
}

/// Pure, deterministic worktree cleanup safety evaluator given optional remote PR metadata.
///
/// Enforces a strict Fail-Closed 5-step gate (zero `get_diff` calls):
/// 1. Active sibling sharing the same worktree -> blocked (`SharedWithActiveTask`).
/// 2. Missing worktree dir -> safe (`AlreadyMissing`).
/// 3. Non-git dir or dirty working tree (including untracked files) via 1ms `git status --porcelain` -> blocked.
/// 4. Local zero unmerged commits (`git merge-base --is-ancestor HEAD <base_branch> == 0`) -> safe (`NoUnmergedChanges`).
/// 5. Remote PR state `merged` AND local `HEAD` is ancestor of `pr.head_ref_oid` -> safe (`PrMerged`);
///    otherwise blocked (`LocalCommitsAfterPrMerge` / `PrStillOpen` / `PrClosedUnmerged` / `UnmergedChanges`).
pub fn evaluate_worktree_cleanup_safety_with_pr(
    workdir: &str,
    base_branch: Option<&str>,
    has_live_peer_sharing: bool,
    remote_pr: Option<&RemotePrInfo>,
) -> WorktreeCleanupSafety {
    let pr_url = remote_pr.and_then(|p| p.url.clone());
    let pr_state = remote_pr.map(|p| p.state.clone());

    if has_live_peer_sharing {
        return WorktreeCleanupSafety {
            safe: false,
            safe_reason: None,
            block_reason: Some(WorktreeCleanupBlockReason::SharedWithActiveTask),
            detail: "仍有其他活跃任务共享该 Worktree，已保留现场。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    }

    let wt_path = Path::new(workdir);
    if !wt_path.exists() {
        return WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::AlreadyMissing),
            block_reason: None,
            detail: "Worktree 目录已不存在，可安全归档并清理残留记录。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: None,
        };
    }

    match check_worktree_clean_fast(workdir) {
        Err(()) => {
            return WorktreeCleanupSafety {
                safe: false,
                safe_reason: None,
                block_reason: Some(WorktreeCleanupBlockReason::NotAGitRepo),
                detail: "目录不是有效的 Git Worktree，已保留现场避免误删。".to_string(),
                pr_url,
                pr_state,
                verified_head_sha: None,
            };
        }
        Ok(false) => {
            return WorktreeCleanupSafety {
                safe: false,
                safe_reason: None,
                block_reason: Some(WorktreeCleanupBlockReason::WorktreeDirty),
                detail: "Worktree 存在未提交或未跟踪的本地文件，已保留现场。".to_string(),
                pr_url,
                pr_state,
                verified_head_sha: None,
            };
        }
        Ok(true) => {}
    }

    let local_head = head_commit_sha(wt_path).ok();

    // Fast 1ms local path: clean worktree whose `HEAD` is already an ancestor of `base_branch`
    // (naturally covers 0-commit worktrees, FF merges, and `--no-ff` merges without `get_diff`).
    if is_head_ancestor_of_base(workdir, base_branch) {
        return WorktreeCleanupSafety {
            safe: true,
            safe_reason: Some(WorktreeCleanupSafeReason::NoUnmergedChanges),
            block_reason: None,
            detail: "本地工作区干净且相对基线分支无未合并改动，可安全清理。".to_string(),
            pr_url,
            pr_state,
            verified_head_sha: local_head,
        };
    }

    evaluate_remote_pr_safety(workdir, local_head, remote_pr)
}

/// Evaluates whether a task's isolated worktree is verified safe to remove, including an
/// on-demand GitHub PR lookup when local commits exist ahead of `base_branch`.
///
/// NOTE: Only intended for explicit remote verification (`cleanup_merged_worktrees`) or
/// background sync jobs — MUST NOT be invoked on synchronous interactive disband/delete paths
/// (use [`is_worktree_safe_to_clean_local`] with persisted `merged_pr_head_sha` instead).
/// Reuses the first-pass clean verdict and `local_head` without re-running local Git checks.
/// Must be called WITHOUT holding `project_git_lock`.
pub fn evaluate_worktree_cleanup_safety(
    project_path: &str,
    workdir: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    pr_url: Option<&str>,
    has_live_peer_sharing: bool,
) -> WorktreeCleanupSafety {
    let local_verdict = evaluate_worktree_cleanup_safety_with_pr(
        workdir,
        base_branch,
        has_live_peer_sharing,
        None,
    );
    if local_verdict.safe
        || !matches!(
            local_verdict.block_reason,
            Some(WorktreeCleanupBlockReason::UnmergedChanges)
        )
    {
        return local_verdict;
    }

    let repo_dir = if Path::new(project_path).exists() && is_git_repo(project_path) {
        project_path
    } else {
        workdir
    };
    let remote_pr = inspect_github_pr_info(repo_dir, branch_name, pr_url);
    evaluate_remote_pr_safety(workdir, local_verdict.verified_head_sha, remote_pr.as_ref())
}

/// Recreates a fresh isolated worktree from the project's latest `base_branch` (or `HEAD`)
/// for a previously cleaned worktree task (`isolation_type == "worktree_cleaned"`).
///
/// Generates a collision-free feature branch name and worktree path under `worktrees_root`
/// without mutating `.git/refs` with archive snapshots (zero repository pollution).
#[allow(clippy::too_many_arguments)]
pub fn recreate_worktree_from_base_in_root(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    task_prompt: Option<&str>,
    preferred_base_branch: Option<&str>,
    worktrees_root: &Path,
) -> Result<PreparedWorkdir> {
    if !Path::new(project_path).exists() || !is_git_repo(project_path) {
        return Err(anyhow!(
            "目标项目目录不存在或不是有效的 Git 仓库: {}",
            project_path
        ));
    }

    let _ = prune_worktrees(project_path);

    let resolved_base = preferred_base_branch
        .map(str::trim)
        .filter(|s| !s.is_empty() && branch_exists(project_path, s))
        .map(str::to_string)
        .unwrap_or_else(|| {
            current_branch(project_path)
                .unwrap_or_else(|| detect_default_base_branch(project_path))
        });

    let start_point = if branch_exists(project_path, &resolved_base) {
        resolved_base.as_str()
    } else {
        "HEAD"
    };

    let base_branch_name = build_feature_branch_name(task_title, task_prompt, task_id);
    let mut candidate_branch = base_branch_name.clone();
    let mut suffix = 2u32;
    while branch_exists(project_path, &candidate_branch) {
        candidate_branch = format!("{}-r{}", base_branch_name, suffix);
        suffix += 1;
        if suffix > 99 {
            let extra: String = uuid::Uuid::new_v4().to_string().chars().take(6).collect();
            candidate_branch = format!("{}-{}", base_branch_name, extra);
            break;
        }
    }

    let short_id: String = task_id.chars().take(8).collect();
    let proj_slug = slugify(project_name, 24);
    let bucket_dir = worktrees_root.join(&proj_slug);
    let mut wt_path = bucket_dir.join(&short_id);
    let mut dir_suffix = 2u32;
    while wt_path.exists() {
        wt_path = bucket_dir.join(format!("{}-r{}", short_id, dir_suffix));
        dir_suffix += 1;
        if dir_suffix > 99 {
            let extra: String = uuid::Uuid::new_v4().to_string().chars().take(6).collect();
            wt_path = bucket_dir.join(format!("{}-{}", short_id, extra));
            break;
        }
    }

    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let wt_path_str = wt_path.to_string_lossy().to_string();
    let out = git_cmd(
        project_path,
        &[
            "worktree",
            "add",
            "-b",
            &candidate_branch,
            &wt_path_str,
            start_point,
        ],
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(
            "基于 {} 重建 Worktree 分支 {} 失败: {}",
            start_point,
            candidate_branch,
            stderr.trim()
        ));
    }

    Ok(PreparedWorkdir {
        isolation_type: crate::models::ISOLATION_WORKTREE.to_string(),
        workdir: wt_path_str,
        branch_name: Some(candidate_branch),
        base_branch: Some(resolved_base),
        init_warning: None,
    })
}

/// Returns `true` if the worktree has uncommitted working-tree changes (staged, unstaged,
/// or untracked) OR committed changes not yet merged into `base_branch`.
///
/// Uses only 2 local ~1ms commands (`git status --porcelain` + `git merge-base --is-ancestor`),
/// with zero `get_diff` / raw-patch generation. Fail-Closed (`true`) on missing/invalid
/// `base_branch`, non-git directories, or git errors.
pub fn worktree_has_unmerged_changes(workdir: &str, base_branch: Option<&str>) -> bool {
    !is_worktree_safe_to_clean_local(workdir, base_branch, None)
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

/// Safely merges an in-place `ISOLATION_MAIN_BRANCH` feature branch back into `base_branch`:
/// 1. Validates `base_branch` exists and `project_path` is currently on `branch_name` (Fail-Closed).
/// 2. Auto-commits dirty changes on `branch_name` if needed.
/// 3. Switches `project_path` back to `base_branch` and executes `git merge --no-ff <branch_name>`.
/// 4. On merge conflict: aborts merge AND switches back to `branch_name` so the task workspace
///    remains completely intact with zero data loss.
/// 5. On success: `project_path` remains cleanly checked out on `base_branch`, ready for release.
pub fn merge_main_branch_workspace(
    project_path: &str,
    branch_name: &str,
    base_branch: &str,
    task_title: &str,
) -> Result<MergeResult> {
    if !is_git_repo(project_path) {
        return Err(anyhow!("目标项目不是 Git 仓库"));
    }
    let branch = branch_name.trim();
    let base = base_branch.trim();
    if branch.is_empty() || base.is_empty() || branch == base {
        return Err(anyhow!(
            "无效的特性分支或基线分支（branch='{}', base='{}'），无法合并。",
            branch,
            base
        ));
    }
    if !branch_exists(project_path, base) {
        return Err(anyhow!("基线分支 {} 不存在，无法执行本地合并。", base));
    }
    let cur = current_branch(project_path).unwrap_or_default();
    if cur != branch {
        return Ok(MergeResult {
            success: false,
            message: format!(
                "主目录当前检出分支为「{}」，与任务特性分支「{}」不一致，已中止合并以避免误操作。",
                if cur.is_empty() { "HEAD" } else { cur.as_str() },
                branch
            ),
            has_conflicts: false,
            conflicted_files: vec![],
        });
    }

    // Auto-commit uncommitted work on the task's feature branch before switching to base_branch.
    if is_dirty(project_path) {
        let add = git_cmd(project_path, &["add", "-A"])?;
        if !add.status.success() {
            let err = String::from_utf8_lossy(&add.stderr);
            return Err(anyhow!("在主目录特性分支暂存变更失败: {}", err.trim()));
        }
        let msg = format!("feat(agent): {}", task_title);
        let commit = git_cmd(project_path, &["commit", "-m", &msg])?;
        if !commit.status.success() {
            let err = String::from_utf8_lossy(&commit.stderr);
            return Err(anyhow!("在主目录特性分支自动提交变更失败: {}", err.trim()));
        }
    }

    let co = git_cmd(project_path, &["checkout", base])?;
    if !co.status.success() {
        let err = String::from_utf8_lossy(&co.stderr);
        return Err(anyhow!("切回基线分支 {} 失败: {}", base, err.trim()));
    }

    let merge_msg = format!("Merge {} ({}) via Baton", branch, task_title);
    let merge = git_cmd(
        project_path,
        &["merge", "--no-ff", branch, "-m", &merge_msg],
    )?;

    if merge.status.success() {
        return Ok(MergeResult {
            success: true,
            message: format!("已成功将 {} 合并到 {} 并切回基线分支。", branch, base),
            has_conflicts: false,
            conflicted_files: vec![],
        });
    }

    let conflicts_out = git_cmd(project_path, &["diff", "--name-only", "--diff-filter=U"])?;
    let conflicted_files: Vec<String> = String::from_utf8_lossy(&conflicts_out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let _ = git_cmd(project_path, &["merge", "--abort"]);
    // Restore the feature branch in main directory so the task remains intact for conflict resolution.
    let _ = git_cmd(project_path, &["checkout", branch]);

    let stderr = String::from_utf8_lossy(&merge.stderr).trim().to_string();
    Ok(MergeResult {
        success: false,
        message: if conflicted_files.is_empty() {
            format!("合并失败（已自动中止并恢复分支 {}）: {}", branch, stderr)
        } else {
            format!(
                "检测到 {} 个冲突文件，已自动中止合并并恢复分支 {}。建议在终端/IDE 中处理，或让子 Agent 先 rebase 基线分支。",
                conflicted_files.len(),
                branch
            )
        },
        has_conflicts: !conflicted_files.is_empty(),
        conflicted_files,
    })
}

/// Releases an in-place `ISOLATION_MAIN_BRANCH` workspace by switching the main repository back
/// to its baseline branch (when currently on `branch_name` and clean) and optionally deleting the
/// temporary auto-generated feature branch. Never deletes `project_path` or discards dirty files.
pub fn cleanup_main_branch_workspace(
    project_path: &str,
    branch_name: Option<&str>,
    base_branch: Option<&str>,
    delete_branch: bool,
) -> Result<String> {
    if !Path::new(project_path).exists() || !is_git_repo(project_path) {
        return Ok("已释放主目录工作空间占用记录。".to_string());
    }

    let target_base = base_branch
        .map(str::trim)
        .filter(|b| !b.is_empty() && !b.starts_with('-') && branch_exists(project_path, b))
        .map(str::to_string)
        .or_else(|| detect_baseline_branch(project_path));

    let cur = current_branch(project_path);
    let trimmed_branch = branch_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('-'));

    if let Some(br) = trimmed_branch {
        if cur.as_deref() == Some(br) {
            if is_dirty(project_path) {
                return Err(anyhow!(
                    "主目录存在未提交的本地改动，无法自动切回基线分支；请先提交、暂存（git stash）或还原改动后再清理释放主目录。"
                ));
            }
            let Some(ref base) = target_base else {
                return Err(anyhow!(
                    "无法识别有效的基线分支，无法将主目录从特性分支 {} 切回并释放占用。",
                    br
                ));
            };
            if base == br {
                return Err(anyhow!(
                    "目标基线分支与当前特性分支 {} 相同，无法切回并释放主目录占用。",
                    br
                ));
            }
            let co = git_cmd(project_path, &["checkout", base])?;
            if !co.status.success() {
                let stderr = String::from_utf8_lossy(&co.stderr).trim().to_string();
                return Err(anyhow!("切回基线分支 {} 失败: {}", base, stderr));
            }
        }
    }

    if delete_branch {
        if let Some(br) = trimmed_branch {
            let main_cur = current_branch(project_path);
            if is_auto_feature_branch(br)
                && main_cur.as_deref() != Some(br)
                && branch_exists(project_path, br)
            {
                let del = git_cmd(project_path, &["branch", "-D", br])?;
                if !del.status.success() {
                    let stderr = String::from_utf8_lossy(&del.stderr).trim().to_string();
                    return Err(anyhow!(
                        "已切回基线分支，但删除临时分支 {} 失败: {}",
                        br,
                        stderr
                    ));
                }
            }
        }
    }

    if let Some(ref base) = target_base {
        Ok(format!("已切回基线分支 {} 并释放主目录工作空间。", base))
    } else {
        Ok("已释放主目录工作空间。".to_string())
    }
}

/// Safely switches a clean Git repository to an existing local branch.
pub fn checkout_existing_branch(repo_dir: &str, branch: &str) -> Result<()> {
    let br = branch.trim();
    if br.is_empty() || br.starts_with('-') {
        return Err(anyhow!("无效的分支名称: {}", branch));
    }
    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return Err(anyhow!("目标目录不是有效的 Git 仓库: {}", repo_dir));
    }
    if !branch_exists(repo_dir, br) {
        return Err(anyhow!("分支 {} 不存在", br));
    }
    let co = git_cmd(repo_dir, &["checkout", br])?;
    if !co.status.success() {
        let stderr = String::from_utf8_lossy(&co.stderr).trim().to_string();
        return Err(anyhow!("切换到分支 {} 失败: {}", br, stderr));
    }
    Ok(())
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

/// Single-source-of-truth workspace peer relation (`AGENTS.md §1.1`).
///
/// Unlike isolated `worktree` directories (`~/.baton/worktrees/<proj>/<short_id>`), an
/// `ISOLATION_MAIN_BRANCH` workspace uses `project.path` directly, which collides with all
/// historical `ISOLATION_WORKTREE_CLEANED` and unrelated `ISOLATION_DIRECT` tasks in the same
/// project. This predicate ensures:
/// - `ISOLATION_WORKTREE_CLEANED` is NEVER a shared peer of any active workspace;
/// - For `ISOLATION_MAIN_BRANCH` owners, only `ISOLATION_SHARED` / `ISOLATION_MAIN_BRANCH`
///   tasks with matching branch, team, or direct `inherit_workdir_from` lineage are peers
///   (never unrelated `ISOLATION_DIRECT` or historical cleaned tasks);
/// - For isolated `ISOLATION_WORKTREE` owners, any non-cleaned task pointing at the same
///   unique worktree directory is a peer.
pub fn tasks_share_workspace(candidate: &crate::models::Task, owner: &crate::models::Task) -> bool {
    if candidate.id == owner.id || candidate.project_id != owner.project_id {
        return false;
    }
    if candidate.is_workspace_cleaned() || owner.is_workspace_cleaned() {
        return false;
    }
    let owner_key = normalize_workdir_key(&owner.workdir);
    if owner_key.is_empty() || normalize_workdir_key(&candidate.workdir) != owner_key {
        return false;
    }
    if owner.is_isolated_worktree() {
        return true;
    }
    if owner.is_main_branch_workspace() {
        if candidate.isolation_type != crate::models::ISOLATION_SHARED
            && candidate.isolation_type != crate::models::ISOLATION_MAIN_BRANCH
        {
            return false;
        }
        let same_branch = owner
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|ob| {
                candidate
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|cb| cb == ob)
            });
        let same_team = owner
            .team_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|ot| {
                candidate
                    .team_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|ct| ct == ot)
            });
        let direct_inherit = candidate.inherit_workdir_from.as_deref() == Some(owner.id.as_str())
            || owner.inherit_workdir_from.as_deref() == Some(candidate.id.as_str());
        return same_branch || same_team || direct_inherit;
    }
    // Non-feature-branch owner fallback: only match explicit shared/inherited tasks.
    candidate.isolation_type == crate::models::ISOLATION_SHARED
        && (candidate.inherit_workdir_from.as_deref() == Some(owner.id.as_str())
            || owner.inherit_workdir_from.as_deref() == Some(candidate.id.as_str())
            || owner
                .team_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|ot| {
                    candidate
                        .team_id
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|ct| ct == ot)
                }))
}

/// Companion peer predicate for `WorktreeCleanupService` background jobs, enforcing the exact
/// same single-source-of-truth rules as [`tasks_share_workspace`] without requiring an owner
/// `Task` struct.
pub fn task_shares_cleanup_job_workspace(
    candidate: &crate::models::Task,
    is_main_branch_job: bool,
    job_project_id: &str,
    job_workdir_key: &str,
    job_branch: Option<&str>,
    job_team_id: Option<&str>,
    member_id_set: &std::collections::HashSet<&str>,
) -> bool {
    if candidate.project_id != job_project_id || candidate.is_workspace_cleaned() {
        return false;
    }
    if job_workdir_key.is_empty() || normalize_workdir_key(&candidate.workdir) != job_workdir_key {
        return false;
    }
    if !is_main_branch_job {
        return true;
    }
    if member_id_set.contains(candidate.id.as_str()) {
        return true;
    }
    if candidate.isolation_type != crate::models::ISOLATION_SHARED
        && candidate.isolation_type != crate::models::ISOLATION_MAIN_BRANCH
    {
        return false;
    }
    let same_branch = job_branch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|jb| {
            candidate
                .branch_name
                .as_deref()
                .map(str::trim)
                .is_some_and(|cb| cb == jb)
        });
    let same_team = job_team_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|jt| {
            candidate
                .team_id
                .as_deref()
                .map(str::trim)
                .is_some_and(|ct| ct == jt)
        });
    let inherits_member = candidate
        .inherit_workdir_from
        .as_deref()
        .is_some_and(|pid| member_id_set.contains(pid));
    same_branch || same_team || inherits_member
}

fn is_git_worktree_locked(workdir: &Path) -> bool {
    let git_file = workdir.join(".git");
    if !git_file.is_file() {
        return false;
    }
    let Ok(content) = std::fs::read_to_string(&git_file) else {
        return false;
    };
    let Some(raw_dir) = content
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let git_dir = if Path::new(raw_dir).is_absolute() {
        PathBuf::from(raw_dir)
    } else {
        workdir.join(raw_dir)
    };
    git_dir.join("locked").exists()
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

    let wt_path = Path::new(workdir);
    if wt_path.exists() {
        // Pre-unlink Baton-managed dependency symlinks (without touching locked worktrees or
        // ever deleting symlink targets in `project_path`) before `git worktree remove`.
        if !is_git_worktree_locked(wt_path) {
            let _ = cleanup_worktree_shared_links(Path::new(project_path), wt_path);
        }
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
    use super::super::diff::get_diff;
    use super::super::init_temp_repo;
    use super::*;
    use std::fs;

    #[test]
    fn test_flexible_worktree_diff_merge_and_cleanup() {
        let repo = init_temp_repo("agent-teams-git-test");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Explicit `direct` -> main repo (write-locked at worker layer); `auto` -> isolated worktree
        let p_direct = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "11112222-aaaa",
            "direct task",
            "direct",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        assert_eq!(p_direct.isolation_type, "direct");
        assert_eq!(p_direct.workdir, repo_str);

        let p_auto_clean = plan_workdir_with_prompt_in_root(
            &repo_str,
            "demo",
            "11112222-auto",
            "auto task on clean repo",
            None,
            "auto",
            0,
            &wt_root,
        )
        .unwrap();
        assert_eq!(p_auto_clean.isolation_type, ISOLATION_MAIN_BRANCH);
        assert_eq!(p_auto_clean.workdir, repo_str);
        assert!(!p_auto_clean.needs_materialization);
        assert!(p_auto_clean
            .branch_name
            .as_deref()
            .is_some_and(|b| b != "main"));

        // 2. Concurrent task (running_tasks_count = 1) -> auto worktree
        let p2 = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "33334444-bbbb",
            "parallel feature",
            "auto",
            1,
            None,
            &wt_root,
        )
        .unwrap();
        assert_eq!(p2.isolation_type, "worktree");
        assert!(Path::new(&p2.workdir).exists());
        let br = p2.branch_name.clone().unwrap();
        assert!(br.starts_with("feat/"), "expected feat/ prefix, got {}", br);
        assert!(
            !br.starts_with("agent/"),
            "branch must not use agent/ prefix: {}",
            br
        );
        assert!(
            br.ends_with("-3333"),
            "expected 4-char short id suffix, got {}",
            br
        );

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
        let merge_res =
            merge_worktree(&repo_str, &p2.workdir, &br, "main", "parallel feature").unwrap();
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
        assert!(
            is_dirty(&wt.workdir),
            "worktree changes should remain uncommitted"
        );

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

    #[cfg(unix)]
    #[test]
    fn test_init_script_does_not_deadlock_on_verbose_output() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-init-pipe-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let dir_str = dir.to_string_lossy().to_string();
        // Emit >128 KiB on both stdout and stderr (well over macOS/Linux 64 KiB pipe buffers).
        let script =
            "yes 'stdout-line-0123456789' | head -n 6000; yes 'stderr-line-0123456789' | head -n 6000 >&2";
        let started = Instant::now();
        let warn = run_worktree_init_script(script, &dir_str, &dir_str, Duration::from_secs(5), None);
        assert!(
            warn.is_none(),
            "expected verbose init_script to succeed, got: {:?}",
            warn
        );
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "init_script took too long and may have stalled on pipe buffers"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_evaluate_worktree_cleanup_safety_fail_closed_matrix() {
        let repo = init_temp_repo("agent-teams-safety-matrix");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "aaaa1111-beef",
            "add auth flow",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        // 1. Fresh zero-change worktree -> safe locally (NoUnmergedChanges)
        let v_clean = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            None,
        );
        assert!(v_clean.safe);
        assert_eq!(
            v_clean.safe_reason,
            Some(WorktreeCleanupSafeReason::NoUnmergedChanges)
        );

        // 2. Shared with an active sibling -> blocked even when clean
        let v_shared = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            true,
            None,
        );
        assert!(!v_shared.safe);
        assert_eq!(
            v_shared.block_reason,
            Some(WorktreeCleanupBlockReason::SharedWithActiveTask)
        );

        // 3. Commit a change in worktree (simulating squash/rebase PR not in local main yet)
        fs::write(Path::new(&wt.workdir).join("auth.txt"), "v1\n").unwrap();
        assert!(git_cmd(&wt.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt.workdir, &["commit", "-m", "feat: auth v1"])
            .unwrap()
            .status
            .success());
        let commit1_sha = head_commit_sha(Path::new(&wt.workdir)).unwrap();

        // 3a. No remote PR -> blocked (Fail-Closed)
        let v_no_pr = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            None,
        );
        assert!(!v_no_pr.safe);
        assert_eq!(
            v_no_pr.block_reason,
            Some(WorktreeCleanupBlockReason::UnmergedChanges)
        );

        // 3b. Open PR -> blocked (PrStillOpen)
        let open_pr = RemotePrInfo {
            url: Some("https://github.com/acme/demo/pull/10".into()),
            state: "open".into(),
            merged_at: None,
            head_ref_oid: Some(commit1_sha.clone()),
        };
        let v_open = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            Some(&open_pr),
        );
        assert!(!v_open.safe);
        assert_eq!(
            v_open.block_reason,
            Some(WorktreeCleanupBlockReason::PrStillOpen)
        );

        // 3c. Closed unmerged PR -> blocked (PrClosedUnmerged)
        let closed_pr = RemotePrInfo {
            url: Some("https://github.com/acme/demo/pull/10".into()),
            state: "closed".into(),
            merged_at: None,
            head_ref_oid: Some(commit1_sha.clone()),
        };
        let v_closed = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            Some(&closed_pr),
        );
        assert!(!v_closed.safe);
        assert_eq!(
            v_closed.block_reason,
            Some(WorktreeCleanupBlockReason::PrClosedUnmerged)
        );

        // 3d. Merged PR missing headRefOid -> Fail-Closed blocked
        let merged_no_oid = RemotePrInfo {
            url: Some("https://github.com/acme/demo/pull/10".into()),
            state: "merged".into(),
            merged_at: Some("2026-12-30T01:00:00Z".into()),
            head_ref_oid: None,
        };
        let v_no_oid = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            Some(&merged_no_oid),
        );
        assert!(!v_no_oid.safe);
        assert_eq!(
            v_no_oid.block_reason,
            Some(WorktreeCleanupBlockReason::UnmergedChanges)
        );

        // 3e. Merged PR with matching headRefOid (covers Merge / Squash / Rebase) -> SAFE!
        let merged_pr = RemotePrInfo {
            url: Some("https://github.com/acme/demo/pull/10".into()),
            state: "merged".into(),
            merged_at: Some("2026-12-30T01:00:00Z".into()),
            head_ref_oid: Some(commit1_sha.clone()),
        };
        let v_merged = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            Some(&merged_pr),
        );
        assert!(v_merged.safe);
        assert_eq!(v_merged.safe_reason, Some(WorktreeCleanupSafeReason::PrMerged));
        assert_eq!(v_merged.verified_head_sha.as_deref(), Some(commit1_sha.as_str()));

        // 4. Untracked / dirty file in worktree MUST block even when PR is merged!
        fs::write(Path::new(&wt.workdir).join("scratch.txt"), "uncommitted\n").unwrap();
        let v_dirty = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            Some(&merged_pr),
        );
        assert!(!v_dirty.safe);
        assert_eq!(
            v_dirty.block_reason,
            Some(WorktreeCleanupBlockReason::WorktreeDirty)
        );

        // 5. New local commit after PR merge MUST block (LocalCommitsAfterPrMerge)!
        assert!(git_cmd(&wt.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt.workdir, &["commit", "-m", "wip: post-merge work"])
            .unwrap()
            .status
            .success());
        let v_post_merge = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            Some(&merged_pr),
        );
        assert!(!v_post_merge.safe);
        assert_eq!(
            v_post_merge.block_reason,
            Some(WorktreeCleanupBlockReason::LocalCommitsAfterPrMerge)
        );

        // 5b. Missing or deleted base_branch MUST NOT bypass Step 5 via empty HEAD-vs-HEAD diff
        for invalid_base in [None, Some("deleted-base-branch")] {
            let v_no_pr_missing_base = evaluate_worktree_cleanup_safety_with_pr(
                &wt.workdir,
                invalid_base,
                false,
                None,
            );
            assert!(!v_no_pr_missing_base.safe);
            assert_eq!(
                v_no_pr_missing_base.block_reason,
                Some(WorktreeCleanupBlockReason::UnmergedChanges)
            );

            let v_post_merge_missing_base = evaluate_worktree_cleanup_safety_with_pr(
                &wt.workdir,
                invalid_base,
                false,
                Some(&merged_pr),
            );
            assert!(!v_post_merge_missing_base.safe);
            assert_eq!(
                v_post_merge_missing_base.block_reason,
                Some(WorktreeCleanupBlockReason::LocalCommitsAfterPrMerge)
            );
        }

        // 6. Missing worktree dir -> safe (AlreadyMissing)
        cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true).unwrap();
        let v_missing = evaluate_worktree_cleanup_safety_with_pr(
            &wt.workdir,
            wt.base_branch.as_deref(),
            false,
            None,
        );
        assert!(v_missing.safe);
        assert_eq!(
            v_missing.safe_reason,
            Some(WorktreeCleanupSafeReason::AlreadyMissing)
        );

        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_recreate_worktree_from_base_picks_up_latest_main_and_avoids_collisions() {
        let repo = init_temp_repo("agent-teams-recreate-wt");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        // Advance `main` with a new commit after the original task finished
        fs::write(repo.join("main_update.txt"), "latest main\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "main advanced"])
            .unwrap()
            .status
            .success());

        let first = recreate_worktree_from_base_in_root(
            &repo_str,
            "demo",
            "bbbb2222-cccc",
            "polish settings",
            None,
            Some("main"),
            &wt_root,
        )
        .unwrap();
        assert_eq!(first.isolation_type, "worktree");
        assert!(Path::new(&first.workdir).join("main_update.txt").exists());

        // Second recreation while first still exists must pick collision-free branch & dir
        let second = recreate_worktree_from_base_in_root(
            &repo_str,
            "demo",
            "bbbb2222-cccc",
            "polish settings",
            None,
            Some("main"),
            &wt_root,
        )
        .unwrap();
        assert_ne!(first.workdir, second.workdir);
        assert_ne!(first.branch_name, second.branch_name);
        assert!(Path::new(&second.workdir).join("main_update.txt").exists());

        let _ = cleanup_worktree(&repo_str, &first.workdir, first.branch_name.as_deref(), true);
        let _ = cleanup_worktree(
            &repo_str,
            &second.workdir,
            second.branch_name.as_deref(),
            true,
        );
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_is_worktree_safe_to_clean_local_six_scenarios() {
        let repo = init_temp_repo("agent-teams-local-formula");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        // Scenario 1: 0-commit blank branch -> SAFE
        let wt_zero = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "1111aaaa-zero",
            "zero commit task",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br_zero = wt_zero.branch_name.clone().unwrap();
        assert!(is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            None
        ));
        assert!(!worktree_has_unmerged_changes(&wt_zero.workdir, Some("main")));

        // Scenario 7 (Fail-Closed): missing / deleted base_branch -> PRESERVED
        assert!(!is_worktree_safe_to_clean_local(&wt_zero.workdir, None, None));
        assert!(!is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("nonexistent-base"),
            None
        ));
        assert!(!is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("-bad-flag"),
            None
        ));

        // Scenario 2: Uncommitted dirty / untracked file -> PRESERVED
        fs::write(Path::new(&wt_zero.workdir).join("dirty.txt"), "wip\n").unwrap();
        assert!(!is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            None
        ));
        assert!(worktree_has_unmerged_changes(&wt_zero.workdir, Some("main")));

        // Scenario 3: Unmerged commit -> PRESERVED
        assert!(git_cmd(&wt_zero.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt_zero.workdir, &["commit", "-m", "feat: unmerged"])
            .unwrap()
            .status
            .success());
        let commit_sha = head_commit_sha(Path::new(&wt_zero.workdir)).unwrap();
        assert!(!is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            None
        ));
        assert!(worktree_has_unmerged_changes(&wt_zero.workdir, Some("main")));

        // Scenario 5: `merged_pr_head_sha` matching HEAD (Squash/Rebase Merge) -> SAFE
        assert!(is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            Some(&commit_sha)
        ));

        // Scenario 6: New dirty file or commit after PR merge -> PRESERVED even with merged_pr_head_sha
        fs::write(Path::new(&wt_zero.workdir).join("after.txt"), "extra\n").unwrap();
        assert!(!is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            Some(&commit_sha)
        ));
        assert!(git_cmd(&wt_zero.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt_zero.workdir, &["commit", "-m", "feat: post merge"])
            .unwrap()
            .status
            .success());
        assert!(!is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            Some(&commit_sha)
        ));

        // Scenario 4a: Local FF merge -> SAFE
        assert!(git_cmd(&repo_str, &["merge", "--ff-only", &br_zero])
            .unwrap()
            .status
            .success());
        assert!(is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            None
        ));

        // Scenario 4b: Local --no-ff merge -> SAFE
        let wt_noff = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "2222bbbb-noff",
            "noff merge task",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br_noff = wt_noff.branch_name.clone().unwrap();
        fs::write(Path::new(&wt_noff.workdir).join("noff.txt"), "hello\n").unwrap();
        assert!(git_cmd(&wt_noff.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt_noff.workdir, &["commit", "-m", "feat: noff"])
            .unwrap()
            .status
            .success());
        assert!(!is_worktree_safe_to_clean_local(
            &wt_noff.workdir,
            Some("main"),
            None
        ));
        let merge_res =
            merge_worktree(&repo_str, &wt_noff.workdir, &br_noff, "main", "noff merge").unwrap();
        assert!(merge_res.success);
        assert!(is_worktree_safe_to_clean_local(
            &wt_noff.workdir,
            Some("main"),
            None
        ));

        // Missing worktree directory -> SAFE
        cleanup_worktree(&repo_str, &wt_zero.workdir, Some(&br_zero), true).unwrap();
        cleanup_worktree(&repo_str, &wt_noff.workdir, Some(&br_noff), true).unwrap();
        assert!(is_worktree_safe_to_clean_local(
            &wt_zero.workdir,
            Some("main"),
            None
        ));

        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_unified_occupancy_allocator_main_branch_and_worktree_backoff_and_release() {
        let repo = init_temp_repo("agent-teams-unified-alloc");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Idle, clean, on baseline (`main`) -> allocates `main_branch` in main dir
        let plan1 = plan_unified_workdir_in_root(
            &repo_str,
            "demo",
            "1111aaaa-task1",
            "implement feature one",
            None,
            false,
            None,
            false,
            &wt_root,
        )
        .unwrap();
        assert_eq!(plan1.isolation_type, ISOLATION_MAIN_BRANCH);
        assert_eq!(plan1.workdir, repo_str);
        assert_eq!(plan1.base_branch.as_deref(), Some("main"));
        assert!(!plan1.needs_materialization);
        let br1 = plan1.branch_name.clone().unwrap();
        checkout_main_branch_workspace(&repo_str, &br1).unwrap();
        assert_eq!(current_branch(&repo_str).as_deref(), Some(br1.as_str()));

        // Commit a file on Task 1's feature branch in main directory
        fs::write(repo.join("task1_only.txt"), "from task 1\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "feat: task 1"])
            .unwrap()
            .status
            .success());

        // 2. Main directory is now occupied -> Task 2 backs off to isolated worktree anchored to `main`!
        let plan2 = plan_unified_workdir_in_root(
            &repo_str,
            "demo",
            "2222bbbb-task2",
            "implement feature two",
            None,
            true,
            Some("main"),
            false,
            &wt_root,
        )
        .unwrap();
        assert_eq!(plan2.isolation_type, ISOLATION_WORKTREE);
        assert_eq!(plan2.base_branch.as_deref(), Some("main"));
        assert_eq!(plan2.start_point.as_deref(), Some("main"));
        let wt2 = create_worktree_dir(&repo_str, &plan2).unwrap();
        assert!(
            !Path::new(&wt2.workdir).join("task1_only.txt").exists(),
            "backed-off worktree MUST branch from baseline `main`, not Task 1's feature branch"
        );
        cleanup_worktree(&repo_str, &wt2.workdir, wt2.branch_name.as_deref(), true).unwrap();

        // 3. Merge Task 1's main-branch workspace back into `main` -> switches to `main`, merges, clean!
        fs::write(repo.join("task1_dirty.txt"), "auto commit me\n").unwrap();
        // Cleanup refuses while dirty on feature branch (Fail-Closed)
        assert!(cleanup_main_branch_workspace(&repo_str, Some(&br1), Some("main"), true).is_err());

        let merged =
            merge_main_branch_workspace(&repo_str, &br1, "main", "implement feature one").unwrap();
        assert!(merged.success, "merge failed: {}", merged.message);
        assert_eq!(current_branch(&repo_str).as_deref(), Some("main"));
        assert!(repo.join("task1_dirty.txt").exists());

        // Release deletes merged feature branch
        cleanup_main_branch_workspace(&repo_str, Some(&br1), Some("main"), true).unwrap();
        assert!(!branch_exists(&repo_str, &br1));
        assert_eq!(current_branch(&repo_str).as_deref(), Some("main"));

        // 4. Dirty main directory on `main` -> backs off to worktree
        fs::write(repo.join("user_wip.txt"), "dirty\n").unwrap();
        let plan_dirty = plan_unified_workdir_in_root(
            &repo_str,
            "demo",
            "3333cccc-dirty",
            "feature while dirty",
            None,
            false,
            None,
            false,
            &wt_root,
        )
        .unwrap();
        assert_eq!(plan_dirty.isolation_type, ISOLATION_WORKTREE);
        fs::remove_file(repo.join("user_wip.txt")).unwrap();

        // 5. User checked out a non-baseline branch -> backs off to worktree
        assert!(git_cmd(&repo_str, &["checkout", "-b", "user-wip-branch"])
            .unwrap()
            .status
            .success());
        let plan_non_base = plan_unified_workdir_in_root(
            &repo_str,
            "demo",
            "4444dddd-nonbase",
            "feature while on custom branch",
            None,
            false,
            None,
            false,
            &wt_root,
        )
        .unwrap();
        assert_eq!(plan_non_base.isolation_type, ISOLATION_WORKTREE);
        assert_eq!(plan_non_base.base_branch.as_deref(), Some("user-wip-branch"));

        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_cleanup_main_branch_workspace_fails_closed_without_valid_baseline() {
        let repo = init_temp_repo("agent-teams-main-cleanup-failclosed");
        let repo_str = repo.to_string_lossy().to_string();

        // Rename `main` to a feature branch so no baseline branch exists at all.
        assert!(git_cmd(&repo_str, &["branch", "-m", "main", "feat/orphan-1234"])
            .unwrap()
            .status
            .success());
        assert_eq!(current_branch(&repo_str).as_deref(), Some("feat/orphan-1234"));
        assert!(detect_baseline_branch(&repo_str).is_none());

        // Fail-Closed: must return Err instead of silently succeeding while stuck on feature branch.
        let err = cleanup_main_branch_workspace(
            &repo_str,
            Some("feat/orphan-1234"),
            Some("deleted-base"),
            true,
        )
        .expect_err("cleanup must fail closed when no valid baseline branch exists");
        assert!(
            err.to_string().contains("基线分支"),
            "unexpected error: {}",
            err
        );
        assert_eq!(current_branch(&repo_str).as_deref(), Some("feat/orphan-1234"));

        let _ = fs::remove_dir_all(&repo);
    }
}
