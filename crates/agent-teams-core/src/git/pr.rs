//! Worktree branch update push and PR creation / fallback URL flows.

use super::remote::{
    build_web_pr_url, count_commits_ahead, extract_http_url_from_text, git_push_with_auto_auth,
    parse_git_remote, resolve_github_token_for_remote, run_gh_cmd, sanitize_remote_for_display,
    GitHostKind,
};
use super::{current_branch, git_cmd, is_dirty, is_git_repo};
use crate::models::{CreatePrResult, PushBranchResult};
use anyhow::{anyhow, Result};
use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::super::init_temp_repo;
    use super::super::worktree::{cleanup_worktree, prepare_workdir_in_root};
    use super::*;
    use std::fs;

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
            let base = if bad_branch == "develop" {
                "develop"
            } else {
                "main"
            };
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
        let res = push_branch_and_create_pr(
            &wt.workdir,
            "main",
            &br,
            "feat: add pr file",
            "body",
            false,
        );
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
        assert!(git_cmd(&repo_str, &["remote", "add", "origin", &bare_str])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["push", "-u", "origin", "main"])
            .unwrap()
            .status
            .success());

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
        let res1 = push_worktree_branch_update(
            &wt.workdir,
            "main",
            &br,
            Some("fix: address review"),
        )
        .unwrap();
        assert_eq!(res1.branch_name, br);
        assert_eq!(res1.remote_name, "origin");
        assert!(res1.pushed_commits >= 1);
        assert!(!is_dirty(&wt.workdir));
        assert!(!is_dirty(&repo_str));

        let last_msg = String::from_utf8_lossy(
            &git_cmd(&wt.workdir, &["log", "-1", "--pretty=%s"])
                .unwrap()
                .stdout,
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
            &git_cmd(&wt.workdir, &["log", "-1", "--pretty=%s"])
                .unwrap()
                .stdout,
        )
        .trim()
        .to_string();
        assert_eq!(fallback_msg, "Update PR changes");

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }
}
