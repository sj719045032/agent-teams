use crate::models::{data_dir, DiffFile, DiffResult, GitCommitInfo, MergeResult};
use anyhow::{anyhow, Context, Result};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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
        let mut hasher = DefaultHasher::new();
        input.hash(&mut hasher);
        let h = hasher.finish();
        format!("item-{:06x}", h & 0xFFFFFF)
    } else {
        trimmed
    }
}

pub struct PreparedWorkdir {
    pub isolation_type: String, // direct | worktree
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    pub init_warning: Option<String>,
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
            init_warning: None,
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
            init_warning: None,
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
            init_warning: None,
        });
    }

    let short_id: String = task_id.chars().take(8).collect();
    let proj_slug = slugify(project_name, 24);
    let task_slug = slugify(task_title, 24);
    let branch_name = format!("agent/{}-{}", task_slug, short_id);

    let base_dir: PathBuf = data_dir().join("worktrees").join(&proj_slug);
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

    let mut init_warning: Option<String> = None;
    if let Some(script) = init_script {
        let trimmed = script.trim();
        if !trimmed.is_empty() {
            init_warning = run_init_script_with_timeout(trimmed, &wt_path, project_path, Duration::from_secs(60));
        }
    }

    Ok(PreparedWorkdir {
        isolation_type: "worktree".to_string(),
        workdir: wt_path_str,
        branch_name: Some(branch_name),
        base_branch: Some(base_branch),
        init_warning,
    })
}

fn run_init_script_with_timeout(
    script: &str,
    wt_path: &Path,
    project_path: &str,
    timeout: Duration,
) -> Option<String> {
    let mut cmd = Command::new("sh");
    cmd.arg("-lc")
        .arg(script)
        .current_dir(wt_path)
        .env("REPO_ROOT", project_path)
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
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok();
                let stderr = output
                    .as_ref()
                    .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
                    .unwrap_or_default();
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

pub fn validate_commit_ref(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("commit_ref 不能为空"));
    }
    if trimmed.len() > 200 {
        return Err(anyhow!("commit_ref 过长"));
    }
    if trimmed.starts_with('-') {
        return Err(anyhow!("非法 commit_ref：禁止以 '-' 开头"));
    }
    if trimmed.contains("..") {
        return Err(anyhow!("非法 commit_ref：不支持范围语法 '..'"));
    }
    if trimmed.chars().any(|c| {
        c.is_whitespace()
            || c.is_control()
            || matches!(
                c,
                ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\\' | '\'' | '"' | '(' | ')' | '{' | '}' | '*' | '?' | '[' | ']' | '!'
            )
    }) {
        return Err(anyhow!("非法 commit_ref：包含空白、控制字符或 shell 特殊字符"));
    }
    Ok(trimmed.to_string())
}

fn parse_name_status_map(stdout: &[u8]) -> std::collections::HashMap<String, String> {
    let mut status_map = std::collections::HashMap::<String, String>::new();
    for line in String::from_utf8_lossy(stdout).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            let st = parts[0]
                .trim()
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "R".to_string());
            status_map.insert(parts[2].trim().to_string(), st);
        } else if parts.len() == 2 {
            status_map.insert(parts[1].trim().to_string(), parts[0].trim().to_string());
        }
    }
    status_map
}

fn get_commit_diff(
    project_path: &str,
    commit_ref: &str,
) -> Result<(DiffResult, String, String)> {
    let safe_ref = validate_commit_ref(commit_ref)?;
    let verify_arg = format!("{}^{{commit}}", safe_ref);
    let verify = git_cmd(project_path, &["rev-parse", "--verify", &verify_arg])?;
    if !verify.status.success() {
        return Err(anyhow!("找不到指定的提交: {}", safe_ref));
    }
    let full_hash = String::from_utf8_lossy(&verify.stdout).trim().to_string();
    let branch = current_branch(project_path).unwrap_or_else(|| "HEAD".to_string());

    let meta_out = git_cmd(
        project_path,
        &["show", "-s", "--format=%h%x1f%s", &full_hash],
    )?;
    let meta_str = String::from_utf8_lossy(&meta_out.stdout);
    let meta_line = meta_str.lines().next().unwrap_or("");
    let mut meta_parts = meta_line.splitn(2, '\x1f');
    let short_hash = meta_parts
        .next()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| full_hash.chars().take(7).collect());
    let subject = meta_parts
        .next()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let numstat = git_cmd(
        project_path,
        &["show", "-m", "--first-parent", "--format=", "--numstat", &full_hash],
    )?;
    let name_status = git_cmd(
        project_path,
        &["show", "-m", "--first-parent", "--format=", "--name-status", &full_hash],
    )?;

    let status_map = if name_status.status.success() {
        parse_name_status_map(&name_status.stdout)
    } else {
        std::collections::HashMap::new()
    };

    let mut files: Vec<DiffFile> = Vec::new();
    let mut seen_paths = std::collections::HashSet::<String>::new();
    let mut total_additions: i64 = 0;
    let mut total_deletions: i64 = 0;

    if numstat.status.success() {
        for line in String::from_utf8_lossy(&numstat.stdout).lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                let add = parts[0].trim().parse::<i64>().unwrap_or(0);
                let del = parts[1].trim().parse::<i64>().unwrap_or(0);
                let path = parts[2].trim().to_string();
                if path.is_empty() || !seen_paths.insert(path.clone()) {
                    continue;
                }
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
    let patch_out = git_cmd(
        project_path,
        &["show", "-m", "--first-parent", "--format=", "--patch", &full_hash],
    )?;
    if patch_out.status.success() {
        raw_diff = String::from_utf8_lossy(&patch_out.stdout).to_string();
    }
    truncate_utf8_safely(&mut raw_diff, 300_000);

    Ok((
        DiffResult {
            files,
            raw_diff,
            total_additions,
            total_deletions,
            branch,
            is_git_repo: true,
        },
        short_hash,
        subject,
    ))
}

pub fn get_project_diff(
    project_path: &str,
    scope: &str,
    commit_ref: Option<&str>,
) -> Result<(DiffResult, String, Option<String>, Option<String>)> {
    let trimmed_scope = scope.trim().to_ascii_lowercase();
    let trimmed_ref = commit_ref.map(|s| s.trim()).filter(|s| !s.is_empty());

    // Always validate commit_ref upfront if provided so malicious refs are rejected immediately
    if let Some(r) = trimmed_ref {
        validate_commit_ref(r)?;
    }

    if !Path::new(project_path).exists() || !is_git_repo(project_path) {
        let fallback_scope = if trimmed_scope.is_empty() || trimmed_scope == "auto" {
            "working".to_string()
        } else {
            trimmed_scope
        };
        return Ok((
            DiffResult {
                files: vec![],
                raw_diff: String::new(),
                total_additions: 0,
                total_deletions: 0,
                branch: String::new(),
                is_git_repo: false,
            },
            fallback_scope,
            None,
            None,
        ));
    }

    let effective_scope = if trimmed_scope == "commit"
        || ((trimmed_scope.is_empty() || trimmed_scope == "auto") && trimmed_ref.is_some())
    {
        "commit"
    } else if trimmed_scope == "working" {
        "working"
    } else if trimmed_scope == "last_commit" || trimmed_scope == "head" {
        "last_commit"
    } else {
        "auto"
    };

    match effective_scope {
        "working" => {
            let diff = get_diff(project_path, None, "direct")?;
            Ok((diff, "working".to_string(), None, None))
        }
        "last_commit" => {
            let has_head = git_cmd(project_path, &["rev-parse", "--verify", "HEAD^{commit}"])
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !has_head {
                let branch = current_branch(project_path).unwrap_or_else(|| "HEAD".to_string());
                return Ok((
                    DiffResult {
                        files: vec![],
                        raw_diff: String::new(),
                        total_additions: 0,
                        total_deletions: 0,
                        branch,
                        is_git_repo: true,
                    },
                    "last_commit".to_string(),
                    None,
                    None,
                ));
            }
            let (diff, short_hash, subject) = get_commit_diff(project_path, "HEAD")?;
            Ok((
                diff,
                "last_commit".to_string(),
                Some(short_hash),
                Some(subject),
            ))
        }
        "commit" => {
            let target_ref = trimmed_ref
                .ok_or_else(|| anyhow!("scope 为 commit 时必须提供 commit_ref"))?;
            let (diff, short_hash, subject) = get_commit_diff(project_path, target_ref)?;
            Ok((
                diff,
                "commit".to_string(),
                Some(short_hash),
                Some(subject),
            ))
        }
        _ => {
            // auto: prefer working tree changes; if clean, fall back to latest commit HEAD
            let working = get_diff(project_path, None, "direct")?;
            if !working.files.is_empty() || !working.raw_diff.trim().is_empty() {
                return Ok((working, "working".to_string(), None, None));
            }
            let has_head = git_cmd(project_path, &["rev-parse", "--verify", "HEAD^{commit}"])
                .map(|o| o.status.success())
                .unwrap_or(false);
            if has_head {
                let (diff, short_hash, subject) = get_commit_diff(project_path, "HEAD")?;
                return Ok((
                    diff,
                    "last_commit".to_string(),
                    Some(short_hash),
                    Some(subject),
                ));
            }
            Ok((working, "working".to_string(), None, None))
        }
    }
}

pub fn get_git_log(
    project_path: &str,
    limit: usize,
) -> Result<(String, bool, i64, Vec<GitCommitInfo>)> {
    if !Path::new(project_path).exists() || !is_git_repo(project_path) {
        return Ok((String::new(), false, 0, vec![]));
    }

    let branch = current_branch(project_path).unwrap_or_else(|| "HEAD".to_string());
    let dirty_files_count = git_cmd(project_path, &["status", "--porcelain"])
        .map(|o| {
            if o.status.success() {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count() as i64
            } else {
                0
            }
        })
        .unwrap_or(0);

    let max_count = limit.clamp(1, 50).to_string();
    let log_out = git_cmd(
        project_path,
        &[
            "log",
            "-n",
            &max_count,
            "--format=%H%x1f%h%x1f%s%x1f%an%x1f%cr%x1f%ct",
        ],
    )?;

    if !log_out.status.success() {
        return Ok((branch, true, dirty_files_count, vec![]));
    }

    let mut commits = Vec::new();
    for line in String::from_utf8_lossy(&log_out.stdout).lines() {
        let parts: Vec<&str> = line.split('\x1f').collect();
        if parts.len() >= 6 {
            let ts_sec = parts[5].trim().parse::<i64>().unwrap_or(0);
            commits.push(GitCommitInfo {
                hash: parts[0].trim().to_string(),
                short_hash: parts[1].trim().to_string(),
                subject: parts[2].trim().to_string(),
                author: parts[3].trim().to_string(),
                relative_time: parts[4].trim().to_string(),
                timestamp: ts_sec * 1000,
            });
        }
    }

    Ok((branch, true, dirty_files_count, commits))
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
            if br.starts_with("agent/") {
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
    fn test_project_diff_auto_commit_and_security() {
        let repo = init_temp_repo("agent-teams-project-diff-test");
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Clean repo -> auto falls back to HEAD (first commit works with git show)
        let (diff1, scope1, ref1, subj1) = get_project_diff(&repo_str, "auto", None).unwrap();
        assert!(diff1.is_git_repo);
        assert_eq!(scope1, "last_commit");
        assert!(ref1.is_some());
        assert_eq!(subj1.as_deref(), Some("init"));
        assert_eq!(diff1.files.len(), 1);
        assert_eq!(diff1.files[0].path, "hello.txt");
        assert!(diff1.raw_diff.contains("line1"));

        let first_hash = String::from_utf8_lossy(
            &git_cmd(&repo_str, &["rev-parse", "HEAD"]).unwrap().stdout,
        )
        .trim()
        .to_string();

        // 2. Make a second commit
        fs::write(repo.join("hello.txt"), "line1\nline2\n").unwrap();
        fs::write(repo.join("second.txt"), "second\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "feat: second commit"]).unwrap().status.success());

        // 3. Explicit commit_ref (first commit)
        let (diff_c1, scope_c1, ref_c1, subj_c1) =
            get_project_diff(&repo_str, "commit", Some(&first_hash)).unwrap();
        assert_eq!(scope_c1, "commit");
        assert!(ref_c1.is_some());
        assert_eq!(subj_c1.as_deref(), Some("init"));
        assert_eq!(diff_c1.files.len(), 1);
        assert_eq!(diff_c1.files[0].path, "hello.txt");

        // 4. Merge commit compatibility (-m --first-parent)
        assert!(git_cmd(&repo_str, &["checkout", "-b", "feat/merge-test"]).unwrap().status.success());
        fs::write(repo.join("merged.txt"), "from branch\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "feat: branch work"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["checkout", "main"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["merge", "--no-ff", "feat/merge-test", "-m", "merge feat"]).unwrap().status.success());

        let (diff_merge, scope_merge, ref_merge, subj_merge) =
            get_project_diff(&repo_str, "last_commit", None).unwrap();
        assert_eq!(scope_merge, "last_commit");
        assert!(ref_merge.is_some());
        assert_eq!(subj_merge.as_deref(), Some("merge feat"));
        assert!(diff_merge.files.iter().any(|f| f.path == "merged.txt"));
        assert!(diff_merge.raw_diff.contains("from branch"));

        // 5. Dirty working tree -> auto prefers working tree
        fs::write(repo.join("hello.txt"), "line1\nline2\nline3\n").unwrap();
        let (diff_dirty, scope_dirty, ref_dirty, subj_dirty) =
            get_project_diff(&repo_str, "auto", None).unwrap();
        assert_eq!(scope_dirty, "working");
        assert!(ref_dirty.is_none());
        assert!(subj_dirty.is_none());
        assert_eq!(diff_dirty.files.len(), 1);
        assert!(diff_dirty.raw_diff.contains("line3"));

        // 6. Malicious commit_ref values must be rejected
        for bad_ref in [
            "-p",
            "--output=/tmp/pwn",
            "HEAD; rm -rf /",
            "HEAD | cat /etc/passwd",
            "HEAD && echo hi",
            "$(whoami)",
            "HEAD\n--stat",
            "HEAD foo",
            "HEAD..main",
            "",
            "   ",
        ] {
            assert!(
                get_project_diff(&repo_str, "commit", Some(bad_ref)).is_err(),
                "expected bad_ref {:?} to be rejected",
                bad_ref
            );
        }

        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_get_git_log() {
        let repo = init_temp_repo("agent-teams-git-log-test");
        let repo_str = repo.to_string_lossy().to_string();

        fs::write(repo.join("a.txt"), "hello\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "second"]).unwrap().status.success());

        // Clean state
        let (branch, is_repo, dirty, commits) = get_git_log(&repo_str, 5).unwrap();
        assert_eq!(branch, "main");
        assert!(is_repo);
        assert_eq!(dirty, 0);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "second");
        assert_eq!(commits[1].subject, "init");
        assert!(!commits[0].short_hash.is_empty());
        assert!(commits[0].hash.starts_with(&commits[0].short_hash));

        // Dirty state
        fs::write(repo.join("untracked.txt"), "dirty\n").unwrap();
        let (_, _, dirty2, _) = get_git_log(&repo_str, 5).unwrap();
        assert_eq!(dirty2, 1);

        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_merge_worktree_leaves_worktree_uncommitted_when_main_repo_is_dirty() {
        let repo = init_temp_repo("agent-teams-dirty-main-merge");
        let repo_str = repo.to_string_lossy().to_string();

        let wt = prepare_workdir(
            &repo_str,
            "demo",
            "55556666-cccc",
            "dirty main test",
            "worktree",
            0,
            None,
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
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_cleanup_worktree_does_not_swallow_locked_worktree_failure() {
        let repo = init_temp_repo("agent-teams-locked-wt");
        let repo_str = repo.to_string_lossy().to_string();

        let wt = prepare_workdir(
            &repo_str,
            "demo",
            "77778888-dddd",
            "locked wt",
            "worktree",
            0,
            None,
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

        let _ = fs::remove_dir_all(&repo);
    }
}

