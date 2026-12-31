//! Worktree branch update push and PR creation / fallback URL flows.

use super::remote::{
    build_web_pr_url, count_commits_ahead, extract_http_url_from_text, git_push_with_auto_auth,
    is_existing_pr_or_mr_url, parse_git_remote, resolve_github_token_for_remote, run_gh_cmd,
    sanitize_remote_for_display, GitHostKind,
};
use super::{current_branch, git_cmd, is_dirty, is_git_repo};
use crate::models::{CreatePrResult, PushBranchResult};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::Path;

const MAX_SNAPSHOT_COMMITS: usize = 50;

/// Single commit ahead of the PR base branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrBranchCommit {
    pub short_sha: String,
    pub subject: String,
    pub body: String,
}

/// Single changed file entry with status and line churn stats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrChangedFileStat {
    pub path: String,
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
    pub is_binary: bool,
}

/// Structured git snapshot of a feature branch relative to its base branch for PR synthesis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrBranchSnapshot {
    pub commits: Vec<PrBranchCommit>,
    pub total_commits: usize,
    pub files: Vec<PrChangedFileStat>,
    pub total_additions: i64,
    pub total_deletions: i64,
}

fn parse_pr_commits_output(stdout: &[u8]) -> Vec<PrBranchCommit> {
    let raw = String::from_utf8_lossy(stdout);
    let mut commits = Vec::new();
    for record in raw.split('\x1e') {
        let trimmed_rec = record.trim_matches(|c| c == '\n' || c == '\r');
        if trimmed_rec.is_empty() {
            continue;
        }
        let mut parts = trimmed_rec.splitn(3, '\x1f');
        let Some(sha) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(subject) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let body = parts.next().map(str::trim).unwrap_or("").to_string();
        commits.push(PrBranchCommit {
            short_sha: sha.to_string(),
            subject: subject.to_string(),
            body,
        });
    }
    commits
}

fn normalize_git_status_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('R') {
        "R".to_string()
    } else if trimmed.starts_with('C') {
        "C".to_string()
    } else if trimmed.is_empty() {
        "M".to_string()
    } else {
        trimmed.chars().take(1).collect()
    }
}

fn parse_name_status_z(stdout: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let tokens: Vec<String> = stdout
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    let mut i = 0;
    while i < tokens.len() {
        let status_raw = tokens[i].trim();
        if status_raw.is_empty() {
            i += 1;
            continue;
        }
        let code = normalize_git_status_code(status_raw);
        if code == "R" || code == "C" {
            if i + 2 < tokens.len() {
                let old_path = tokens[i + 1].trim();
                let new_path = tokens[i + 2].trim();
                if !old_path.is_empty() && !new_path.is_empty() {
                    let display = format!("{} -> {}", old_path, new_path);
                    map.insert(display, code.clone());
                    map.insert(new_path.to_string(), code);
                }
            }
            i += 3;
        } else {
            if i + 1 < tokens.len() {
                let path = tokens[i + 1].trim();
                if !path.is_empty() {
                    map.insert(path.to_string(), code);
                }
            }
            i += 2;
        }
    }
    map
}

fn parse_numstat_z(
    stdout: &[u8],
    status_map: &HashMap<String, String>,
) -> (Vec<PrChangedFileStat>, i64, i64) {
    let mut files = Vec::new();
    let mut total_additions: i64 = 0;
    let mut total_deletions: i64 = 0;
    let tokens: Vec<String> = stdout
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();

    let mut i = 0;
    while i < tokens.len() {
        let entry = tokens[i].as_str();
        if entry.is_empty() {
            i += 1;
            continue;
        }
        let mut parts = entry.splitn(3, '\t');
        let (Some(add_raw), Some(del_raw), Some(path_part)) =
            (parts.next(), parts.next(), parts.next())
        else {
            i += 1;
            continue;
        };

        let is_binary = add_raw.trim() == "-" || del_raw.trim() == "-";
        let additions = if is_binary {
            0
        } else {
            add_raw.trim().parse::<i64>().unwrap_or(0)
        };
        let deletions = if is_binary {
            0
        } else {
            del_raw.trim().parse::<i64>().unwrap_or(0)
        };

        let (display_path, lookup_fallback) = if path_part.is_empty() && i + 2 < tokens.len() {
            let old_path = tokens[i + 1].trim();
            let new_path = tokens[i + 2].trim();
            i += 3;
            if old_path.is_empty() && new_path.is_empty() {
                continue;
            }
            let display = if old_path.is_empty() {
                new_path.to_string()
            } else if new_path.is_empty() {
                old_path.to_string()
            } else {
                format!("{} -> {}", old_path, new_path)
            };
            (display, Some(new_path.to_string()))
        } else {
            i += 1;
            let trimmed = path_part.trim();
            if trimmed.is_empty() {
                continue;
            }
            (trimmed.to_string(), None)
        };

        let status = status_map
            .get(&display_path)
            .or_else(|| lookup_fallback.as_deref().and_then(|k| status_map.get(k)))
            .cloned()
            .unwrap_or_else(|| {
                if lookup_fallback.is_some() {
                    "R".to_string()
                } else {
                    "M".to_string()
                }
            });

        total_additions += additions;
        total_deletions += deletions;
        files.push(PrChangedFileStat {
            path: display_path,
            status,
            additions,
            deletions,
            is_binary,
        });
    }

    (files, total_additions, total_deletions)
}

fn resolve_base_ref(worktree_dir: &str, base: &str) -> Option<String> {
    let candidates = [base.to_string(), format!("origin/{}", base)];
    for candidate in candidates {
        let verify_target = format!("{}^{{commit}}", candidate);
        if git_cmd(
            worktree_dir,
            &["rev-parse", "--verify", "--quiet", &verify_target],
        )
        .map(|o| o.status.success())
        .unwrap_or(false)
        {
            return Some(candidate);
        }
    }
    None
}

fn collect_branch_commits(worktree_dir: &str, base_ref: &str) -> (Vec<PrBranchCommit>, usize) {
    let range = format!("{}..HEAD", base_ref);
    let non_merge_count = git_cmd(worktree_dir, &["rev-list", "--count", "--no-merges", &range])
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().ok())
        .unwrap_or(0);

    let max_arg = MAX_SNAPSHOT_COMMITS.to_string();
    let (total_commits, use_no_merges) = if non_merge_count > 0 {
        (non_merge_count, true)
    } else {
        let all_count = git_cmd(worktree_dir, &["rev-list", "--count", &range])
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().ok())
            .unwrap_or(0);
        (all_count, false)
    };

    if total_commits == 0 {
        return (Vec::new(), 0);
    }

    let mut args = vec![
        "log",
        "-n",
        &max_arg,
        "--reverse",
        "--format=%h%x1f%s%x1f%b%x1e",
    ];
    if use_no_merges {
        args.push("--no-merges");
    }
    args.push(&range);

    let commits = git_cmd(worktree_dir, &args)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_pr_commits_output(&o.stdout))
        .unwrap_or_default();

    let total = total_commits.max(commits.len());
    (commits, total)
}

/// Collects structured branch commits (`<base_ref>..HEAD`) and changed-file stats
/// (`merge-base(<base_ref>, HEAD)..HEAD` or working tree when `include_working_tree` is true)
/// for synthesizing accurate PR titles and bodies. Resolves `<base>` with `origin/<base>` fallback.
pub fn collect_pr_branch_snapshot(
    worktree_dir: &str,
    base_branch: &str,
    include_working_tree: bool,
) -> PrBranchSnapshot {
    let base = base_branch.trim();
    if worktree_dir.trim().is_empty()
        || base.is_empty()
        || base.starts_with('-')
        || !Path::new(worktree_dir).exists()
        || !is_git_repo(worktree_dir)
    {
        return PrBranchSnapshot::default();
    }

    let Some(base_ref) = resolve_base_ref(worktree_dir, base) else {
        return PrBranchSnapshot::default();
    };

    let (commits, total_commits) = collect_branch_commits(worktree_dir, &base_ref);

    let from_ref = git_cmd(worktree_dir, &["merge-base", &base_ref, "HEAD"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(base_ref);

    let name_status_out = if include_working_tree {
        git_cmd(worktree_dir, &["diff", "--name-status", "-M", "-z", &from_ref])
    } else {
        git_cmd(
            worktree_dir,
            &["diff", "--name-status", "-M", "-z", &from_ref, "HEAD"],
        )
    };
    let status_map = name_status_out
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_name_status_z(&o.stdout))
        .unwrap_or_default();

    let numstat_out = if include_working_tree {
        git_cmd(worktree_dir, &["diff", "--numstat", "-M", "-z", &from_ref])
    } else {
        git_cmd(
            worktree_dir,
            &["diff", "--numstat", "-M", "-z", &from_ref, "HEAD"],
        )
    };
    let (mut files, mut total_additions, total_deletions) = numstat_out
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_numstat_z(&o.stdout, &status_map))
        .unwrap_or_default();

    if include_working_tree {
        if let Ok(untracked) =
            git_cmd(worktree_dir, &["ls-files", "--others", "--exclude-standard", "-z"])
        {
            if untracked.status.success() {
                for raw in untracked.stdout.split(|&b| b == 0) {
                    let rel = String::from_utf8_lossy(raw).trim().to_string();
                    if rel.is_empty() {
                        continue;
                    }
                    let full_path = Path::new(worktree_dir).join(&rel);
                    let (additions, is_binary) = match std::fs::read(&full_path) {
                        Ok(bytes) if bytes.len() <= 200_000 && !bytes.contains(&0) => {
                            let lines = String::from_utf8_lossy(&bytes).lines().count() as i64;
                            (lines, false)
                        }
                        Ok(_) => (0, true),
                        Err(_) => (0, false),
                    };
                    total_additions += additions;
                    files.push(PrChangedFileStat {
                        path: rel,
                        status: "A".to_string(),
                        additions,
                        deletions: 0,
                        is_binary,
                    });
                }
            }
        }
    }

    PrBranchSnapshot {
        commits,
        total_commits,
        files,
        total_additions,
        total_deletions,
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
    execute_pr_push_and_create_with_existing(worktree_dir, prepared, body, draft, None)
}

/// Network push + `gh` PR creation step that preserves any pre-existing PR/MR created by a
/// sub-agent (never overwriting its title/body) across both GitHub (`gh pr view`) and
/// non-GitHub / fallback hosts (`existing_pr_url`).
pub fn execute_pr_push_and_create_with_existing(
    worktree_dir: &str,
    prepared: PreparedPrPush,
    body: &str,
    draft: bool,
    existing_pr_url: Option<&str>,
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

    // 5.5 Preserve any valid pre-existing PR/MR URL recorded on the task (e.g., created by a
    // sub-agent on GitLab/Bitbucket or when `gh` is temporarily unavailable) without overwriting,
    // strictly rejecting compare/new-PR fallback links.
    if let Some(existing_url) = existing_pr_url
        .map(str::trim)
        .filter(|u| is_existing_pr_or_mr_url(u))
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

    #[test]
    fn test_collect_pr_branch_snapshot_captures_commits_renames_binary_and_untracked() {
        let repo = init_temp_repo("agent-teams-pr-snap-test");
        let repo_str = repo.to_string_lossy().to_string();

        // Add a baseline file to rename later
        fs::write(repo.join("old_name.txt"), "line1\nline2\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "chore: add baseline file"])
            .unwrap()
            .status
            .success());

        let wt_root = repo.with_extension("worktrees");
        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "snap1111-pr",
            "snapshot feature",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        // Commit 1: rename + new text file + binary file with commit body
        assert!(git_cmd(&wt.workdir, &["mv", "old_name.txt", "new_name.txt"])
            .unwrap()
            .status
            .success());
        fs::write(Path::new(&wt.workdir).join("added.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        fs::write(Path::new(&wt.workdir).join("logo.bin"), [0_u8, 1, 2, 3, 0, 9]).unwrap();
        assert!(git_cmd(&wt.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(
            &wt.workdir,
            &[
                "commit",
                "-m",
                "feat(pr): collect git snapshot",
                "-m",
                "Captures commits, renames, and binary files accurately."
            ]
        )
        .unwrap()
        .status
        .success());

        // Commit 2: second commit
        fs::write(Path::new(&wt.workdir).join("added.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n")
            .unwrap();
        assert!(git_cmd(&wt.workdir, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&wt.workdir, &["commit", "-m", "test(pr): add snapshot test"])
            .unwrap()
            .status
            .success());

        // Untracked working tree file
        fs::write(Path::new(&wt.workdir).join("draft_note.md"), "hello\nworld\n").unwrap();

        let committed_only = collect_pr_branch_snapshot(&wt.workdir, "main", false);
        assert_eq!(committed_only.total_commits, 2);
        assert_eq!(committed_only.commits.len(), 2);
        assert_eq!(committed_only.commits[0].subject, "feat(pr): collect git snapshot");
        assert!(committed_only.commits[0]
            .body
            .contains("Captures commits, renames, and binary files accurately."));
        assert_eq!(committed_only.commits[1].subject, "test(pr): add snapshot test");
        assert!(committed_only
            .files
            .iter()
            .any(|f| f.status == "R" && f.path == "old_name.txt -> new_name.txt"));
        assert!(committed_only
            .files
            .iter()
            .any(|f| f.path == "added.rs" && f.status == "A" && f.additions == 3));
        assert!(committed_only
            .files
            .iter()
            .any(|f| f.path == "logo.bin" && f.is_binary));
        assert!(!committed_only
            .files
            .iter()
            .any(|f| f.path == "draft_note.md"));

        let with_workdir = collect_pr_branch_snapshot(&wt.workdir, "main", true);
        assert!(with_workdir
            .files
            .iter()
            .any(|f| f.path == "draft_note.md" && f.status == "A" && f.additions == 2));

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_execute_pr_push_and_create_preserves_existing_pr_url_without_overwrite() {
        let repo = init_temp_repo("agent-teams-pr-reuse-test");
        let repo_str = repo.to_string_lossy().to_string();

        let bare = std::env::temp_dir().join(format!(
            "agent-teams-pr-reuse-bare-{}.git",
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

        let wt_root = repo.with_extension("worktrees");
        let wt = prepare_workdir_in_root(
            &repo_str,
            "demo",
            "reuse2222-pr",
            "existing pr feature",
            "worktree",
            0,
            None,
            &wt_root,
        )
        .unwrap();
        let br = wt.branch_name.clone().unwrap();

        fs::write(Path::new(&wt.workdir).join("change.txt"), "update\n").unwrap();
        let prepared =
            prepare_worktree_for_pr(&wt.workdir, "main", &br, "feat: update change").unwrap();
        let existing_url = "https://github.com/acme/demo/pull/99";
        let res = execute_pr_push_and_create_with_existing(
            &wt.workdir,
            prepared,
            "## Summary\n\nShould not overwrite existing PR",
            true,
            Some(existing_url),
        )
        .unwrap();

        assert_eq!(res.pr_url, existing_url);
        assert!(!res.created);
        assert!(!res.used_fallback_url);
        assert!(res.message.contains("复用已存在的 PR"));

        // Compare / new-PR fallback URLs MUST NOT be treated as an existing PR
        let prepared2 =
            prepare_worktree_for_pr(&wt.workdir, "main", &br, "feat: update change").unwrap();
        let compare_err = execute_pr_push_and_create_with_existing(
            &wt.workdir,
            prepared2,
            "## Summary\n\nBody",
            true,
            Some("https://github.com/acme/demo/compare/main...feat/x?expand=1"),
        )
        .expect_err("compare URL must not be reused as an existing PR");
        assert!(compare_err.to_string().contains("已推送至 origin"));

        let _ = cleanup_worktree(&repo_str, &wt.workdir, Some(&br), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }

    #[test]
    fn test_collect_pr_branch_snapshot_falls_back_to_origin_base_when_local_base_missing() {
        let repo = init_temp_repo("agent-teams-pr-origin-base-test");
        let repo_str = repo.to_string_lossy().to_string();

        let bare = std::env::temp_dir().join(format!(
            "agent-teams-pr-origin-base-bare-{}.git",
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

        // Switch onto a feature branch and delete local `main` so only `origin/main` remains
        assert!(git_cmd(&repo_str, &["checkout", "-b", "feat/origin-only"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["branch", "-D", "main"])
            .unwrap()
            .status
            .success());

        fs::write(repo.join("only_origin.rs"), "pub fn ok() -> bool { true }\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(
            git_cmd(&repo_str, &["commit", "-m", "feat(git): resolve origin base ref"])
                .unwrap()
                .status
                .success()
        );

        let snap = collect_pr_branch_snapshot(&repo_str, "main", false);
        assert_eq!(snap.total_commits, 1);
        assert_eq!(snap.commits.len(), 1);
        assert_eq!(snap.commits[0].subject, "feat(git): resolve origin base ref");
        assert_eq!(snap.files.len(), 1);
        assert_eq!(snap.files[0].path, "only_origin.rs");
        assert_eq!(snap.files[0].status, "A");
        assert_eq!(snap.total_additions, 1);

        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }
}
