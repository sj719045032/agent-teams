use crate::models::{DiffFile, DiffResult, MergeResult};
use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

fn git_cmd(dir: &str, args: &[&str]) -> Result<std::process::Output> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .with_context(|| format!("Failed to execute git {:?} in {}", args, dir))?;
    Ok(out)
}

pub fn is_git_repo(path: &str) -> bool {
    git_cmd(path, &["rev-parse", "--is-inside-work-tree"])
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
        "task".to_string()
    } else {
        trimmed
    }
}

pub struct PreparedWorkdir {
    pub isolation_type: String, // direct | worktree
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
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
    if !Path::new(project_path).exists() {
        return Err(anyhow!("项目目录不存在: {}", project_path));
    }

    if !is_git_repo(project_path) {
        return Ok(PreparedWorkdir {
            isolation_type: "direct".to_string(),
            workdir: project_path.to_string(),
            branch_name: None,
            base_branch: None,
        });
    }

    let base_branch = current_branch(project_path).unwrap_or_else(|| "main".to_string());
    let use_worktree = match requested_isolation {
        "worktree" => true,
        "direct" => false,
        _ => running_tasks_count > 0 || is_dirty(project_path),
    };

    if !use_worktree {
        return Ok(PreparedWorkdir {
            isolation_type: "direct".to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(base_branch.clone()),
            base_branch: Some(base_branch),
        });
    }

    // Ensure repo has at least one commit before creating a worktree
    let has_head = git_cmd(project_path, &["rev-parse", "--verify", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_head {
        return Ok(PreparedWorkdir {
            isolation_type: "direct".to_string(),
            workdir: project_path.to_string(),
            branch_name: Some(base_branch.clone()),
            base_branch: Some(base_branch),
        });
    }

    let short_id: String = task_id.chars().take(8).collect();
    let proj_slug = slugify(project_name, 24);
    let task_slug = slugify(task_title, 24);
    let branch_name = format!("agent/{}-{}", task_slug, short_id);

    let base_dir: PathBuf = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".agent-teams")
        .join("worktrees")
        .join(&proj_slug);
    std::fs::create_dir_all(&base_dir)?;

    let wt_path = base_dir.join(&short_id);
    let wt_path_str = wt_path.to_string_lossy().to_string();

    let out = git_cmd(
        project_path,
        &["worktree", "add", "-b", &branch_name, &wt_path_str, "HEAD"],
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("创建 git worktree 失败: {}", stderr.trim()));
    }

    if let Some(script) = init_script {
        let trimmed = script.trim();
        if !trimmed.is_empty() {
            let _ = Command::new("sh")
                .arg("-lc")
                .arg(trimmed)
                .current_dir(&wt_path)
                .env("REPO_ROOT", project_path)
                .output();
        }
    }

    Ok(PreparedWorkdir {
        isolation_type: "worktree".to_string(),
        workdir: wt_path_str,
        branch_name: Some(branch_name),
        base_branch: Some(base_branch),
    })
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
    if isolation_type == "worktree" {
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
                files.push(DiffFile {
                    path: rel.to_string(),
                    status: "A".to_string(),
                    additions: line_count,
                    deletions: 0,
                });
            }
        }
    }

    // Cap raw diff at ~300KB so UI stays snappy
    if raw_diff.len() > 300_000 {
        raw_diff.truncate(300_000);
        raw_diff.push_str("\n\n... [Diff 过大，已截断，请在 IDE/终端中查看完整变更] ...\n");
    }

    Ok(DiffResult {
        files,
        raw_diff,
        total_additions,
        total_deletions,
        branch,
        is_git_repo: true,
    })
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

    // 1. Auto-commit uncommitted work inside the worktree if dirty
    if is_dirty(workdir) {
        let _ = git_cmd(workdir, &["add", "-A"])?;
        let msg = format!("feat(agent): {}", task_title);
        let commit = git_cmd(workdir, &["commit", "-m", &msg])?;
        if !commit.status.success() {
            let err = String::from_utf8_lossy(&commit.stderr);
            return Err(anyhow!("在 worktree 中自动提交变更失败: {}", err.trim()));
        }
    }

    // 2. Ensure main repo is clean
    if is_dirty(project_path) {
        return Ok(MergeResult {
            success: false,
            message: "主仓库当前有未提交的改动，请先提交或暂存（git stash）后再合并，避免覆盖本地工作区。".to_string(),
            has_conflicts: false,
            conflicted_files: vec![],
        });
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
    let merge_msg = format!("Merge {} ({}) via Agent Teams", branch_name, task_title);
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

pub fn cleanup_worktree(
    project_path: &str,
    workdir: &str,
    branch_name: Option<&str>,
    delete_branch: bool,
) -> Result<String> {
    if Path::new(workdir).exists() && workdir != project_path {
        let rm = git_cmd(project_path, &["worktree", "remove", "--force", workdir])?;
        if !rm.status.success() {
            // Fallback: remove directory and prune
            let _ = std::fs::remove_dir_all(workdir);
            let _ = git_cmd(project_path, &["worktree", "prune"]);
        }
    } else {
        let _ = git_cmd(project_path, &["worktree", "prune"]);
    }

    if delete_branch {
        if let Some(br) = branch_name {
            if br.starts_with("agent/") {
                let _ = git_cmd(project_path, &["branch", "-D", br]);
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
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Single clean task -> direct
        let p1 = prepare_workdir(&repo_str, "demo", "11112222-aaaa", "direct task", "auto", 0, None).unwrap();
        assert_eq!(p1.isolation_type, "direct");
        assert_eq!(p1.workdir, repo_str);

        // 2. Concurrent task (running_tasks_count = 1) -> auto worktree
        let p2 = prepare_workdir(&repo_str, "demo", "33334444-bbbb", "parallel feature", "auto", 1, None).unwrap();
        assert_eq!(p2.isolation_type, "worktree");
        assert!(Path::new(&p2.workdir).exists());
        let br = p2.branch_name.clone().unwrap();
        assert!(br.starts_with("agent/"));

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

        let _ = fs::remove_dir_all(&repo);
    }
}

