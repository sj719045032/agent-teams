//! Remote URL parsing, Git host PR link generation, multi-account GitHub auth, and Git context inspection.

use super::{
    current_branch, detect_default_base_branch, git_cmd, is_dirty, is_git_repo,
    run_cmd_with_timeout, GH_AUTH_TIMEOUT, GH_CLI_TIMEOUT, GIT_PUSH_TIMEOUT,
};
use crate::models::{
    CiStatus, PushBranchResult, RemotePrCheckItem, RemotePrChecks, RemotePrInfo, TaskGitContext,
};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const GH_TOKEN_CACHE_TTL: Duration = Duration::from_secs(300);

struct CachedGhToken {
    token: String,
    cached_at: Instant,
}

fn gh_token_cache() -> &'static Mutex<HashMap<(String, String), CachedGhToken>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, String), CachedGhToken>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn invalidate_github_token_cache(host: &str, owner: &str) {
    let key = (host.to_ascii_lowercase(), owner.to_ascii_lowercase());
    gh_token_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHostKind {
    GitHub,
    GitLab,
    Bitbucket,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGitRemote {
    pub scheme: String,
    pub host: String,
    pub authority: String,
    pub repo_path: String,
    pub kind: GitHostKind,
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

pub fn parse_git_remote(remote_url: &str) -> Option<ParsedGitRemote> {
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

pub(super) fn sanitize_remote_for_display(remote_url: &str) -> String {
    if let Some(parsed) = parse_git_remote(remote_url) {
        format!("{}://{}/{}", parsed.scheme, parsed.authority, parsed.repo_path)
    } else {
        remote_url.trim().to_string()
    }
}

pub(super) fn count_commits_ahead(worktree_dir: &str, base_branch: &str) -> Option<u64> {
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

fn resolve_github_token_for_host_owner(
    repo_dir: &str,
    host: &str,
    owner: &str,
) -> Option<String> {
    let key = (host.to_ascii_lowercase(), owner.to_ascii_lowercase());
    {
        let cache = gh_token_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key) {
            if entry.cached_at.elapsed() < GH_TOKEN_CACHE_TTL {
                return Some(entry.token.clone());
            }
        }
    }

    let mut cmd = Command::new("gh");
    cmd.args(["auth", "token", "--hostname", host, "--user", owner])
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
        gh_token_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
            key,
            CachedGhToken {
                token: token.clone(),
                cached_at: Instant::now(),
            },
        );
        Some(token)
    }
}

/// Read-only lookup of a matching `gh` token for the remote's GitHub owner, cached in-process
/// per `(host, owner)` for 5 minutes (invalidated automatically on 401/NotAuthenticated).
/// NEVER runs `gh auth switch` or mutates global `gh` active account state.
pub(super) fn resolve_github_token_for_remote(repo_dir: &str, remote_url: &str) -> Option<String> {
    let (host, owner) = extract_github_owner(remote_url)?;
    resolve_github_token_for_host_owner(repo_dir, &host, &owner)
}

/// Runs `git push` with per-subprocess GitHub token injection when the repo owner
/// matches a locally authenticated `gh` user (token lives ONLY in child env, never argv/logs).
pub(super) fn git_push_with_auto_auth(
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

pub(super) fn run_gh_cmd(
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

/// Validates a persisted or discovered HTTP(S) PR/MR URL (Fail-Closed: rejects whitespace,
/// control characters, or non-HTTP(S) schemes).
pub fn is_valid_pr_url(raw: &str) -> bool {
    if raw.chars().any(char::is_control) {
        return false;
    }
    let trimmed = raw.trim();
    (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && !trimmed.chars().any(char::is_whitespace)
}

/// Strict Fail-Closed check verifying `raw` points to an already-created PR/MR resource
/// (e.g. `/pull/<id>`, `/pulls/<id>`, `/merge_requests/<id>`, `/pull-requests/<id>`,
/// `/pullrequest/<id>`), explicitly rejecting compare/new-PR fallback URLs, credentialed URLs,
/// and non-PR pages such as `/issues/<id>`.
pub fn is_existing_pr_or_mr_url(raw: &str) -> bool {
    if !is_valid_pr_url(raw) {
        return false;
    }
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or("");
    let Some((authority, path_raw)) = rest.split_once('/') else {
        return false;
    };
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let path_clean = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
    let segments: Vec<&str> = path_clean
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    // Need at least `<owner>/<repo>/<pr_kind>/<id>` (4 segments)
    if segments.len() < 4 {
        return false;
    }
    // Explicitly reject compare / new-PR creation links anywhere in the path
    if segments.iter().any(|s| s.eq_ignore_ascii_case("compare")) {
        return false;
    }
    for win in segments.windows(2) {
        let kind = win[0];
        let id = win[1];
        let is_pr_kind = kind.eq_ignore_ascii_case("pull")
            || kind.eq_ignore_ascii_case("pulls")
            || kind.eq_ignore_ascii_case("merge_requests")
            || kind.eq_ignore_ascii_case("pull-requests")
            || kind.eq_ignore_ascii_case("pullrequest");
        if is_pr_kind && id.parse::<u64>().ok().is_some_and(|n| n > 0) {
            return true;
        }
    }
    false
}

/// Pure local Git lookup returning the configured `origin` remote URL, if any.
pub fn get_origin_remote_url(repo_dir: &str) -> Option<String> {
    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return None;
    }
    git_cmd(repo_dir, &["remote", "get-url", "origin"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Pure local (~1ms) Git check determining whether `branch_name` has a local remote-tracking ref
/// (`refs/remotes/origin/<branch>` or a configured `<branch>@{upstream}` on any remote).
pub fn has_remote_tracking_branch(repo_dir: &str, branch_name: &str) -> bool {
    let branch = branch_name.trim();
    if branch.is_empty()
        || branch.starts_with('-')
        || branch
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return false;
    }
    let origin_ref = format!("refs/remotes/origin/{}", branch);
    if git_cmd(repo_dir, &["show-ref", "--verify", "--quiet", &origin_ref])
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return true;
    }
    let upstream_ref = format!("{}@{{upstream}}", branch);
    git_cmd(repo_dir, &["rev-parse", "--verify", "--quiet", &upstream_ref])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn extract_http_url_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &text[i..];
        let prefix_len = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            let step = rest.chars().next().map_or(1, char::len_utf8);
            i += step;
            continue;
        };

        let mut end = i + prefix_len;
        for (offset, ch) in text[i + prefix_len..].char_indices() {
            if !ch.is_ascii()
                || ch.is_ascii_whitespace()
                || ch.is_ascii_control()
                || matches!(
                    ch,
                    ')' | ']' | '>' | '"' | '\'' | '`' | '<' | '[' | '(' | '{' | '}' | '\\'
                )
            {
                end = i + prefix_len + offset;
                break;
            }
            end = i + prefix_len + offset + ch.len_utf8();
        }
        let raw_token = text[i..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if raw_token.len() > prefix_len {
            tokens.push(raw_token);
        }
        i = end.max(i + prefix_len);
    }
    tokens
}

fn looks_like_any_pr_or_mr_url(token: &str) -> bool {
    if parse_github_pr_url(token).is_some() {
        return true;
    }
    let Some(rest) = token
        .strip_prefix("https://")
        .or_else(|| token.strip_prefix("http://"))
    else {
        return false;
    };
    let Some((_, path_raw)) = rest.split_once('/') else {
        return false;
    };
    let path_clean = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
    let segments: Vec<&str> = path_clean
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    // GitLab: <group...>/<repo>/-/merge_requests/<positive_int>
    if let Some(pos) = segments.windows(2).position(|w| w == ["-", "merge_requests"]) {
        if pos >= 2 {
            if let Some(num) = segments.get(pos + 2).and_then(|s| s.parse::<u64>().ok()) {
                if num > 0 {
                    return true;
                }
            }
        }
    }
    // Bitbucket: <workspace>/<repo>/pull-requests/<positive_int>
    if let Some(pos) = segments.iter().position(|s| *s == "pull-requests") {
        if pos >= 2 {
            if let Some(num) = segments.get(pos + 1).and_then(|s| s.parse::<u64>().ok()) {
                if num > 0 {
                    return true;
                }
            }
        }
    }
    false
}

/// Lightweight signal detector used ONLY to decide whether a finished worker turn may have
/// created a PR/MR (e.g., `gh pr create`, `glab mr create`, or a PR/MR URL in output/reply).
/// Never writes to DB on its own without authoritative verification or strict same-origin matching.
pub fn text_hints_pr_creation(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("gh pr create") || lower.contains("glab mr create") {
        return true;
    }
    extract_http_url_tokens(text)
        .into_iter()
        .any(looks_like_any_pr_or_mr_url)
}

/// Extracts and canonicalizes the latest PR/MR URL from `text` ONLY when its host, optional port,
/// repository path, and PR/MR path structure strictly match `remote_url`.
///
/// Rejects embedded credentials, `/compare/...`, `/new`, `/issues/...`, and cross-repo URLs.
pub fn extract_same_origin_pr_url_from_text(text: &str, remote_url: &str) -> Option<String> {
    let remote = parse_git_remote(remote_url)?;
    if remote.kind == GitHostKind::Other {
        return None;
    }
    let repo_segments: Vec<&str> = remote.repo_path.split('/').collect();
    if repo_segments.len() < 2 {
        return None;
    }
    let remote_has_port = remote.authority.contains(':');
    let trimmed_remote = remote_url.trim();
    let remote_is_http =
        trimmed_remote.starts_with("https://") || trimmed_remote.starts_with("http://");

    for token in extract_http_url_tokens(text).into_iter().rev() {
        if !is_valid_pr_url(token) {
            continue;
        }
        let (scheme, rest) = if let Some(r) = token.strip_prefix("https://") {
            ("https", r)
        } else if let Some(r) = token.strip_prefix("http://") {
            ("http", r)
        } else {
            continue;
        };
        let Some((authority, path_raw)) = rest.split_once('/') else {
            continue;
        };
        // Reject credentialed URLs (`user:pass@host`) so secrets are never persisted.
        if authority.is_empty() || authority.contains('@') {
            continue;
        }
        let (cand_host, cand_port_opt) = match authority.split_once(':') {
            Some((h, p)) => {
                if p.is_empty()
                    || !p.bytes().all(|b| b.is_ascii_digit())
                    || p.parse::<u16>().ok().is_none_or(|n| n == 0)
                {
                    continue;
                }
                (h, Some(p))
            }
            None => (authority, None),
        };
        if cand_host.is_empty() || !cand_host.eq_ignore_ascii_case(&remote.host) {
            continue;
        }
        if remote_has_port {
            if !authority.eq_ignore_ascii_case(&remote.authority) {
                continue;
            }
        } else if remote_is_http && cand_port_opt.is_some() {
            // Explicit HTTP(S) remote without a custom port uses the default port;
            // reject cross-origin explicit ports (e.g. `:9999`).
            continue;
        }

        let path_clean = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
        let segments: Vec<&str> = path_clean
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if segments.len() <= repo_segments.len() {
            continue;
        }
        let prefix_matches = segments
            .iter()
            .zip(repo_segments.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if !prefix_matches {
            continue;
        }
        let suffix = &segments[repo_segments.len()..];
        let matched_repo_path = segments[..repo_segments.len()].join("/");

        let canonical_suffix = match remote.kind {
            GitHostKind::GitHub => {
                if suffix.len() >= 2 && suffix[0] == "pull" {
                    suffix[1]
                        .parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)
                        .map(|n| format!("pull/{}", n))
                } else {
                    None
                }
            }
            GitHostKind::GitLab => {
                if suffix.len() >= 3 && suffix[0] == "-" && suffix[1] == "merge_requests" {
                    suffix[2]
                        .parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)
                        .map(|n| format!("-/merge_requests/{}", n))
                } else {
                    None
                }
            }
            GitHostKind::Bitbucket => {
                if suffix.len() >= 2 && suffix[0] == "pull-requests" {
                    suffix[1]
                        .parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)
                        .map(|n| format!("pull-requests/{}", n))
                } else {
                    None
                }
            }
            GitHostKind::Other => None,
        };

        if let Some(canon_suffix) = canonical_suffix {
            return Some(format!(
                "{}://{}/{}/{}",
                scheme, authority, matched_repo_path, canon_suffix
            ));
        }
    }

    None
}

pub(super) fn extract_http_url_from_text(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("https://") || line.starts_with("http://"))
        .map(str::to_string)
}

#[cfg(test)]
fn parse_gh_pr_state_json(stdout: &[u8]) -> Option<String> {
    parse_gh_pr_info_json(stdout).map(|info| info.state)
}

/// Structured Fail-Closed error classification for read-only remote PR status lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemotePrLookupError {
    /// Directory is not a git repo, lacks `origin`, lacks a PR/branch reference, or is not GitHub.
    UnsupportedRemote,
    /// `gh` CLI binary is not installed or unavailable in PATH.
    CliUnavailable,
    /// `gh` CLI is not authenticated for the target GitHub host.
    NotAuthenticated,
    /// GitHub API rate limit (primary or secondary) exceeded.
    RateLimited,
    /// Network offline, DNS resolution failure, connection error, or CLI wall-clock timeout.
    NetworkOrTimeout,
    /// Other non-zero CLI failure or malformed JSON response.
    Other(String),
}

pub(crate) fn classify_gh_pr_view_stderr(stderr: &str) -> RemotePrLookupError {
    let trimmed = stderr.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("http 429")
    {
        return RemotePrLookupError::RateLimited;
    }
    if lower.contains("gh auth login")
        || lower.contains("not logged into")
        || lower.contains("bad credentials")
        || lower.contains("http 401")
        || lower.contains("token is invalid")
        || lower.contains("requires authentication")
        || lower.contains("authentication failed")
    {
        return RemotePrLookupError::NotAuthenticated;
    }
    if lower.contains("could not resolve host")
        || lower.contains("no such host")
        || lower.contains("no route to host")
        || lower.contains("network is unreachable")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("connection timed out")
        || lower.contains("i/o timeout")
        || lower.contains("tls handshake timeout")
        || lower.contains("context deadline exceeded")
        || lower.contains("client.timeout exceeded")
        || lower.contains("error connecting to")
        || lower.contains("dial tcp")
        || lower.contains("failed to connect")
        || lower.contains("temporary failure in name resolution")
        || lower.contains("unexpected eof")
    {
        return RemotePrLookupError::NetworkOrTimeout;
    }
    let snippet: String = trimmed.chars().take(160).collect();
    RemotePrLookupError::Other(snippet)
}

/// Parses `gh pr view --json url,state,mergedAt,headRefOid` output into structured [`RemotePrInfo`].
pub(crate) fn parse_gh_pr_info_json(stdout: &[u8]) -> Option<RemotePrInfo> {
    let val = serde_json::from_slice::<serde_json::Value>(stdout).ok()?;
    let raw = val.get("state").and_then(|v| v.as_str())?.trim();
    let state = match raw.to_ascii_uppercase().as_str() {
        "OPEN" => "open".to_string(),
        "MERGED" => "merged".to_string(),
        "CLOSED" => "closed".to_string(),
        _ => return None,
    };
    let url = val
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .map(str::to_string);
    let merged_at = val
        .get("mergedAt")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let head_ref_oid = val
        .get("headRefOid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(RemotePrInfo {
        url,
        state,
        merged_at,
        head_ref_oid,
    })
}

fn resolve_github_remote_url(repo_dir: &str) -> std::result::Result<String, RemotePrLookupError> {
    if !Path::new(repo_dir).exists() || !is_git_repo(repo_dir) {
        return Err(RemotePrLookupError::UnsupportedRemote);
    }
    let remote_url = git_cmd(repo_dir, &["remote", "get-url", "origin"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or(RemotePrLookupError::UnsupportedRemote)?;
    let is_github = parse_git_remote(&remote_url)
        .map(|p| p.kind == GitHostKind::GitHub)
        .unwrap_or(false);
    if !is_github {
        return Err(RemotePrLookupError::UnsupportedRemote);
    }
    Ok(remote_url)
}

fn validate_pr_target<'a>(
    branch_name: Option<&'a str>,
    pr_url: Option<&'a str>,
) -> std::result::Result<&'a str, RemotePrLookupError> {
    let pr_ref = pr_url.filter(|s| !s.trim().is_empty());
    let br_ref = branch_name.filter(|s| !s.trim().is_empty());
    let raw_target = pr_ref
        .or(br_ref)
        .ok_or(RemotePrLookupError::UnsupportedRemote)?;
    if raw_target.chars().any(char::is_control) {
        return Err(RemotePrLookupError::UnsupportedRemote);
    }
    let target = raw_target.trim();
    if target.is_empty() || target.starts_with('-') || target.chars().any(char::is_whitespace) {
        return Err(RemotePrLookupError::UnsupportedRemote);
    }
    Ok(target)
}

/// Read-only lookup of GitHub PR state, `mergedAt`, and `headRefOid` via `gh pr view`
/// (using per-subprocess matching `GH_TOKEN`, never mutating global `gh` active account state).
///
/// Prefers explicit `pr_url` over `branch_name` so deleted or reused branch names never
/// mis-resolve to an unrelated historical PR. Returns structured [`RemotePrLookupError`] on
/// offline, unauthenticated, rate-limited, or missing-CLI conditions so callers fail closed.
pub fn probe_github_pr_info(
    repo_dir: &str,
    branch_name: Option<&str>,
    pr_url: Option<&str>,
) -> std::result::Result<RemotePrInfo, RemotePrLookupError> {
    let remote_url = resolve_github_remote_url(repo_dir)?;
    let target = validate_pr_target(branch_name, pr_url)?;
    let token = resolve_github_token_for_remote(repo_dir, &remote_url);

    let out = match run_gh_cmd(
        repo_dir,
        &[
            "pr",
            "view",
            "--json",
            "url,state,mergedAt,headRefOid",
            "--",
            target,
        ],
        token.as_deref(),
    ) {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(RemotePrLookupError::CliUnavailable);
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            return Err(RemotePrLookupError::NetworkOrTimeout);
        }
        Err(err) => {
            return Err(RemotePrLookupError::Other(err.to_string()));
        }
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let err = classify_gh_pr_view_stderr(&stderr);
        if err == RemotePrLookupError::NotAuthenticated {
            if let Some((host, owner)) = extract_github_owner(&remote_url) {
                invalidate_github_token_cache(&host, &owner);
            }
        }
        return Err(err);
    }

    parse_gh_pr_info_json(&out.stdout)
        .ok_or_else(|| RemotePrLookupError::Other("invalid gh pr view json".to_string()))
}

/// Parses a GitHub Pull Request URL (`https://<host>/<owner>/<repo>/pull/<number>`) into
/// `(host, owner, repo, pr_number)`.
pub fn parse_github_pr_url(pr_url: &str) -> Option<(String, String, String, u64)> {
    let trimmed = pr_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let (authority, path_raw) = rest.split_once('/')?;
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host_and_port.split(':').next()?.trim();
    if host.is_empty() || classify_git_host(host) != GitHostKind::GitHub {
        return None;
    }
    let path_clean = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
    let segments: Vec<&str> = path_clean
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if segments.len() < 4 || segments[2] != "pull" {
        return None;
    }
    let owner = segments[0];
    let repo = segments[1];
    let valid_ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid_ident(owner) || !valid_ident(repo) {
        return None;
    }
    let number = segments[3].parse::<u64>().ok()?;
    if number == 0 {
        return None;
    }
    Some((
        host.to_ascii_lowercase(),
        owner.to_string(),
        repo.to_string(),
        number,
    ))
}

fn parse_graphql_pr_node(val: &serde_json::Value) -> Option<RemotePrInfo> {
    let raw = val.get("state").and_then(|v| v.as_str())?.trim();
    let state = match raw.to_ascii_uppercase().as_str() {
        "OPEN" => "open".to_string(),
        "MERGED" => "merged".to_string(),
        "CLOSED" => "closed".to_string(),
        _ => return None,
    };
    let url = val
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .map(str::to_string);
    let merged_at = val
        .get("mergedAt")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let head_ref_oid = val
        .get("headRefOid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(RemotePrInfo {
        url,
        state,
        merged_at,
        head_ref_oid,
    })
}

/// Parses a batched `gh api graphql` response containing aliased `pr_<idx>` pullRequest nodes
/// back into a map keyed by `task_id`.
pub fn parse_github_prs_batch_graphql_json(
    stdout: &[u8],
    targets: &[(String, u64)],
) -> Option<HashMap<String, RemotePrInfo>> {
    let root = serde_json::from_slice::<serde_json::Value>(stdout).ok()?;
    let repo_node = root.get("data")?.get("repository")?;
    let mut out = HashMap::with_capacity(targets.len());
    for (idx, (task_id, _)) in targets.iter().enumerate() {
        let alias = format!("pr_{}", idx);
        if let Some(node) = repo_node.get(&alias) {
            if let Some(info) = parse_graphql_pr_node(node) {
                out.insert(task_id.clone(), info);
            }
        }
    }
    Some(out)
}

/// Batch-queries multiple GitHub Pull Requests belonging to the explicit `(host, owner, repo)`
/// parsed from each task's `pr_url` in a single `gh api graphql` request (returning
/// `target_key -> RemotePrInfo`).
///
/// Uses the explicit `(host, owner, repo)` rather than reading `origin`, so Fork workflows
/// (where `origin` is `fork-user/repo` but `pr_url` points to `upstream-org/repo/pull/42`)
/// always query the exact target upstream repository.
pub fn probe_github_prs_batch(
    repo_dir: &str,
    host: &str,
    owner: &str,
    repo: &str,
    targets: &[(String, u64)],
) -> std::result::Result<HashMap<String, RemotePrInfo>, RemotePrLookupError> {
    if targets.is_empty() {
        return Ok(HashMap::new());
    }
    let host_trimmed = host.trim();
    let owner_trimmed = owner.trim();
    let repo_trimmed = repo.trim();
    let valid_host = !host_trimmed.is_empty()
        && host_trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        && classify_git_host(host_trimmed) == GitHostKind::GitHub;
    let valid_ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid_host || !valid_ident(owner_trimmed) || !valid_ident(repo_trimmed) {
        return Err(RemotePrLookupError::UnsupportedRemote);
    }

    // Prefer a cached `gh` token matching `(host, owner)`; for fork-to-upstream org PRs where
    // the local user's `gh` account matches `origin`'s owner on the same GitHub host, fall back
    // to that same-host owner's token without overriding the GraphQL target `(owner, repo)`.
    let mut token_owner: Option<String> = None;
    let mut token = resolve_github_token_for_host_owner(repo_dir, host_trimmed, owner_trimmed);
    if token.is_some() {
        token_owner = Some(owner_trimmed.to_string());
    } else if let Ok(origin_url) = resolve_github_remote_url(repo_dir) {
        if let Some((origin_host, origin_owner)) = extract_github_owner(&origin_url) {
            if origin_host.eq_ignore_ascii_case(host_trimmed) {
                if let Some(origin_tok) =
                    resolve_github_token_for_host_owner(repo_dir, &origin_host, &origin_owner)
                {
                    token = Some(origin_tok);
                    token_owner = Some(origin_owner);
                }
            }
        }
    }

    let mut all_results: HashMap<String, RemotePrInfo> = HashMap::with_capacity(targets.len());

    // Chunk up to 50 PRs per GraphQL query to keep payloads compact and within GitHub limits.
    for chunk in targets.chunks(50) {
        let mut fields = String::new();
        for (idx, (_, number)) in chunk.iter().enumerate() {
            fields.push_str(&format!(
                "pr_{idx}: pullRequest(number: {number}) {{ url state mergedAt headRefOid }}\n"
            ));
        }
        let query = format!(
            "query($owner: String!, $repo: String!) {{ repository(owner: $owner, name: $repo) {{ {} }} }}",
            fields
        );
        let query_arg = format!("query={}", query);
        let owner_arg = format!("owner={}", owner_trimmed);
        let repo_arg = format!("repo={}", repo_trimmed);

        let out = match run_gh_cmd(
            repo_dir,
            &[
                "api",
                "graphql",
                "--hostname",
                host_trimmed,
                "-f",
                &query_arg,
                "-f",
                &owner_arg,
                "-f",
                &repo_arg,
            ],
            token.as_deref(),
        ) {
            Ok(out) => out,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(RemotePrLookupError::CliUnavailable);
            }
            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                return Err(RemotePrLookupError::NetworkOrTimeout);
            }
            Err(err) => {
                return Err(RemotePrLookupError::Other(err.to_string()));
            }
        };

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let err = classify_gh_pr_view_stderr(&stderr);
            if err == RemotePrLookupError::NotAuthenticated {
                invalidate_github_token_cache(host_trimmed, owner_trimmed);
                if let Some(ref tok_owner) = token_owner {
                    invalidate_github_token_cache(host_trimmed, tok_owner);
                }
            }
            return Err(err);
        }

        let parsed_chunk = parse_github_prs_batch_graphql_json(&out.stdout, chunk)
            .ok_or_else(|| RemotePrLookupError::Other("invalid gh graphql batch json".to_string()))?;
        all_results.extend(parsed_chunk);
    }

    Ok(all_results)
}

/// Extracts a strictly numeric GitHub Actions workflow `run_id` from a check details URL
/// (e.g. `https://github.com/org/repo/actions/runs/123456789/job/987654321`).
pub fn extract_github_actions_run_id(link: &str) -> Option<String> {
    let trimmed = link.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return None;
    }
    let marker = "/actions/runs/";
    let idx = trimmed.find(marker)?;
    let rest = &trimmed[idx + marker.len()..];
    let candidate = rest
        .split(['/', '?', '#'])
        .next()
        .map(str::trim)
        .unwrap_or_default();
    if candidate.is_empty() || !candidate.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(candidate.to_string())
}

/// Strips ANSI CSI/OSC escape sequences and bare CR (`\r`) characters so failed CI logs stay
/// clean in SQLite, UI, and transient prompts.
pub fn strip_ansi_escape_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                // CSI sequence: ESC [ ... final byte in 0x40..=0x7E
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                    continue;
                }
                // OSC sequence: ESC ] ... (BEL `\x07` or ST `ESC \`)
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && matches!(chars.peek(), Some('\\')) {
                            chars.next();
                            break;
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        if c == '\r' {
            continue;
        }
        out.push(c);
    }
    out
}

/// Truncates `input` from the end (tail) to at most `max_bytes` on a valid UTF-8 boundary.
pub(crate) fn truncate_tail_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || input.is_empty() {
        return String::new();
    }
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut start = input.len() - max_bytes;
    while start < input.len() && !input.is_char_boundary(start) {
        start += 1;
    }
    input[start..].to_string()
}

/// Parses `gh pr checks --json name,state,bucket,link,workflow,description` JSON array into
/// an aggregated [`RemotePrChecks`] summary.
pub fn parse_gh_pr_checks_json(stdout: &[u8]) -> Option<RemotePrChecks> {
    let val = serde_json::from_slice::<serde_json::Value>(stdout).ok()?;
    let arr = val.as_array()?;

    let mut checks = Vec::with_capacity(arr.len());
    let mut passed_checks = 0usize;
    let mut failed_checks = 0usize;
    let mut pending_checks = 0usize;
    let mut cancelled_checks = 0usize;
    let mut failed_check_names: Vec<String> = Vec::new();
    let mut primary_failed_run_id: Option<String> = None;

    for item in arr {
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unnamed-check")
            .to_string();
        let workflow = item
            .get("workflow")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let bucket = item
            .get("bucket")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let state = item
            .get("state")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_ascii_uppercase();
        let description = item
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let link = item
            .get("link")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            .map(str::to_string);

        let is_fail = bucket == "fail"
            || (bucket.is_empty()
                && matches!(
                    state.as_str(),
                    "FAILURE" | "ERROR" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
                ));
        let is_pending = !is_fail
            && (bucket == "pending"
                || (bucket.is_empty()
                    && matches!(
                        state.as_str(),
                        "PENDING" | "QUEUED" | "IN_PROGRESS" | "WAITING" | "REQUESTED"
                    )));
        let is_cancel = !is_fail
            && !is_pending
            && (bucket == "cancel" || (bucket.is_empty() && state == "CANCELLED"));
        let is_pass = !is_fail
            && !is_pending
            && !is_cancel
            && (matches!(bucket.as_str(), "pass" | "skipping")
                || (bucket.is_empty()
                    && matches!(state.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED")));

        if is_fail {
            failed_checks += 1;
            let display_name = if workflow.is_empty() || workflow == name {
                name.clone()
            } else {
                format!("{} / {}", workflow, name)
            };
            if !failed_check_names.iter().any(|existing| existing == &display_name) {
                failed_check_names.push(display_name);
            }
            if primary_failed_run_id.is_none() {
                if let Some(ref url) = link {
                    primary_failed_run_id = extract_github_actions_run_id(url);
                }
            }
        } else if is_pending {
            pending_checks += 1;
        } else if is_cancel {
            cancelled_checks += 1;
        } else if is_pass {
            passed_checks += 1;
        }

        checks.push(RemotePrCheckItem {
            name,
            workflow,
            bucket,
            state,
            description,
            link,
        });
    }

    // Canonicalize order so GitHub API ordering jitter never invalidates Stage-2 log caches.
    failed_check_names.sort();

    let status = if checks.is_empty() {
        CiStatus::Unknown
    } else if failed_checks > 0 {
        CiStatus::Failing
    } else if pending_checks > 0 {
        CiStatus::Pending
    } else if cancelled_checks > 0 {
        // Never report green `Passing` when any check was cancelled.
        CiStatus::Unknown
    } else if passed_checks > 0 {
        CiStatus::Passing
    } else {
        CiStatus::Unknown
    };

    Some(RemotePrChecks {
        status,
        total_checks: checks.len(),
        passed_checks,
        failed_checks,
        pending_checks,
        failed_check_names,
        primary_failed_run_id,
        checks,
    })
}

/// Builds a bounded, human- and worker-readable failure summary combining failed check names
/// and the tail of `gh run view --log-failed` (when available).
pub fn format_ci_failure_summary(
    checks: &RemotePrChecks,
    failed_log: Option<&str>,
    max_bytes: usize,
) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let mut header = String::new();
    if !checks.failed_check_names.is_empty() {
        header.push_str("Failed checks: ");
        header.push_str(&checks.failed_check_names.join(", "));
    }

    let cleaned_log = failed_log
        .map(strip_ansi_escape_codes)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    match cleaned_log {
        Some(log_text) => {
            if header.is_empty() {
                truncate_tail_utf8_bytes(&log_text, max_bytes)
            } else {
                let prefix = format!("{}\n\n", header);
                if prefix.len() >= max_bytes {
                    return truncate_tail_utf8_bytes(&header, max_bytes);
                }
                let budget = max_bytes - prefix.len();
                let tail = truncate_tail_utf8_bytes(&log_text, budget);
                format!("{}{}", prefix, tail)
            }
        }
        None => {
            let mut details: Vec<String> = Vec::new();
            for c in &checks.checks {
                let is_fail = c.bucket == "fail"
                    || (c.bucket.is_empty()
                        && matches!(
                            c.state.as_str(),
                            "FAILURE"
                                | "ERROR"
                                | "TIMED_OUT"
                                | "ACTION_REQUIRED"
                                | "STARTUP_FAILURE"
                        ));
                if !is_fail {
                    continue;
                }
                let mut line = if c.workflow.is_empty() || c.workflow == c.name {
                    c.name.clone()
                } else {
                    format!("{} / {}", c.workflow, c.name)
                };
                if !c.description.is_empty() {
                    line.push_str(&format!(": {}", c.description));
                }
                if let Some(ref link) = c.link {
                    line.push_str(&format!(" ({})", link));
                }
                details.push(line);
            }
            let combined = if details.is_empty() {
                header
            } else {
                details.join("\n")
            };
            truncate_tail_utf8_bytes(&combined, max_bytes)
        }
    }
}

/// Stage-1 read-only remote CI check lookup via `gh pr checks --json`.
///
/// Handles `gh pr checks` exit code `8` (checks pending) and `1` (checks failed) gracefully
/// whenever valid JSON is emitted on stdout, and treats `"no checks reported"` as `CiStatus::Unknown`.
pub fn probe_github_pr_checks(
    repo_dir: &str,
    branch_name: Option<&str>,
    pr_url: Option<&str>,
) -> std::result::Result<RemotePrChecks, RemotePrLookupError> {
    let remote_url = resolve_github_remote_url(repo_dir)?;
    let target = validate_pr_target(branch_name, pr_url)?;
    let token = resolve_github_token_for_remote(repo_dir, &remote_url);

    let out = match run_gh_cmd(
        repo_dir,
        &[
            "pr",
            "checks",
            "--json",
            "name,state,bucket,link,workflow,description",
            "--",
            target,
        ],
        token.as_deref(),
    ) {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(RemotePrLookupError::CliUnavailable);
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            return Err(RemotePrLookupError::NetworkOrTimeout);
        }
        Err(err) => {
            return Err(RemotePrLookupError::Other(err.to_string()));
        }
    };

    if let Some(parsed) = parse_gh_pr_checks_json(&out.stdout) {
        return Ok(parsed);
    }

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.to_ascii_lowercase().contains("no checks reported") {
            return Ok(RemotePrChecks::default());
        }
        return Err(classify_gh_pr_view_stderr(&stderr));
    }

    Err(RemotePrLookupError::Other(
        "invalid gh pr checks json".to_string(),
    ))
}

/// Stage-2 lazy failed-step log fetcher via `gh run view <run_id> --log-failed`.
///
/// MUST ONLY be invoked when Stage-1 (`probe_github_pr_checks`) reports `CiStatus::Failing`.
/// Strictly validates `run_id` is ASCII digits before spawning `gh`.
pub fn fetch_github_run_failed_log(
    repo_dir: &str,
    run_id: &str,
) -> std::result::Result<String, RemotePrLookupError> {
    let clean_run_id = run_id.trim();
    if clean_run_id.is_empty() || !clean_run_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RemotePrLookupError::UnsupportedRemote);
    }
    let remote_url = resolve_github_remote_url(repo_dir)?;
    let token = resolve_github_token_for_remote(repo_dir, &remote_url);

    let out = match run_gh_cmd(
        repo_dir,
        &["run", "view", clean_run_id, "--log-failed"],
        token.as_deref(),
    ) {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(RemotePrLookupError::CliUnavailable);
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            return Err(RemotePrLookupError::NetworkOrTimeout);
        }
        Err(err) => {
            return Err(RemotePrLookupError::Other(err.to_string()));
        }
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(classify_gh_pr_view_stderr(&stderr));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let cleaned = strip_ansi_escape_codes(&raw);
    Ok(truncate_tail_utf8_bytes(cleaned.trim(), 4096))
}

/// Convenience wrapper around [`probe_github_pr_info`] returning `Option<RemotePrInfo>`
/// (Fail-Closed: any offline, unauthenticated, rate-limit, or CLI error yields `None`).
pub fn inspect_github_pr_info(
    repo_dir: &str,
    branch_name: Option<&str>,
    pr_url: Option<&str>,
) -> Option<RemotePrInfo> {
    probe_github_pr_info(repo_dir, branch_name, pr_url).ok()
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
            branch_merged: false,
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
        (Some(_), Some(pr_ref)) => inspect_github_pr_info(repo_dir, excluded_branch, Some(pr_ref))
            .map(|info| info.state),
        _ => None,
    };

    TaskGitContext {
        has_remote,
        default_base_branch,
        target_branches,
        pr_state,
        branch_merged: false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::init_temp_repo;
    use super::*;
    use std::fs;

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
        assert!(build_web_pr_url(
            "https://git.example.org/org/repo.git",
            "main",
            "agent/a",
            "t"
        )
        .is_none());
        assert!(build_web_pr_url("/local/bare/repo.git", "main", "agent/a", "t").is_none());
        assert!(build_web_pr_url("file:///tmp/repo", "main", "agent/a", "t").is_none());
        assert!(build_web_pr_url("git@github.com:acme/repo.git", "", "agent/a", "t").is_none());
        assert!(
            build_web_pr_url("git@github.com:acme/repo.git", "main", "   ", "t").is_none()
        );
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
    fn test_detect_default_base_branch_and_inspect_git_context() {
        // 1. Repo with `master` as sole branch (no remote) -> detects `master`
        let repo =
            std::env::temp_dir().join(format!("agent-teams-master-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&repo).unwrap();
        let repo_str = repo.to_string_lossy().to_string();
        assert!(git_cmd(&repo_str, &["init", "-b", "master"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["config", "user.email", "test@local"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["config", "user.name", "Test"])
            .unwrap()
            .status
            .success());
        fs::write(repo.join("a.txt"), "hello\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "init"]).unwrap().status.success());

        assert_eq!(detect_default_base_branch(&repo_str), "master");

        // Local-only repo context: has_remote = false, default_base_branch = master
        let local_ctx =
            inspect_git_context(&repo_str, Some("feat/my-task-1234"), Some("master"), None);
        assert!(!local_ctx.has_remote);
        assert_eq!(local_ctx.default_base_branch, "master");
        assert_eq!(local_ctx.target_branches, vec!["master".to_string()]);
        assert_eq!(local_ctx.pr_state, None);

        // 2. Add bare remote with `origin/HEAD -> origin/develop` + extra branches + legacy agent/*
        let bare = std::env::temp_dir()
            .join(format!("agent-teams-ctx-bare-{}.git", uuid::Uuid::new_v4()));
        fs::create_dir_all(&bare).unwrap();
        let bare_str = bare.to_string_lossy().to_string();
        assert!(git_cmd(&bare_str, &["init", "--bare"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["remote", "add", "origin", &bare_str])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["branch", "develop"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "release/v1"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "agent/legacy-1234"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["branch", "feat/current-ab12"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["push", "origin", "master", "develop", "release/v1"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(
            &repo_str,
            &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/develop"]
        )
        .unwrap()
        .status
        .success());

        // origin/HEAD wins over current branch `master`
        assert_eq!(detect_default_base_branch(&repo_str), "develop");

        let ctx = inspect_git_context(&repo_str, Some("feat/current-ab12"), Some("master"), None);
        assert!(ctx.has_remote);
        assert_eq!(ctx.default_base_branch, "develop");
        assert_eq!(ctx.target_branches[0], "master");
        assert_eq!(ctx.target_branches[1], "develop");
        assert!(ctx.target_branches.contains(&"release/v1".to_string()));
        assert!(!ctx.target_branches.contains(&"feat/current-ab12".to_string()));
        assert!(!ctx.target_branches.contains(&"agent/legacy-1234".to_string()));
        assert!(!ctx.target_branches.contains(&"HEAD".to_string()));
        assert!(ctx.target_branches.len() <= 15);

        // PR state & headRefOid JSON parsing helper
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"OPEN"}"#).as_deref(), Some("open"));
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"MERGED"}"#).as_deref(), Some("merged"));
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"CLOSED"}"#).as_deref(), Some("closed"));
        assert_eq!(parse_gh_pr_state_json(br#"{"state":"UNKNOWN"}"#), None);
        assert_eq!(parse_gh_pr_state_json(b"not-json"), None);

        let full_pr = parse_gh_pr_info_json(
            br#"{"url":"https://github.com/acme/repo/pull/99","state":"MERGED","mergedAt":"2026-12-30T01:23:45Z","headRefOid":"abc123def456"}"#,
        )
        .expect("full PR JSON should parse");
        assert_eq!(full_pr.state, "merged");
        assert!(full_pr.is_merged());
        assert_eq!(
            full_pr.url.as_deref(),
            Some("https://github.com/acme/repo/pull/99")
        );
        assert_eq!(full_pr.merged_at.as_deref(), Some("2026-12-30T01:23:45Z"));
        assert_eq!(full_pr.head_ref_oid.as_deref(), Some("abc123def456"));

        let open_pr = parse_gh_pr_info_json(
            br#"{"state":"OPEN","mergedAt":null,"headRefOid":"111222"}"#,
        )
        .expect("open PR JSON with null mergedAt should parse");
        assert!(!open_pr.is_merged());
        assert_eq!(open_pr.merged_at, None);

        // Structured stderr classification for silent Fail-Closed handling
        assert_eq!(
            classify_gh_pr_view_stderr("GraphQL: API rate limit exceeded for user ID 123"),
            RemotePrLookupError::RateLimited
        );
        assert_eq!(
            classify_gh_pr_view_stderr("HTTP 429: Too Many Requests"),
            RemotePrLookupError::RateLimited
        );
        assert_eq!(
            classify_gh_pr_view_stderr("To get started with GitHub CLI, please run: gh auth login"),
            RemotePrLookupError::NotAuthenticated
        );
        assert_eq!(
            classify_gh_pr_view_stderr("You are not logged into any GitHub hosts."),
            RemotePrLookupError::NotAuthenticated
        );
        assert_eq!(
            classify_gh_pr_view_stderr("Post \"https://api.github.com/graphql\": dial tcp: lookup api.github.com: no such host"),
            RemotePrLookupError::NetworkOrTimeout
        );
        assert_eq!(
            classify_gh_pr_view_stderr("Get \"https://api.github.com/\": net/http: TLS handshake timeout"),
            RemotePrLookupError::NetworkOrTimeout
        );
        assert_eq!(
            classify_gh_pr_view_stderr("Post \"https://api.github.com/graphql\": context deadline exceeded (Client.Timeout exceeded while awaiting headers)"),
            RemotePrLookupError::NetworkOrTimeout
        );
        assert_eq!(
            classify_gh_pr_view_stderr("error connecting to api.github.com: no route to host"),
            RemotePrLookupError::NetworkOrTimeout
        );
        assert!(matches!(
            classify_gh_pr_view_stderr("no pull requests found for branch \"feat/x\""),
            RemotePrLookupError::Other(_)
        ));

        // Argument injection targets starting with `-` or containing whitespace/control chars
        // must fail closed with UnsupportedRemote before invoking `gh`.
        assert!(git_cmd(&repo_str, &["remote", "set-url", "origin", "https://github.com/acme/demo.git"])
            .unwrap()
            .status
            .success());
        for malicious in ["--web", "-R", "https://github.com/acme/demo/pull/1 --web", "feat\n--web"] {
            assert_eq!(
                probe_github_pr_info(&repo_str, None, Some(malicious)),
                Err(RemotePrLookupError::UnsupportedRemote),
                "target {:?} must be rejected before spawning gh",
                malicious
            );
            assert_eq!(
                probe_github_pr_checks(&repo_str, None, Some(malicious)),
                Err(RemotePrLookupError::UnsupportedRemote),
                "checks target {:?} must be rejected before spawning gh",
                malicious
            );
        }
        for bad_run_id in ["", "abc", "123 --web", "-1", "../99"] {
            assert_eq!(
                fetch_github_run_failed_log(&repo_str, bad_run_id),
                Err(RemotePrLookupError::UnsupportedRemote),
                "run_id {:?} must be rejected before spawning gh",
                bad_run_id
            );
        }

        // Two-stage CI checks JSON parsing, run ID extraction, ANSI stripping & summary formatting
        let failing_json = br#"[
            {"name":"lint","workflow":"CI","bucket":"pass","state":"SUCCESS","description":"","link":"https://github.com/acme/demo/actions/runs/111/job/1"},
            {"name":"cargo-test","workflow":"CI","bucket":"fail","state":"FAILURE","description":"tests failed","link":"https://github.com/acme/demo/actions/runs/222333/job/999"},
            {"name":"e2e","workflow":"CI","bucket":"pending","state":"IN_PROGRESS","description":"","link":"https://github.com/acme/demo/actions/runs/222333/job/1000"}
        ]"#;
        let failing = parse_gh_pr_checks_json(failing_json).expect("failing checks should parse");
        assert_eq!(failing.status, CiStatus::Failing);
        assert_eq!(failing.total_checks, 3);
        assert_eq!(failing.passed_checks, 1);
        assert_eq!(failing.failed_checks, 1);
        assert_eq!(failing.pending_checks, 1);
        assert_eq!(failing.failed_check_names, vec!["CI / cargo-test"]);
        assert_eq!(failing.primary_failed_run_id.as_deref(), Some("222333"));

        let pending_json = br#"[
            {"name":"lint","workflow":"CI","bucket":"pass","state":"SUCCESS"},
            {"name":"build","workflow":"CI","bucket":"pending","state":"IN_PROGRESS"}
        ]"#;
        let pending = parse_gh_pr_checks_json(pending_json).expect("pending checks should parse");
        assert_eq!(pending.status, CiStatus::Pending);
        assert!(pending.failed_check_names.is_empty());
        assert_eq!(pending.primary_failed_run_id, None);

        let passing_json = br#"[
            {"name":"lint","workflow":"CI","bucket":"pass","state":"SUCCESS"},
            {"name":"optional","workflow":"CI","bucket":"skipping","state":"SKIPPED"}
        ]"#;
        let passing = parse_gh_pr_checks_json(passing_json).expect("passing checks should parse");
        assert_eq!(passing.status, CiStatus::Passing);
        assert_eq!(passing.passed_checks, 2);

        let empty_checks = parse_gh_pr_checks_json(b"[]").expect("empty checks array should parse");
        assert_eq!(empty_checks.status, CiStatus::Unknown);

        // Pass + cancel MUST NOT be falsely reported as Passing
        let pass_plus_cancel_json = br#"[
            {"name":"lint","workflow":"CI","bucket":"pass","state":"SUCCESS"},
            {"name":"deploy-check","workflow":"CI","bucket":"cancel","state":"CANCELLED"}
        ]"#;
        let pass_plus_cancel =
            parse_gh_pr_checks_json(pass_plus_cancel_json).expect("cancel checks should parse");
        assert_eq!(pass_plus_cancel.status, CiStatus::Unknown);
        assert_eq!(pass_plus_cancel.passed_checks, 1);
        assert_eq!(pass_plus_cancel.total_checks, 2);

        // Failed check names are canonically sorted regardless of API return order
        let multi_fail_json = br#"[
            {"name":"z-test","workflow":"CI","bucket":"fail","state":"FAILURE"},
            {"name":"a-lint","workflow":"CI","bucket":"fail","state":"FAILURE"}
        ]"#;
        let multi_fail = parse_gh_pr_checks_json(multi_fail_json).unwrap();
        assert_eq!(
            multi_fail.failed_check_names,
            vec!["CI / a-lint", "CI / z-test"]
        );

        // ANSI CSI, OSC (BEL & ST), and bare `\r` are stripped cleanly
        assert_eq!(
            strip_ansi_escape_codes(
                "\x1b]0;title\x07\x1b[31mFAIL\x1b[0m\r\n\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\"
            ),
            "FAIL\nlink"
        );

        assert_eq!(
            extract_github_actions_run_id(
                "https://github.corp.example/org/repo/actions/runs/4567890/job/123?pr=1"
            )
            .as_deref(),
            Some("4567890")
        );
        assert_eq!(
            extract_github_actions_run_id("https://circleci.com/gh/org/repo/123"),
            None
        );

        let summary_with_log = format_ci_failure_summary(
            &failing,
            Some("\x1b[31merror[E0308]\x1b[0m: mismatched types"),
            2048,
        );
        assert!(summary_with_log.contains("CI / cargo-test"));
        assert!(summary_with_log.contains("error[E0308]: mismatched types"));
        assert!(!summary_with_log.contains("\x1b["));

        let summary_without_log = format_ci_failure_summary(&failing, None, 2048);
        assert!(summary_without_log.contains("CI / cargo-test"));
        assert!(summary_without_log.contains("tests failed"));

        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&bare);
    }

    #[test]
    fn test_parse_github_pr_url_and_graphql_batch_response() {
        assert_eq!(
            parse_github_pr_url("https://github.com/acme/agent-teams/pull/42"),
            Some((
                "github.com".to_string(),
                "acme".to_string(),
                "agent-teams".to_string(),
                42
            ))
        );
        assert_eq!(
            parse_github_pr_url("https://github.corp.example/org/repo/pull/108/files?w=1"),
            Some((
                "github.corp.example".to_string(),
                "org".to_string(),
                "repo".to_string(),
                108
            ))
        );
        assert_eq!(
            parse_github_pr_url("https://gitlab.com/org/repo/-/merge_requests/5"),
            None
        );
        assert_eq!(
            parse_github_pr_url("https://github.com/acme/repo/issues/12"),
            None
        );

        let targets = vec![
            ("task-open".to_string(), 10u64),
            ("task-merged".to_string(), 11u64),
            ("task-closed".to_string(), 12u64),
        ];
        let payload = br#"{
            "data": {
                "repository": {
                    "pr_0": {
                        "url": "https://github.com/acme/repo/pull/10",
                        "state": "OPEN",
                        "mergedAt": null,
                        "headRefOid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    },
                    "pr_1": {
                        "url": "https://github.com/acme/repo/pull/11",
                        "state": "MERGED",
                        "mergedAt": "2026-12-30T10:00:00Z",
                        "headRefOid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                    },
                    "pr_2": {
                        "url": "https://github.com/acme/repo/pull/12",
                        "state": "CLOSED",
                        "mergedAt": null,
                        "headRefOid": "cccccccccccccccccccccccccccccccccccccccc"
                    }
                }
            }
        }"#;

        let parsed = parse_github_prs_batch_graphql_json(payload, &targets).unwrap();
        assert_eq!(parsed.len(), 3);
        assert!(parsed["task-open"].is_open());
        assert!(parsed["task-merged"].is_merged());
        assert_eq!(
            parsed["task-merged"].head_ref_oid.as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        assert_eq!(
            parsed["task-merged"].merged_at.as_deref(),
            Some("2026-12-30T10:00:00Z")
        );
        assert_eq!(parsed["task-closed"].state, "closed");
    }

    #[test]
    fn test_has_remote_tracking_branch_origin_and_custom_upstream() {
        let dir = init_temp_repo("remote-tracking-check");
        let dir_str = dir.to_string_lossy().to_string();

        // Create local feature branches
        assert!(git_cmd(&dir_str, &["checkout", "-b", "feat/local-only"])
            .unwrap()
            .status
            .success());
        assert!(!has_remote_tracking_branch(&dir_str, "feat/local-only"));

        // Simulate pushed branch on `origin` via local remote-tracking ref
        assert!(git_cmd(
            &dir_str,
            &["update-ref", "refs/remotes/origin/feat/origin-pushed", "HEAD"]
        )
        .unwrap()
        .status
        .success());
        assert!(has_remote_tracking_branch(&dir_str, "feat/origin-pushed"));

        // Simulate pushed branch on non-`origin` upstream remote (`fork`)
        assert!(git_cmd(&dir_str, &["checkout", "-b", "feat/fork-pushed"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(
            &dir_str,
            &["remote", "add", "fork", "https://github.com/fork-user/repo.git"]
        )
        .unwrap()
        .status
        .success());
        assert!(git_cmd(
            &dir_str,
            &["update-ref", "refs/remotes/fork/feat/fork-pushed", "HEAD"]
        )
        .unwrap()
        .status
        .success());
        assert!(git_cmd(
            &dir_str,
            &["config", "branch.feat/fork-pushed.remote", "fork"]
        )
        .unwrap()
        .status
        .success());
        assert!(git_cmd(
            &dir_str,
            &[
                "config",
                "branch.feat/fork-pushed.merge",
                "refs/heads/feat/fork-pushed"
            ]
        )
        .unwrap()
        .status
        .success());
        assert!(has_remote_tracking_branch(&dir_str, "feat/fork-pushed"));

        // Fail-Closed on invalid/flag-like branch names
        for invalid in ["", "   ", "--verify", "feat bad", "feat\nbar"] {
            assert!(!has_remote_tracking_branch(&dir_str, invalid));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_text_hints_pr_creation_and_same_origin_url_extraction() {
        assert!(text_hints_pr_creation("已执行 gh pr create --fill 创建 PR"));
        assert!(text_hints_pr_creation("ran `glab mr create --yes`"));
        assert!(text_hints_pr_creation(
            "已创建 PR：https://github.com/acme/repo/pull/42，请查收。"
        ));
        assert!(text_hints_pr_creation(
            "MR link: [MR !7](https://gitlab.com/org/sub/service/-/merge_requests/7)"
        ));
        assert!(text_hints_pr_creation(
            "Opened https://bitbucket.org/team/app/pull-requests/15/diff"
        ));

        assert!(!text_hints_pr_creation(""));
        assert!(!text_hints_pr_creation("已完成代码修改并通过全部单测。"));
        assert!(!text_hints_pr_creation(
            "See https://github.com/acme/repo/issues/12 and https://github.com/acme/repo/compare/main...feat"
        ));
        assert!(!text_hints_pr_creation(
            "Create manually at https://gitlab.com/org/sub/service/-/merge_requests/new"
        ));

        // GitHub same-origin extraction: canonicalizes query/fragment/trailing punctuation, picks latest
        let gh_remote = "git@github.com:acme/agent-teams.git";
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "旧参考 https://github.com/acme/agent-teams/pull/10；新 PR：https://github.com/acme/agent-teams/pull/88/files?w=1#diff，请审阅。",
                gh_remote
            )
            .as_deref(),
            Some("https://github.com/acme/agent-teams/pull/88")
        );
        // Rejects cross-repo, cross-host, compare, issues, zero PR, and credentialed URLs
        for rejected in [
            "https://github.com/other/agent-teams/pull/88",
            "https://evil.github.com/acme/agent-teams/pull/88",
            "https://github.com/acme/agent-teams/compare/main...feat/x",
            "https://github.com/acme/agent-teams/issues/88",
            "https://github.com/acme/agent-teams/pull/0",
            "https://user:secret@github.com/acme/agent-teams/pull/88",
        ] {
            assert_eq!(
                extract_same_origin_pr_url_from_text(rejected, gh_remote),
                None,
                "should reject {:?}",
                rejected
            );
        }

        // GitLab nested group & custom port validation
        let gl_remote = "git@gitlab.com:org/sub/service.git";
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "已创建 [MR](https://gitlab.com/org/sub/service/-/merge_requests/42/diffs)。",
                gl_remote
            )
            .as_deref(),
            Some("https://gitlab.com/org/sub/service/-/merge_requests/42")
        );
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "https://gitlab.com/org/sub/service/-/merge_requests/new",
                gl_remote
            ),
            None
        );

        let gl_port_remote = "https://gitlab.corp.internal:8443/team/api.git";
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "MR: https://gitlab.corp.internal:8443/team/api/-/merge_requests/9",
                gl_port_remote
            )
            .as_deref(),
            Some("https://gitlab.corp.internal:8443/team/api/-/merge_requests/9")
        );
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "MR: https://gitlab.corp.internal:9999/team/api/-/merge_requests/9",
                gl_port_remote
            ),
            None
        );

        // Malformed ports MUST be rejected on both HTTP(S) and SSH remotes
        let gl_https_default = "https://gitlab.com/org/sub/service.git";
        for bad_port in [
            "https://gitlab.com:evil/org/sub/service/-/merge_requests/1",
            "https://gitlab.com:/org/sub/service/-/merge_requests/1",
            "https://gitlab.com:0/org/sub/service/-/merge_requests/1",
            "https://gitlab.com:80:90/org/sub/service/-/merge_requests/1",
            "https://gitlab.com:+443/org/sub/service/-/merge_requests/1",
            "https://gitlab.com:99999/org/sub/service/-/merge_requests/1",
        ] {
            assert_eq!(
                extract_same_origin_pr_url_from_text(bad_port, gl_remote),
                None,
                "SSH remote must reject malformed port URL {:?}",
                bad_port
            );
            assert_eq!(
                extract_same_origin_pr_url_from_text(bad_port, gl_https_default),
                None,
                "HTTPS remote must reject malformed port URL {:?}",
                bad_port
            );
        }
        // Explicit HTTPS default-port remote rejects cross-origin custom port `:9999`
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "https://gitlab.com:9999/org/sub/service/-/merge_requests/1",
                gl_https_default
            ),
            None
        );
        // SSH remote allows a valid numeric web port (since SSH port != HTTPS web port)
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "MR: https://gitlab.corp.internal:8443/team/api/-/merge_requests/9",
                "git@gitlab.corp.internal:team/api.git"
            )
            .as_deref(),
            Some("https://gitlab.corp.internal:8443/team/api/-/merge_requests/9")
        );

        // Bitbucket
        let bb_remote = "git@bitbucket.org:workspace/proj.git";
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "PR: https://bitbucket.org/workspace/proj/pull-requests/15",
                bb_remote
            )
            .as_deref(),
            Some("https://bitbucket.org/workspace/proj/pull-requests/15")
        );
        assert_eq!(
            extract_same_origin_pr_url_from_text(
                "https://bitbucket.org/workspace/proj/pull-requests/new",
                bb_remote
            ),
            None
        );
    }

    #[test]
    fn test_is_existing_pr_or_mr_url_accepts_real_prs_and_rejects_compare_and_new_links() {
        for valid in [
            "https://github.com/acme/repo/pull/42",
            "https://github.corp.example/org/app/pull/7/files",
            "https://gitlab.com/org/sub/service/-/merge_requests/19",
            "https://gitlab.internal:8443/team/api/merge_requests/3",
            "https://bitbucket.org/workspace/proj/pull-requests/15",
            "https://codeberg.org/org/repo/pulls/8",
            "https://dev.azure.com/org/proj/_git/repo/pullrequest/12",
        ] {
            assert!(
                is_existing_pr_or_mr_url(valid),
                "expected {:?} to be recognized as an existing PR/MR URL",
                valid
            );
        }

        for rejected in [
            "",
            "https://github.com/acme/repo/compare/main...feat/x?expand=1",
            "https://github.com/acme/repo/compare",
            "https://gitlab.com/acme/repo/-/merge_requests/new?merge_request[source_branch]=feat",
            "https://bitbucket.org/acme/repo/pull-requests/new?source=feat",
            "https://github.com/acme/repo/issues/42",
            "https://github.com/acme/repo/pulls",
            "https://github.com/acme/repo/pull/0",
            "https://user:secret@github.com/acme/repo/pull/42",
            "ftp://github.com/acme/repo/pull/42",
        ] {
            assert!(
                !is_existing_pr_or_mr_url(rejected),
                "expected {:?} to be rejected as a non-existing PR/MR URL",
                rejected
            );
        }
    }
}
