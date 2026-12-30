//! Git diff computation and UTF-8 safe truncation for task artifacts.

use super::{
    current_branch, git_cmd, is_git_repo, workspace_changed_since_baseline, WorkspaceBaseline,
};
use crate::models::{DiffFile, DiffResult};
use anyhow::Result;
use std::path::Path;

/// Result of computing a task's Git diff while taking its launch [`WorkspaceBaseline`] into account.
#[derive(Debug, Clone)]
pub struct TaskDiffOutcome {
    pub diff: DiffResult,
    /// - `Some(false)`: baseline matched the workspace exactly (zero new changes by this task).
    /// - `Some(true)`: workspace mutated relative to baseline.
    /// - `None`: no baseline recorded or workspace snapshot failed (fallback to standard `get_diff`).
    pub changed_since_baseline: Option<bool>,
}

/// Computes a task's diff relative to its launch [`WorkspaceBaseline`].
///
/// When `baseline` is present and the workspace's exact state (`HEAD` + working-tree hash)
/// still equals `baseline`, returns an empty `DiffResult` (`0 files, +0 -0`) with
/// `changed_since_baseline: Some(false)` so pre-existing external dirty files in `direct` or
/// `shared` directories are never attributed to a read-only task.
pub fn get_diff_since_baseline(
    workdir: &str,
    base_branch: Option<&str>,
    isolation_type: &str,
    baseline: Option<&WorkspaceBaseline>,
) -> Result<TaskDiffOutcome> {
    if let Some(base) = baseline {
        if let Some(changed) = workspace_changed_since_baseline(Path::new(workdir), base) {
            if !changed {
                let is_repo = Path::new(workdir).exists() && is_git_repo(workdir);
                let branch = if is_repo {
                    current_branch(workdir).unwrap_or_else(|| "HEAD".to_string())
                } else {
                    String::new()
                };
                return Ok(TaskDiffOutcome {
                    diff: DiffResult {
                        files: vec![],
                        raw_diff: String::new(),
                        total_additions: 0,
                        total_deletions: 0,
                        branch,
                        is_git_repo: is_repo,
                    },
                    changed_since_baseline: Some(false),
                });
            }
            let diff = get_diff(workdir, base_branch, isolation_type)?;
            return Ok(TaskDiffOutcome {
                diff,
                changed_since_baseline: Some(true),
            });
        }
    }

    let diff = get_diff(workdir, base_branch, isolation_type)?;
    Ok(TaskDiffOutcome {
        diff,
        changed_since_baseline: None,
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
