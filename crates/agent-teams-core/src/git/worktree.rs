//! Git worktree planning, creation, startup repair, init scripts, merge, and cleanup.

use super::diff::get_diff;
use super::naming::{build_feature_branch_name, is_auto_feature_branch, slugify};
use super::{
    branch_exists, current_branch, detect_default_base_branch, git_cmd, is_dirty, is_git_repo,
};
use crate::models::{data_dir, MergeResult};
use anyhow::{anyhow, Result};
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
    use super::super::init_temp_repo;
    use super::*;
    use std::fs;

    #[test]
    fn test_flexible_worktree_diff_merge_and_cleanup() {
        let repo = init_temp_repo("agent-teams-git-test");
        let wt_root = repo.with_extension("worktrees");
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Single clean task -> direct
        let p1 = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "11112222-aaaa",
            "direct task",
            "auto",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        assert_eq!(p1.isolation_type, "direct");
        assert_eq!(p1.workdir, repo_str);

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
}
