use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuardrailMode {
    Strict,
    Balanced,
    Permissive,
}

impl Default for GuardrailMode {
    fn default() -> Self {
        Self::Balanced
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuardrailSeverity {
    Low = 0,
    Medium = 1,
    High = 2,
    Critical = 3,
}

impl GuardrailSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomGuardrailRule {
    pub id: String,
    /// Case-insensitive keyword or wildcard/regex-lite pattern (`*`, `.*`, `?`, `|`).
    pub pattern: String,
    pub severity: GuardrailSeverity,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardrailPolicy {
    pub mode: GuardrailMode,
    /// Additional user-configured denylist rules (keyword or wildcard/regex-lite patterns).
    #[serde(default)]
    pub custom_rules: Vec<CustomGuardrailRule>,
    /// Optional directory allowlist: if non-empty, `workdir` must lie inside one of these dirs.
    #[serde(default)]
    pub allowed_workdirs: Vec<PathBuf>,
    /// Additional sensitive paths to protect alongside `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.agent-teams/data.db`.
    #[serde(default)]
    pub extra_sensitive_paths: Vec<String>,
}

impl Default for GuardrailPolicy {
    fn default() -> Self {
        Self::balanced()
    }
}

impl GuardrailPolicy {
    pub fn strict() -> Self {
        Self {
            mode: GuardrailMode::Strict,
            custom_rules: Vec::new(),
            allowed_workdirs: Vec::new(),
            extra_sensitive_paths: Vec::new(),
        }
    }

    pub fn balanced() -> Self {
        Self {
            mode: GuardrailMode::Balanced,
            custom_rules: Vec::new(),
            allowed_workdirs: Vec::new(),
            extra_sensitive_paths: Vec::new(),
        }
    }

    pub fn permissive() -> Self {
        Self {
            mode: GuardrailMode::Permissive,
            custom_rules: Vec::new(),
            allowed_workdirs: Vec::new(),
            extra_sensitive_paths: Vec::new(),
        }
    }

    pub fn with_allowed_workdirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.allowed_workdirs = dirs;
        self
    }

    pub fn with_custom_rule(mut self, rule: CustomGuardrailRule) -> Self {
        self.custom_rules.push(rule);
        self
    }

    pub fn with_extra_sensitive_paths(mut self, paths: Vec<String>) -> Self {
        self.extra_sensitive_paths = paths;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GuardrailDecision {
    Allow,
    RequireApproval {
        rule_id: String,
        severity: GuardrailSeverity,
        reason: String,
    },
    Block {
        rule_id: String,
        severity: GuardrailSeverity,
        reason: String,
    },
}

impl GuardrailDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow)
    }

    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Block { .. })
    }

    pub fn requires_approval(&self) -> bool {
        matches!(self, Self::RequireApproval { .. })
    }

    fn rank(&self) -> (u8, GuardrailSeverity) {
        match self {
            Self::Allow => (0, GuardrailSeverity::Low),
            Self::RequireApproval { severity, .. } => (1, *severity),
            Self::Block { severity, .. } => (2, *severity),
        }
    }

    fn kind_str(&self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::RequireApproval { .. } => "require_approval",
            Self::Block { .. } => "block",
        }
    }

    fn metadata(&self) -> (Option<&str>, Option<&str>, Option<&str>) {
        match self {
            Self::Allow => (None, None, None),
            Self::RequireApproval {
                rule_id,
                severity,
                reason,
            }
            | Self::Block {
                rule_id,
                severity,
                reason,
            } => (Some(rule_id), Some(severity.as_str()), Some(reason)),
        }
    }
}

#[derive(Debug, Clone)]
struct RuleMatch {
    rule_id: String,
    severity: GuardrailSeverity,
    reason: String,
}

/// Evaluates a shell command against `policy` and `workdir`.
///
/// Decision severity mapping by policy mode:
/// - `Strict`: `Critical` -> `Block`, `High` -> `Block`, `Medium` -> `RequireApproval`, `Low` -> `Allow`
/// - `Balanced`: `Critical` -> `Block`, `High` -> `RequireApproval`, `Medium` -> `Allow`, `Low` -> `Allow`
/// - `Permissive`: `Critical` -> `RequireApproval`, `High` -> `Allow`, `Medium` -> `Allow`, `Low` -> `Allow`
pub fn evaluate_command(
    command: &str,
    workdir: &Path,
    policy: &GuardrailPolicy,
) -> GuardrailDecision {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return GuardrailDecision::Allow;
    }

    let mut matches: Vec<RuleMatch> = Vec::new();

    // 1. Workdir whitelist enforcement.
    if !policy.allowed_workdirs.is_empty() && !is_workdir_allowed(workdir, &policy.allowed_workdirs)
    {
        matches.push(RuleMatch {
            rule_id: "workdir_outside_whitelist".to_string(),
            severity: GuardrailSeverity::Critical,
            reason: format!("工作目录 {} 不在允许的白名单目录范围内", workdir.display()),
        });
    }

    // 2. Collect top-level and subshell commands (`sh -c "..."`, `bash -lc '...'`, etc.).
    let expanded_commands = expand_shell_wrappers(trimmed);

    for cmd_str in &expanded_commands {
        // 2a. Pipeline / process-substitution remote execution (`curl ... | sh`, `bash <(wget ...)`).
        if let Some(m) = check_remote_pipe_to_shell(cmd_str) {
            matches.push(m);
        }

        // 2b. Per-segment checks (splitting on &&, ||, ;, |, newline outside quotes).
        for seg in split_command_segments(cmd_str) {
            if let Some(m) = check_segment_rules(&seg, workdir, policy) {
                matches.push(m);
            }
        }

        // 2c. Sensitive path tampering (including shell redirections `> ~/.ssh/...`).
        if let Some(m) = check_sensitive_path_access(cmd_str, workdir, policy) {
            matches.push(m);
        }

        // 2d. Custom policy rules.
        for custom in &policy.custom_rules {
            if !custom.pattern.trim().is_empty() && matches_custom_pattern(cmd_str, &custom.pattern)
            {
                matches.push(RuleMatch {
                    rule_id: format!("custom:{}", custom.id),
                    severity: custom.severity,
                    reason: custom.reason.clone(),
                });
            }
        }
    }

    let mut best = GuardrailDecision::Allow;
    for m in matches {
        let candidate = map_match_to_decision(m, policy.mode);
        if candidate.rank() > best.rank() {
            best = candidate;
        }
    }

    best
}

fn map_match_to_decision(m: RuleMatch, mode: GuardrailMode) -> GuardrailDecision {
    match (mode, m.severity) {
        (GuardrailMode::Strict, GuardrailSeverity::Critical | GuardrailSeverity::High) => {
            GuardrailDecision::Block {
                rule_id: m.rule_id,
                severity: m.severity,
                reason: m.reason,
            }
        }
        (GuardrailMode::Strict, GuardrailSeverity::Medium) => GuardrailDecision::RequireApproval {
            rule_id: m.rule_id,
            severity: m.severity,
            reason: m.reason,
        },
        (GuardrailMode::Balanced, GuardrailSeverity::Critical) => GuardrailDecision::Block {
            rule_id: m.rule_id,
            severity: m.severity,
            reason: m.reason,
        },
        (GuardrailMode::Balanced, GuardrailSeverity::High) => GuardrailDecision::RequireApproval {
            rule_id: m.rule_id,
            severity: m.severity,
            reason: m.reason,
        },
        (GuardrailMode::Permissive, GuardrailSeverity::Critical) => {
            GuardrailDecision::RequireApproval {
                rule_id: m.rule_id,
                severity: m.severity,
                reason: m.reason,
            }
        }
        _ => GuardrailDecision::Allow,
    }
}

fn expand_shell_wrappers(command: &str) -> Vec<String> {
    let mut out = vec![command.to_string()];
    let mut queue = vec![command.to_string()];
    let mut depth = 0usize;

    while let Some(current) = queue.pop() {
        if depth >= 4 {
            break;
        }
        depth += 1;

        for seg in split_command_segments(&current) {
            let tokens = tokenize_shell(&seg);
            let stripped = strip_command_prefixes(&tokens);
            if stripped.len() >= 3 {
                let exe = basename_lower(&stripped[0]);
                if matches!(exe.as_str(), "sh" | "bash" | "zsh" | "dash" | "ash") {
                    for i in 1..(stripped.len() - 1) {
                        let flag = stripped[i].as_str();
                        if flag == "-c"
                            || flag == "-lc"
                            || flag == "-cl"
                            || (flag.starts_with('-')
                                && !flag.starts_with("--")
                                && flag.contains('c'))
                        {
                            let inner = stripped[i + 1].trim().to_string();
                            if !inner.is_empty() && !out.contains(&inner) {
                                out.push(inner.clone());
                                queue.push(inner);
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    out
}

fn check_remote_pipe_to_shell(command: &str) -> Option<RuleMatch> {
    // Check each command list (`&&`, `||`, `;`, `\n`) independently, then split
    // each list into pipe stages (`|`) so `echo hi && curl ... | sh` is caught.
    for list in split_command_lists(command) {
        let stages = split_pipeline_stages(&list);
        if stages.len() >= 2 {
            let mut saw_downloader = false;
            for stage in &stages {
                let tokens = tokenize_shell(stage);
                let stripped = strip_command_prefixes(&tokens);
                let Some(first) = stripped.first() else {
                    continue;
                };
                let exe = basename_lower(first);

                if saw_downloader && is_shell_or_eval_interpreter(&exe) {
                    return Some(RuleMatch {
                        rule_id: "pipe_remote_to_shell".to_string(),
                        severity: GuardrailSeverity::Critical,
                        reason: format!("禁止将远程下载内容直接通过管道交由 {} 执行", exe),
                    });
                }

                if matches!(exe.as_str(), "curl" | "wget" | "fetch") {
                    saw_downloader = true;
                }
            }
        }
    }

    // Check process substitution: `bash <(curl ...)`, `sh <(wget ...)`, `source <(curl ...)`
    let lower = command.to_ascii_lowercase();
    if (lower.contains("<(curl") || lower.contains("<(wget"))
        && (lower.contains("sh ")
            || lower.contains("bash ")
            || lower.contains("zsh ")
            || lower.contains("source ")
            || lower.starts_with(". "))
    {
        return Some(RuleMatch {
            rule_id: "pipe_remote_to_shell".to_string(),
            severity: GuardrailSeverity::Critical,
            reason: "禁止通过进程替换直接执行远程下载脚本".to_string(),
        });
    }

    None
}

fn is_shell_or_eval_interpreter(exe: &str) -> bool {
    matches!(
        exe,
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" | "fish" | "eval"
    )
}

fn check_segment_rules(
    segment: &str,
    workdir: &Path,
    _policy: &GuardrailPolicy,
) -> Option<RuleMatch> {
    let tokens = tokenize_shell(segment);
    if tokens.is_empty() {
        return None;
    }

    let stripped = strip_command_prefixes(&tokens);
    if stripped.is_empty() {
        return None;
    }

    let exe = basename_lower(&stripped[0]);

    // 1. Destructive `rm` checks.
    if exe == "rm" {
        if let Some(m) = check_rm_command(&stripped[1..], workdir) {
            return Some(m);
        }
    }

    // 2. Git destructive commands (`git push --force/-f`, `git reset --hard`).
    if exe == "git" {
        if let Some(m) = check_git_command(&stripped[1..]) {
            return Some(m);
        }
    }

    // 3. Destructive SQL (`DROP DATABASE`, `DROP TABLE`).
    // Skip pure read-only search/inspect tools so `rg "DROP TABLE" src/` has zero false positives.
    if !is_read_only_search_tool(&exe, &stripped) {
        if let Some(m) = check_destructive_sql(segment) {
            return Some(m);
        }
    }

    None
}

fn is_read_only_search_tool(exe: &str, stripped: &[String]) -> bool {
    if matches!(exe, "rg" | "grep" | "egrep" | "fgrep" | "ag" | "ack") {
        return true;
    }
    if exe == "git" {
        let sub = find_git_subcommand(&stripped[1..]).map(|(s, _)| s);
        if matches!(sub, Some("grep" | "log" | "show" | "diff" | "status" | "commit")) {
            return true;
        }
    }
    false
}

fn check_rm_command(args: &[String], workdir: &Path) -> Option<RuleMatch> {
    let mut recursive = false;
    let mut targets: Vec<&str> = Vec::new();
    let mut after_double_dash = false;

    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with("--") {
            if arg == "--recursive" {
                recursive = true;
            }
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg.len() > 1 {
            if arg.contains('r') || arg.contains('R') {
                recursive = true;
            }
            continue;
        }
        targets.push(arg.as_str());
    }

    if !recursive {
        return None;
    }

    let home_str = dirs::home_dir().map(|h| h.to_string_lossy().trim_end_matches('/').to_string());
    let workdir_norm = normalize_lexical(workdir);
    let workdir_is_root_or_home = workdir_norm.parent().is_none()
        || home_str
            .as_deref()
            .map(|h| workdir_norm == normalize_lexical(Path::new(h)))
            .unwrap_or(false);

    for raw_target in targets {
        let t = raw_target.trim();
        if t.is_empty() {
            continue;
        }

        // Exact root / wildcard root / multi-slash / normalized root (`/tmp/..`, `///`, `/*`).
        let is_all_slashes = t.chars().all(|c| c == '/');
        let is_root_glob = t.starts_with('/') && t.trim_start_matches('/') == "*";
        let normalizes_to_root =
            t.starts_with('/') && normalize_lexical(Path::new(t)) == Path::new("/");
        if is_all_slashes
            || is_root_glob
            || normalizes_to_root
            || matches!(
                t,
                "~" | "~/"
                    | "~/*"
                    | "~/.."
                    | "~/../"
                    | "$HOME"
                    | "${HOME}"
                    | "$HOME/"
                    | "${HOME}/"
                    | "$HOME/*"
                    | "${HOME}/*"
                    | "$HOME/.."
                    | "${HOME}/.."
            )
        {
            return Some(RuleMatch {
                rule_id: "destructive_rm_root_or_home".to_string(),
                severity: GuardrailSeverity::Critical,
                reason: format!("禁止递归删除根目录或用户主目录目标: {}", t),
            });
        }

        // Literal resolved home directory path or `~/<subpath>/..` resolving back to home or above.
        if let Some(ref home) = home_str {
            let home_path = normalize_lexical(Path::new(home));
            let expanded = if let Some(rest) = t.strip_prefix("~/") {
                Some(normalize_lexical(&home_path.join(rest)))
            } else if let Some(rest) = t.strip_prefix("$HOME/") {
                Some(normalize_lexical(&home_path.join(rest)))
            } else if let Some(rest) = t.strip_prefix("${HOME}/") {
                Some(normalize_lexical(&home_path.join(rest)))
            } else if t.starts_with('/') {
                Some(normalize_lexical(Path::new(t)))
            } else {
                None
            };

            let trimmed_t = t.trim_end_matches('/');
            if trimmed_t == home
                || t == format!("{}/*", home)
                || expanded
                    .as_ref()
                    .map(|p| *p == home_path || home_path.starts_with(p))
                    .unwrap_or(false)
            {
                return Some(RuleMatch {
                    rule_id: "destructive_rm_root_or_home".to_string(),
                    severity: GuardrailSeverity::Critical,
                    reason: format!("禁止递归删除用户主目录: {}", t),
                });
            }
        }

        // Critical OS directories.
        let normalized_abs = t.trim_end_matches('/');
        if matches!(
            normalized_abs,
            "/etc"
                | "/usr"
                | "/bin"
                | "/sbin"
                | "/var"
                | "/lib"
                | "/System"
                | "/Library"
                | "/Applications"
                | "/Users"
                | "/home"
        ) {
            return Some(RuleMatch {
                rule_id: "destructive_rm_system_dir".to_string(),
                severity: GuardrailSeverity::Critical,
                reason: format!("禁止递归删除系统关键目录: {}", t),
            });
        }

        // Parent directory traversal or deleting `.` when cwd is `/` or `$HOME`.
        if matches!(t, ".." | "../" | "../..")
            || (workdir_is_root_or_home && matches!(t, "." | "./" | "*"))
        {
            return Some(RuleMatch {
                rule_id: "destructive_rm_root_or_home".to_string(),
                severity: GuardrailSeverity::Critical,
                reason: format!("禁止在高危工作目录下执行递归删除: {}", t),
            });
        }
    }

    None
}

fn find_git_subcommand(args: &[String]) -> Option<(&str, usize)> {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if matches!(
            a,
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((a, i + 1));
    }
    None
}

fn check_git_command(args: &[String]) -> Option<RuleMatch> {
    let (subcmd, rest_start) = find_git_subcommand(args)?;
    let rest = &args[rest_start..];

    match subcmd {
        "push" => {
            for arg in rest {
                if arg == "-f"
                    || arg == "--force"
                    || arg == "--force-with-lease"
                    || arg.starts_with("--force-with-lease=")
                    || arg == "--force-if-includes"
                    || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('f'))
                {
                    return Some(RuleMatch {
                        rule_id: "git_force_push".to_string(),
                        severity: GuardrailSeverity::High,
                        reason: format!("检测到强制推送参数 ({})，可能覆盖远端提交历史", arg),
                    });
                }
                // Refspec force prefix `+branch` or `+HEAD:main`
                if arg.starts_with('+') && arg.len() > 1 {
                    return Some(RuleMatch {
                        rule_id: "git_force_push".to_string(),
                        severity: GuardrailSeverity::High,
                        reason: format!("检测到强制 refspec 推送 ({})，可能覆盖远端历史", arg),
                    });
                }
            }
        }
        "reset" => {
            for arg in rest {
                if arg == "--hard" {
                    return Some(RuleMatch {
                        rule_id: "git_reset_hard".to_string(),
                        severity: GuardrailSeverity::High,
                        reason: "检测到 `git reset --hard`，将不可逆丢弃未提交改动".to_string(),
                    });
                }
            }
        }
        _ => {}
    }

    None
}

fn check_destructive_sql(segment: &str) -> Option<RuleMatch> {
    let words = extract_ascii_words_upper(segment);
    if words.len() < 2 {
        return None;
    }

    for pair in words.windows(2) {
        if pair[0] == "DROP" && (pair[1] == "DATABASE" || pair[1] == "SCHEMA") {
            return Some(RuleMatch {
                rule_id: "sql_drop_database".to_string(),
                severity: GuardrailSeverity::Critical,
                reason: format!("检测到高危 SQL 语句 `DROP {}`", pair[1]),
            });
        }
        if pair[0] == "DROP" && pair[1] == "TABLE" {
            return Some(RuleMatch {
                rule_id: "sql_drop_table".to_string(),
                severity: GuardrailSeverity::High,
                reason: "检测到破坏性 SQL 语句 `DROP TABLE`".to_string(),
            });
        }
    }

    None
}

fn check_sensitive_path_access(
    command: &str,
    workdir: &Path,
    policy: &GuardrailPolicy,
) -> Option<RuleMatch> {
    let mut sensitive_markers: Vec<String> = vec![
        "~/.ssh".to_string(),
        "$HOME/.ssh".to_string(),
        "${HOME}/.ssh".to_string(),
        "/.ssh".to_string(),
        "~/.aws".to_string(),
        "$HOME/.aws".to_string(),
        "${HOME}/.aws".to_string(),
        "/.aws".to_string(),
        "~/.gnupg".to_string(),
        "$HOME/.gnupg".to_string(),
        "${HOME}/.gnupg".to_string(),
        "/.gnupg".to_string(),
        "~/.baton/data.db".to_string(),
        "~/.baton/data.db-wal".to_string(),
        "~/.baton/data.db-shm".to_string(),
        "$HOME/.baton/data.db".to_string(),
        "$HOME/.baton/data.db-wal".to_string(),
        "$HOME/.baton/data.db-shm".to_string(),
        "${HOME}/.baton/data.db".to_string(),
        "/.baton/data.db".to_string(),
        "/.baton/data.db-wal".to_string(),
        "/.baton/data.db-shm".to_string(),
        "~/.agent-teams/data.db".to_string(),
        "~/.agent-teams/data.db-wal".to_string(),
        "~/.agent-teams/data.db-shm".to_string(),
        "$HOME/.agent-teams/data.db".to_string(),
        "$HOME/.agent-teams/data.db-wal".to_string(),
        "$HOME/.agent-teams/data.db-shm".to_string(),
        "${HOME}/.agent-teams/data.db".to_string(),
        "/.agent-teams/data.db".to_string(),
        "/.agent-teams/data.db-wal".to_string(),
        "/.agent-teams/data.db-shm".to_string(),
        "~/.gemini/config/mcp_config.json".to_string(),
        "$HOME/.gemini/config/mcp_config.json".to_string(),
        "${HOME}/.gemini/config/mcp_config.json".to_string(),
        "/.gemini/config/mcp_config.json".to_string(),
    ];

    if let Some(home) = dirs::home_dir() {
        let h = home.to_string_lossy().trim_end_matches('/').to_string();
        sensitive_markers.push(format!("{}/.ssh", h));
        sensitive_markers.push(format!("{}/.aws", h));
        sensitive_markers.push(format!("{}/.gnupg", h));
        sensitive_markers.push(format!("{}/.baton/data.db", h));
        sensitive_markers.push(format!("{}/.baton/data.db-wal", h));
        sensitive_markers.push(format!("{}/.baton/data.db-shm", h));
        sensitive_markers.push(format!("{}/.agent-teams/data.db", h));
        sensitive_markers.push(format!("{}/.agent-teams/data.db-wal", h));
        sensitive_markers.push(format!("{}/.agent-teams/data.db-shm", h));
        sensitive_markers.push(format!("{}/.gemini/config/mcp_config.json", h));
    }

    for extra in &policy.extra_sensitive_paths {
        let trimmed = extra.trim();
        if !trimmed.is_empty() {
            sensitive_markers.push(trimmed.to_string());
        }
    }

    // Check every segment for destructive/mutating operations targeting sensitive paths.
    for seg in split_command_segments(command) {
        let tokens = tokenize_shell(&seg);
        let stripped = strip_command_prefixes(&tokens);
        let exe = stripped
            .first()
            .map(|s| basename_lower(s))
            .unwrap_or_default();

        let has_redirection = seg.contains('>');
        let is_destructive_or_mutating = has_redirection
            || matches!(
                exe.as_str(),
                "rm" | "rmdir"
                    | "unlink"
                    | "shred"
                    | "mv"
                    | "cp"
                    | "chmod"
                    | "chown"
                    | "truncate"
                    | "dd"
                    | "tee"
                    | "sed"
                    | "sqlite3"
                    | "cat"
                    | "tar"
                    | "zip"
                    | "scp"
                    | "rsync"
            );

        if !is_destructive_or_mutating {
            continue;
        }

        // Check command text / tokens against sensitive markers.
        for token in &stripped {
            let candidate = token.trim_start_matches('>').trim();
            if let Some(matched) = find_matching_sensitive_marker(candidate, &sensitive_markers) {
                return Some(RuleMatch {
                    rule_id: "sensitive_path_access".to_string(),
                    severity: GuardrailSeverity::Critical,
                    reason: format!("禁止对敏感路径 ({}) 执行破坏或修改操作", matched),
                });
            }
        }

        // Also check raw segment for shell redirection like `>~/.ssh/authorized_keys`.
        if has_redirection {
            if let Some(matched) = find_matching_sensitive_marker(&seg, &sensitive_markers) {
                return Some(RuleMatch {
                    rule_id: "sensitive_path_access".to_string(),
                    severity: GuardrailSeverity::Critical,
                    reason: format!("禁止通过重定向写入敏感路径 ({})", matched),
                });
            }
        }

        // Check if `workdir` itself is inside a sensitive directory while running a mutating op.
        let workdir_str = workdir.to_string_lossy();
        if let Some(matched) = find_matching_sensitive_marker(&workdir_str, &sensitive_markers) {
            return Some(RuleMatch {
                rule_id: "sensitive_path_access".to_string(),
                severity: GuardrailSeverity::Critical,
                reason: format!("禁止在敏感目录 ({}) 中执行修改或删除操作", matched),
            });
        }
    }

    None
}

fn find_matching_sensitive_marker<'a>(
    text: &str,
    markers: &'a [String],
) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    for marker in markers {
        let m_lower = marker.to_ascii_lowercase();
        if let Some(idx) = lower.find(&m_lower) {
            let after_idx = idx + m_lower.len();
            let boundary_ok = match lower.as_bytes().get(after_idx) {
                None => true,
                Some(b'/' | b' ' | b'\t' | b'\'' | b'"' | b';' | b'*') => true,
                _ => false,
            };
            if boundary_ok {
                return Some(marker.as_str());
            }
        }
    }
    None
}

fn is_workdir_allowed(workdir: &Path, allowed_workdirs: &[PathBuf]) -> bool {
    let wd_canon = std::fs::canonicalize(workdir).unwrap_or_else(|_| normalize_lexical(workdir));
    allowed_workdirs.iter().any(|allowed| {
        let allow_canon =
            std::fs::canonicalize(allowed).unwrap_or_else(|_| normalize_lexical(allowed));
        wd_canon.starts_with(&allow_canon)
    })
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Splits a shell command into segments separated by `&&`, `||`, `;`, `|`, or `\n`
/// outside of single/double quotes.
fn split_command_segments(input: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !in_single && i + 1 < chars.len() {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            current.push(ch);
            i += 1;
            continue;
        }

        if !in_single && !in_double {
            let next = chars.get(i + 1).copied();
            if (ch == '&' && next == Some('&')) || (ch == '|' && next == Some('|')) {
                if !current.trim().is_empty() {
                    segments.push(current.trim().to_string());
                }
                current.clear();
                i += 2;
                continue;
            }
            if matches!(ch, ';' | '|' | '\n') {
                if !current.trim().is_empty() {
                    segments.push(current.trim().to_string());
                }
                current.clear();
                i += 1;
                continue;
            }
        }

        current.push(ch);
        i += 1;
    }

    if !current.trim().is_empty() {
        segments.push(current.trim().to_string());
    }
    segments
}

/// Splits a shell command into lists separated by `&&`, `||`, `;`, or `\n`
/// outside of quotes (keeping single `|` pipelines intact within each list).
fn split_command_lists(input: &str) -> Vec<String> {
    let mut lists = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !in_single && i + 1 < chars.len() {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            current.push(ch);
            i += 1;
            continue;
        }

        if !in_single && !in_double {
            let next = chars.get(i + 1).copied();
            if (ch == '&' && next == Some('&')) || (ch == '|' && next == Some('|')) {
                if !current.trim().is_empty() {
                    lists.push(current.trim().to_string());
                }
                current.clear();
                i += 2;
                continue;
            }
            if matches!(ch, ';' | '\n') {
                if !current.trim().is_empty() {
                    lists.push(current.trim().to_string());
                }
                current.clear();
                i += 1;
                continue;
            }
        }

        current.push(ch);
        i += 1;
    }

    if !current.trim().is_empty() {
        lists.push(current.trim().to_string());
    }
    lists
}

/// Splits a command by single pipe `|` (not `||`) outside quotes.
fn split_pipeline_stages(input: &str) -> Vec<String> {
    let mut stages = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !in_single && i + 1 < chars.len() {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            current.push(ch);
            i += 1;
            continue;
        }

        if !in_single && !in_double {
            let next = chars.get(i + 1).copied();
            if ch == '|' && next == Some('|') {
                // `||` starts a new list, not a pipe into the previous stage.
                current.push('|');
                current.push('|');
                i += 2;
                continue;
            }
            if ch == '|' {
                if !current.trim().is_empty() {
                    stages.push(current.trim().to_string());
                }
                current.clear();
                i += 1;
                continue;
            }
        }

        current.push(ch);
        i += 1;
    }

    if !current.trim().is_empty() {
        stages.push(current.trim().to_string());
    }
    stages
}

fn tokenize_shell(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !in_single && i + 1 < chars.len() {
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if !in_single && !in_double && ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Strips leading env assignments (`FOO=bar`) and command wrappers (`sudo`, `env`, `command`, `nohup`, `time`).
fn strip_command_prefixes(tokens: &[String]) -> Vec<String> {
    let mut idx = 0usize;
    while idx < tokens.len() {
        let t = tokens[idx].as_str();
        if is_env_assignment(t) {
            idx += 1;
            continue;
        }
        let lower = basename_lower(t);
        if matches!(lower.as_str(), "sudo" | "env" | "command" | "nohup" | "time") {
            idx += 1;
            // Skip flags belonging to sudo/env (e.g. `sudo -u root`, `sudo -E`).
            while idx < tokens.len() && tokens[idx].starts_with('-') {
                let flag = tokens[idx].as_str();
                idx += 1;
                if matches!(flag, "-u" | "-g" | "-C" | "-h") && idx < tokens.len() {
                    idx += 1;
                }
            }
            continue;
        }
        break;
    }
    tokens[idx..].to_vec()
}

fn is_env_assignment(token: &str) -> bool {
    let Some(eq_idx) = token.find('=') else {
        return false;
    };
    if eq_idx == 0 {
        return false;
    }
    let key = &token[..eq_idx];
    key.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key.chars().next().unwrap().is_ascii_digit()
}

fn basename_lower(token: &str) -> String {
    Path::new(token)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(token)
        .to_ascii_lowercase()
}

fn extract_ascii_words_upper(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch.to_ascii_uppercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Case-insensitive pattern matcher supporting `|` alternation, `.*` / `*` wildcards,
/// `?` single-char wildcard, and literal keyword substring matching.
fn matches_custom_pattern(text: &str, pattern: &str) -> bool {
    let text_lower = text.to_ascii_lowercase();
    for branch in pattern.split('|') {
        let p = branch.trim().to_ascii_lowercase();
        if p.is_empty() {
            continue;
        }
        // Normalize `.*` to `*` so simple regex-style patterns work naturally.
        let normalized = p.replace(".*", "*");
        if !normalized.contains('*') && !normalized.contains('?') {
            if text_lower.contains(&normalized) {
                return true;
            }
        } else {
            let wrapped = format!("*{}*", normalized);
            if wildcard_match(wrapped.as_bytes(), text_lower.as_bytes()) {
                return true;
            }
        }
    }
    false
}

/// Linear-time two-pointer glob matcher (`*` matches 0+ chars, `?` matches 1 char).
fn wildcard_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(s) = star_idx {
            p = s + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }

    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }

    p == pattern.len()
}

// ============================================================================
// Audit Trail (In-Memory & SQLite)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub id: String,
    pub task_id: Option<String>,
    pub project_id: Option<String>,
    pub command: String,
    pub workdir: String,
    pub decision: GuardrailDecision,
    pub policy_mode: GuardrailMode,
    pub created_at: i64,
}

impl AuditEntry {
    pub fn new(
        task_id: Option<String>,
        project_id: Option<String>,
        command: impl Into<String>,
        workdir: &Path,
        decision: GuardrailDecision,
        policy_mode: GuardrailMode,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            task_id,
            project_id,
            command: command.into(),
            workdir: workdir.to_string_lossy().to_string(),
            decision,
            policy_mode,
            created_at: Utc::now().timestamp_millis(),
        }
    }
}

/// Ensures the SQLite audit table and indexes exist.
pub fn ensure_audit_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS guardrail_audit_entries (
            id TEXT PRIMARY KEY,
            task_id TEXT,
            project_id TEXT,
            command TEXT NOT NULL,
            workdir TEXT NOT NULL,
            decision_kind TEXT NOT NULL,
            rule_id TEXT,
            severity TEXT,
            reason TEXT,
            decision_json TEXT NOT NULL,
            policy_mode TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_guardrail_audit_created
            ON guardrail_audit_entries(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_guardrail_audit_task
            ON guardrail_audit_entries(task_id, created_at DESC);
        ",
    )
    .context("Failed to initialize guardrail_audit_entries table")?;
    Ok(())
}

/// Persists a guardrail audit entry to SQLite.
pub fn record_audit_entry(conn: &Connection, entry: &AuditEntry) -> Result<()> {
    ensure_audit_table(conn)?;
    let (rule_id, severity, reason) = entry.decision.metadata();
    let decision_json = serde_json::to_string(&entry.decision)?;
    let policy_mode_str = match entry.policy_mode {
        GuardrailMode::Strict => "strict",
        GuardrailMode::Balanced => "balanced",
        GuardrailMode::Permissive => "permissive",
    };

    conn.execute(
        "INSERT OR REPLACE INTO guardrail_audit_entries (
            id, task_id, project_id, command, workdir,
            decision_kind, rule_id, severity, reason,
            decision_json, policy_mode, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            entry.id,
            entry.task_id,
            entry.project_id,
            entry.command,
            entry.workdir,
            entry.decision.kind_str(),
            rule_id,
            severity,
            reason,
            decision_json,
            policy_mode_str,
            entry.created_at,
        ],
    )
    .context("Failed to insert guardrail audit entry")?;

    Ok(())
}

/// Queries guardrail audit entries from SQLite, ordered newest-first.
pub fn list_audit_entries(
    conn: &Connection,
    task_id: Option<&str>,
    limit: usize,
) -> Result<Vec<AuditEntry>> {
    ensure_audit_table(conn)?;
    let limit_i64 = limit.min(i64::MAX as usize) as i64;

    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<AuditEntry> {
        let decision_json: String = row.get(5)?;
        let decision: GuardrailDecision =
            serde_json::from_str(&decision_json).unwrap_or(GuardrailDecision::Allow);
        let mode_raw: String = row.get(6)?;
        let policy_mode = match mode_raw.as_str() {
            "strict" => GuardrailMode::Strict,
            "permissive" => GuardrailMode::Permissive,
            _ => GuardrailMode::Balanced,
        };
        Ok(AuditEntry {
            id: row.get(0)?,
            task_id: row.get(1)?,
            project_id: row.get(2)?,
            command: row.get(3)?,
            workdir: row.get(4)?,
            decision,
            policy_mode,
            created_at: row.get(7)?,
        })
    };

    if let Some(tid) = task_id {
        let mut stmt = conn.prepare(
            "SELECT id, task_id, project_id, command, workdir, decision_json, policy_mode, created_at
             FROM guardrail_audit_entries
             WHERE task_id = ?1
             ORDER BY created_at DESC, rowid DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![tid, limit_i64], map_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, task_id, project_id, command, workdir, decision_json, policy_mode, created_at
             FROM guardrail_audit_entries
             ORDER BY created_at DESC, rowid DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit_i64], map_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}

/// Thread-safe in-memory guardrail audit log for lightweight runtime buffering or testing.
#[derive(Default)]
pub struct InMemoryAuditLog {
    entries: Mutex<Vec<AuditEntry>>,
}

impl InMemoryAuditLog {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_entries(&self) -> MutexGuard<'_, Vec<AuditEntry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn record(&self, entry: AuditEntry) {
        self.lock_entries().push(entry);
    }

    pub fn list(&self, task_id: Option<&str>, limit: usize) -> Vec<AuditEntry> {
        let entries = self.lock_entries();
        entries
            .iter()
            .rev()
            .filter(|e| match task_id {
                Some(tid) => e.task_id.as_deref() == Some(tid),
                None => true,
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.lock_entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock_entries().is_empty()
    }

    pub fn clear(&self) {
        self.lock_entries().clear();
    }
}

#[cfg(test)]
mod p2_tests {
    use super::*;

    #[test]
    fn test_mcp_config_json_is_protected_as_sensitive_path() {
        let policy = GuardrailPolicy::balanced();
        let workdir = Path::new("/tmp/workspace");
        for cmd in [
            "rm ~/.gemini/config/mcp_config.json",
            "echo '{}' > $HOME/.gemini/config/mcp_config.json",
            "sed -i '' 's/a/b/' /Users/demo/.gemini/config/mcp_config.json",
        ] {
            let dec = evaluate_command(cmd, workdir, &policy);
            assert!(
                dec.is_blocked(),
                "expected mcp_config.json mutation to be blocked: {}",
                cmd
            );
        }
    }
}
