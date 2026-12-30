//! Git diff computation and UTF-8 safe truncation for task artifacts.

use super::{
    current_branch, git_cmd, head_commit_sha, is_commit_ancestor, is_dirty, is_git_repo,
    workspace_changed_since_baseline, WorkspaceBaseline,
};
use crate::models::{DiffFile, DiffResult, DiffScope};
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

fn short_sha(sha: &str) -> String {
    sha.trim().chars().take(7).collect()
}

fn resolve_valid_base_branch<'a>(workdir: &str, base_branch: Option<&'a str>) -> Option<&'a str> {
    let base = base_branch.map(str::trim).filter(|b| !b.is_empty() && !b.starts_with('-'))?;
    let ok = git_cmd(workdir, &["rev-parse", "--verify", base])
        .map(|o| o.status.success())
        .unwrap_or(false);
    ok.then_some(base)
}

/// Returns `true` when `base_branch` resolves to a valid `merge-base` with `HEAD` in `workdir`.
/// Used by Fail-Closed worktree checks so a missing or deleted `base_branch` never causes
/// `get_diff` to silently fall back to `HEAD` and misclassify unmerged commits as merged.
pub fn has_valid_merge_base(workdir: &str, base_branch: Option<&str>) -> bool {
    let Some(base) = base_branch
        .map(str::trim)
        .filter(|b| !b.is_empty() && !b.starts_with('-'))
    else {
        return false;
    };
    git_cmd(workdir, &["merge-base", base, "HEAD"])
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

/// Finds the exact `--no-ff` merge commit on `base_branch` that integrated `head_sha` as a
/// non-first parent (`p2..`), returning `(first_parent_sha, merge_commit_sha)` so
/// `git diff <first_parent> <merge_commit>` yields the exact diff introduced by the branch.
fn find_merged_branch_commit_range(
    workdir: &str,
    base_branch: &str,
    head_sha: &str,
) -> Option<(String, String)> {
    if !is_commit_ancestor(workdir, head_sha, base_branch) {
        return None;
    }
    let range = format!("{}..{}", head_sha, base_branch);
    let out = git_cmd(
        workdir,
        &["rev-list", "--merges", "--ancestry-path", "--parents", &range],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split_whitespace();
        let Some(merge_sha) = parts.next() else {
            continue;
        };
        let Some(first_parent) = parts.next() else {
            continue;
        };
        if parts.any(|p| p.eq_ignore_ascii_case(head_sha)) {
            return Some((first_parent.to_string(), merge_sha.to_string()));
        }
    }
    None
}

/// Returns `true` when a worktree's feature branch is clean and has already been merged into
/// `base_branch` (either via `--no-ff` merge commit or fast-forward merge), while avoiding
/// false positives on brand-new untouched 0-commit branches.
pub fn is_worktree_branch_locally_merged(
    workdir: &str,
    base_branch: Option<&str>,
    baseline: Option<&WorkspaceBaseline>,
    has_historical_diff: bool,
) -> bool {
    if !Path::new(workdir).exists() || !is_git_repo(workdir) || is_dirty(workdir) {
        return false;
    }
    let Some(base) = resolve_valid_base_branch(workdir, base_branch) else {
        return false;
    };
    if current_branch(workdir).as_deref() == Some(base) {
        return false;
    }
    let Ok(head_sha) = head_commit_sha(Path::new(workdir)) else {
        return false;
    };
    if !is_commit_ancestor(workdir, &head_sha, base) {
        return false;
    }
    if find_merged_branch_commit_range(workdir, base, &head_sha).is_some() {
        return true;
    }
    if let Some(bl) = baseline {
        let bl_head = bl.head_commit_sha.trim();
        if !bl_head.is_empty() {
            // If HEAD never moved since launch baseline, uncommitted edits may have been
            // discarded locally — never misreport an un-committed branch as merged.
            if bl_head.eq_ignore_ascii_case(&head_sha) {
                return false;
            }
            if is_commit_ancestor(workdir, bl_head, &head_sha) {
                return true;
            }
        }
        return false;
    }
    has_historical_diff
}

fn compute_diff_from_refs(
    workdir: &str,
    from_ref: &str,
    to_ref: Option<&str>,
    include_untracked: bool,
    branch: String,
    scope: DiffScope,
    base_ref_label: Option<String>,
) -> Result<DiffResult> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut total_additions: i64 = 0;
    let mut total_deletions: i64 = 0;

    let numstat = match to_ref {
        Some(target) => git_cmd(workdir, &["diff", "--numstat", from_ref, target])?,
        None => git_cmd(workdir, &["diff", "--numstat", from_ref])?,
    };
    let name_status = match to_ref {
        Some(target) => git_cmd(workdir, &["diff", "--name-status", from_ref, target])?,
        None => git_cmd(workdir, &["diff", "--name-status", from_ref])?,
    };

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
    let diff_res = match to_ref {
        Some(target) => git_cmd(workdir, &["diff", from_ref, target]),
        None => git_cmd(workdir, &["diff", from_ref]),
    };
    if let Ok(diff_out) = diff_res {
        if diff_out.status.success() {
            raw_diff = String::from_utf8_lossy(&diff_out.stdout).to_string();
        }
    }

    if include_untracked {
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
        scope,
        base_ref: base_ref_label,
    })
}

fn compute_task_diff_with_history(
    workdir: &str,
    base_branch: Option<&str>,
    isolation_type: &str,
    baseline: Option<&WorkspaceBaseline>,
) -> Result<DiffResult> {
    if !Path::new(workdir).exists() || !is_git_repo(workdir) {
        return Ok(DiffResult {
            files: vec![],
            raw_diff: String::new(),
            total_additions: 0,
            total_deletions: 0,
            branch: String::new(),
            is_git_repo: false,
            scope: DiffScope::Working,
            base_ref: None,
        });
    }

    let branch = current_branch(workdir).unwrap_or_else(|| "HEAD".to_string());
    let head_sha = head_commit_sha(Path::new(workdir)).ok();

    // Direct mode: if commits were created after the task's launch baseline, diff from
    // `baseline.head_commit_sha` against the live working tree (covering both committed
    // changes and any subsequent uncommitted edits).
    if isolation_type == "direct" {
        if let (Some(bl), Some(ref cur_head)) = (baseline, &head_sha) {
            let bl_head = bl.head_commit_sha.trim();
            if !bl_head.is_empty()
                && !bl_head.eq_ignore_ascii_case(cur_head)
                && is_commit_ancestor(workdir, bl_head, cur_head)
            {
                let scope = if is_dirty(workdir) {
                    DiffScope::Working
                } else {
                    DiffScope::CommittedDirect
                };
                return compute_diff_from_refs(
                    workdir,
                    bl_head,
                    None,
                    true,
                    branch,
                    scope,
                    Some(short_sha(bl_head)),
                );
            }
        }
        return get_diff(workdir, base_branch, isolation_type);
    }

    // Worktree / shared mode: first compute live unmerged changes vs `merge-base(base, HEAD)`.
    let live_diff = get_diff(workdir, base_branch, isolation_type)?;
    if !live_diff.files.is_empty() || !live_diff.raw_diff.trim().is_empty() {
        return Ok(live_diff);
    }

    // Live unmerged diff is empty (e.g. feature branch was already merged into `base_branch`,
    // or committed when `base_branch` was unavailable/deleted). Reconstruct the task's historical
    // branch diff strictly without mutating any repository state.
    let Some(ref cur_head) = head_sha else {
        return Ok(live_diff);
    };

    let valid_base = resolve_valid_base_branch(workdir, base_branch);
    let is_merged_into_base = valid_base.is_some_and(|base| {
        current_branch(workdir).as_deref() != Some(base)
            && is_commit_ancestor(workdir, cur_head, base)
    });

    // Strategy 1: Exact `--no-ff` merge commit on `base_branch` whose non-first parent is `HEAD`.
    // Handles both baseline-tracked tasks and legacy pre-v20 tasks, and excludes unrelated commits
    // on `base_branch` even if the feature branch merged `base_branch` back before final merge.
    if let Some(base) = valid_base.filter(|_| is_merged_into_base) {
        if let Some((parent1, merge_sha)) = find_merged_branch_commit_range(workdir, base, cur_head)
        {
            let merged_diff = compute_diff_from_refs(
                workdir,
                &parent1,
                Some(&merge_sha),
                false,
                branch.clone(),
                DiffScope::MergedBranch,
                Some(base.to_string()),
            )?;
            if !merged_diff.files.is_empty() || !merged_diff.raw_diff.trim().is_empty() {
                return Ok(merged_diff);
            }
        }
    }

    // Strategy 2: Launch baseline anchor (`baseline.head_commit_sha..HEAD`).
    // Handles fast-forward merges into `base_branch` as well as branches whose `base_branch`
    // is missing or equals the current branch.
    if let Some(bl) = baseline {
        let bl_head = bl.head_commit_sha.trim();
        if !bl_head.is_empty()
            && !bl_head.eq_ignore_ascii_case(cur_head)
            && is_commit_ancestor(workdir, bl_head, cur_head)
        {
            let (scope, label) = if is_merged_into_base {
                (
                    DiffScope::MergedBranch,
                    valid_base
                        .map(str::to_string)
                        .unwrap_or_else(|| short_sha(bl_head)),
                )
            } else {
                (DiffScope::CommittedDirect, short_sha(bl_head))
            };
            let hist_diff = compute_diff_from_refs(
                workdir,
                bl_head,
                Some(cur_head),
                false,
                branch,
                scope,
                Some(label),
            )?;
            if !hist_diff.files.is_empty() || !hist_diff.raw_diff.trim().is_empty() {
                return Ok(hist_diff);
            }
        }
    }

    Ok(live_diff)
}

/// Computes a task's diff relative to its launch [`WorkspaceBaseline`].
///
/// - When `baseline` is present and the workspace's exact state (`HEAD` + working-tree hash)
///   still equals `baseline`, returns an empty `DiffResult` (`0 files, +0 -0`) with
///   `changed_since_baseline: Some(false)` so pre-existing external dirty files in `direct` or
///   `shared` directories are never attributed to a read-only task.
/// - When the task committed changes in `direct` mode or its `worktree` branch was already
///   merged into `base_branch`, reconstructs the accurate committed/merged diff with an explicit
///   [`DiffScope`] instead of falsely returning empty.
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
                        scope: DiffScope::Working,
                        base_ref: None,
                    },
                    changed_since_baseline: Some(false),
                });
            }
            let diff = compute_task_diff_with_history(
                workdir,
                base_branch,
                isolation_type,
                Some(base),
            )?;
            return Ok(TaskDiffOutcome {
                diff,
                changed_since_baseline: Some(true),
            });
        }
    }

    let diff = compute_task_diff_with_history(workdir, base_branch, isolation_type, baseline)?;
    Ok(TaskDiffOutcome {
        diff,
        changed_since_baseline: None,
    })
}

/// Computes strictly live unmerged/uncommitted changes in `workdir` against `merge-base(base, HEAD)`
/// (for `worktree`/`shared`) or `HEAD` (for `direct`).
///
/// Intentionally does NOT include already-merged branch history so worktree cleanup safety
/// (`evaluate_worktree_cleanup_safety_with_pr`, `worktree_has_unmerged_changes`) and
/// `AttentionService` delivery eligibility stay strictly accurate.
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
            scope: DiffScope::Working,
            base_ref: None,
        });
    }

    let branch = current_branch(workdir).unwrap_or_else(|| "HEAD".to_string());

    // Determine diff base reference
    let mut base_ref = "HEAD".to_string();
    let mut base_ref_label = "HEAD".to_string();
    if matches!(isolation_type, "worktree" | "shared") {
        if let Some(base) = base_branch.map(str::trim).filter(|b| !b.is_empty()) {
            if let Ok(out) = git_cmd(workdir, &["merge-base", base, "HEAD"]) {
                if out.status.success() {
                    let mb = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !mb.is_empty() {
                        base_ref = mb;
                        base_ref_label = base.to_string();
                    }
                }
            }
        }
    }

    compute_diff_from_refs(
        workdir,
        &base_ref,
        None,
        true,
        branch,
        DiffScope::Working,
        Some(base_ref_label),
    )
}

/// Lightweight live diff counter `(files_count, additions, deletions)` using ONLY
/// `git diff --numstat` + `git ls-files --others --exclude-standard` — never generates a 300KB
/// raw patch or reads untracked file contents. Intended for high-frequency inbox refresh paths
/// like `AttentionService::probe_live_delivery_states`.
pub fn get_diff_stats_only(
    workdir: &str,
    base_branch: Option<&str>,
    isolation_type: &str,
) -> Result<(i64, i64, i64)> {
    if !Path::new(workdir).exists() || !is_git_repo(workdir) {
        return Ok((0, 0, 0));
    }

    let mut base_ref = "HEAD".to_string();
    if matches!(isolation_type, "worktree" | "shared") {
        if let Some(base) = base_branch
            .map(str::trim)
            .filter(|b| !b.is_empty() && !b.starts_with('-'))
        {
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

    let mut files_count: i64 = 0;
    let mut additions: i64 = 0;
    let mut deletions: i64 = 0;

    let numstat = git_cmd(workdir, &["diff", "--numstat", &base_ref])?;
    if numstat.status.success() {
        for line in String::from_utf8_lossy(&numstat.stdout).lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                files_count += 1;
                additions += parts[0].parse::<i64>().unwrap_or(0);
                deletions += parts[1].parse::<i64>().unwrap_or(0);
            }
        }
    }

    if let Ok(untracked) = git_cmd(workdir, &["ls-files", "--others", "--exclude-standard"]) {
        if untracked.status.success() {
            for rel_path in String::from_utf8_lossy(&untracked.stdout).lines() {
                let rel = rel_path.trim();
                if rel.is_empty() {
                    continue;
                }
                files_count += 1;
                let full_path = Path::new(workdir).join(rel);
                if let Ok(meta) = std::fs::metadata(&full_path) {
                    if meta.is_file() && meta.len() <= 64_000 {
                        if let Ok(bytes) = std::fs::read(&full_path) {
                            if !bytes.contains(&0) {
                                let lines = String::from_utf8_lossy(&bytes).lines().count() as i64;
                                additions += lines;
                            }
                        }
                    }
                }
            }
        }
    }

    Ok((files_count, additions, deletions))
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
    use crate::git::{
        cleanup_worktree, init_temp_repo, merge_worktree, prepare_workdir_in_root,
        snapshot_workspace_baseline, worktree_has_unmerged_changes,
    };
    use std::fs;
    use uuid::Uuid;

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
    fn test_merged_worktree_no_ff_shows_historical_diff_while_unmerged_check_is_false() {
        let base_dir =
            std::env::temp_dir().join(format!("agent-teams-diff-noff-{}", Uuid::new_v4()));
        let repo = init_temp_repo("agent-teams-diff-noff-repo");
        let repo_str = repo.to_string_lossy().to_string();
        let wt_root = base_dir.join("worktrees");

        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "task-noff-1",
            "Add feature",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();
        let baseline = snapshot_workspace_baseline(Path::new(&wt.workdir)).unwrap();

        // Write changes in worktree and commit
        fs::write(Path::new(&wt.workdir).join("feature.rs"), "pub fn a() {}\npub fn b() {}\n")
            .unwrap();
        assert!(git_cmd(&wt.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt.workdir, &["commit", "-m", "feat: add feature"])
            .unwrap()
            .status
            .success());

        // Also make an unrelated commit on main so main diverges before merge
        fs::write(repo.join("main_only.txt"), "main change\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "chore: main commit"])
            .unwrap()
            .status
            .success());

        // Merge worktree branch into main via `--no-ff` (same path as merge_task_worktree)
        let merge_res = merge_worktree(&repo_str, &wt.workdir, &br, "main", "Add feature").unwrap();
        assert!(merge_res.success);

        // Live unmerged diff & worktree_has_unmerged_changes MUST be false (safe to clean / not pending delivery)
        assert!(!worktree_has_unmerged_changes(&wt.workdir, Some("main")));
        assert!(get_diff(&wt.workdir, Some("main"), "worktree")
            .unwrap()
            .files
            .is_empty());
        assert!(is_worktree_branch_locally_merged(
            &wt.workdir,
            Some("main"),
            Some(&baseline),
            false
        ));

        // get_diff_since_baseline WITH baseline returns the exact merged branch files (excluding main_only.txt)
        let with_bl = get_diff_since_baseline(&wt.workdir, Some("main"), "worktree", Some(&baseline))
            .unwrap();
        assert_eq!(with_bl.diff.scope, DiffScope::MergedBranch);
        assert_eq!(with_bl.diff.base_ref.as_deref(), Some("main"));
        assert_eq!(with_bl.diff.files.len(), 1);
        assert_eq!(with_bl.diff.files[0].path, "feature.rs");
        assert_eq!(with_bl.diff.total_additions, 2);

        // get_diff_since_baseline WITHOUT baseline (legacy task) ALSO finds the `--no-ff` merge commit diff!
        let without_bl = get_diff_since_baseline(&wt.workdir, Some("main"), "worktree", None).unwrap();
        assert_eq!(without_bl.diff.scope, DiffScope::MergedBranch);
        assert_eq!(without_bl.diff.files.len(), 1);
        assert_eq!(without_bl.diff.files[0].path, "feature.rs");
        assert_eq!(without_bl.diff.total_additions, 2);

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn test_merged_worktree_fast_forward_uses_baseline_anchor() {
        let base_dir =
            std::env::temp_dir().join(format!("agent-teams-diff-ff-{}", Uuid::new_v4()));
        let repo = init_temp_repo("agent-teams-diff-ff-repo");
        let repo_str = repo.to_string_lossy().to_string();
        let wt_root = base_dir.join("worktrees");

        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "task-ff-1",
            "Fast forward feature",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();
        let baseline = snapshot_workspace_baseline(Path::new(&wt.workdir)).unwrap();

        fs::write(Path::new(&wt.workdir).join("ff.txt"), "hello\nworld\n").unwrap();
        assert!(git_cmd(&wt.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt.workdir, &["commit", "-m", "feat: ff"])
            .unwrap()
            .status
            .success());

        // Fast-forward merge into main
        assert!(git_cmd(&repo_str, &["merge", "--ff-only", &br])
            .unwrap()
            .status
            .success());

        assert!(!worktree_has_unmerged_changes(&wt.workdir, Some("main")));
        assert!(is_worktree_branch_locally_merged(
            &wt.workdir,
            Some("main"),
            Some(&baseline),
            false
        ));

        let outcome =
            get_diff_since_baseline(&wt.workdir, Some("main"), "worktree", Some(&baseline)).unwrap();
        assert_eq!(outcome.diff.scope, DiffScope::MergedBranch);
        assert_eq!(outcome.diff.base_ref.as_deref(), Some("main"));
        assert_eq!(outcome.diff.files.len(), 1);
        assert_eq!(outcome.diff.files[0].path, "ff.txt");
        assert_eq!(outcome.diff.total_additions, 2);

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn test_direct_mode_committed_changes_diff_from_baseline_head() {
        let repo = init_temp_repo("agent-teams-diff-direct-commit");
        let repo_str = repo.to_string_lossy().to_string();

        let baseline = snapshot_workspace_baseline(&repo).unwrap();

        // Worker edits and commits directly on main
        fs::write(repo.join("direct_committed.rs"), "fn direct() {}\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "feat: direct commit"])
            .unwrap()
            .status
            .success());

        // Live working tree is clean (`get_diff` vs HEAD is empty),
        // yet `get_diff_since_baseline` reconstructs the committed diff from baseline.head_commit_sha!
        assert!(get_diff(&repo_str, Some("main"), "direct").unwrap().files.is_empty());
        let outcome =
            get_diff_since_baseline(&repo_str, Some("main"), "direct", Some(&baseline)).unwrap();
        assert_eq!(outcome.changed_since_baseline, Some(true));
        assert_eq!(outcome.diff.scope, DiffScope::CommittedDirect);
        assert_eq!(outcome.diff.files.len(), 1);
        assert_eq!(outcome.diff.files[0].path, "direct_committed.rs");
        assert_eq!(outcome.diff.total_additions, 1);

        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_discarded_uncommitted_worktree_edits_are_not_reported_as_locally_merged() {
        let base_dir =
            std::env::temp_dir().join(format!("agent-teams-diff-discard-{}", Uuid::new_v4()));
        let repo = init_temp_repo("agent-teams-diff-discard-repo");
        let repo_str = repo.to_string_lossy().to_string();
        let wt_root = base_dir.join("worktrees");

        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "task-discard-1",
            "Uncommitted edits discarded",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();
        let baseline = snapshot_workspace_baseline(Path::new(&wt.workdir)).unwrap();

        // Simulate uncommitted edit followed by user discarding changes (`git checkout -- .`)
        fs::write(Path::new(&wt.workdir).join("hello.txt"), "edited then discarded\n").unwrap();
        assert!(git_cmd(&wt.workdir, &["checkout", "--", "hello.txt"])
            .unwrap()
            .status
            .success());

        // HEAD never advanced from baseline -> MUST return false even when `has_historical_diff == true`
        assert!(
            !is_worktree_branch_locally_merged(&wt.workdir, Some("main"), Some(&baseline), true),
            "discarding uncommitted edits without any commit must never be classified as merged"
        );

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&base_dir);
    }
}
