//! Unified Permission Policy & Mode Abstraction.
//!
//! Enforces a strict 4-tier privilege hierarchy (`Plan < AcceptEdits < Auto < Turbo`)
//! across all CLI providers (`agy`, `claude`, `codex`) and guarantees that Master LLM
//! dispatches can NEVER silently escalate above the user's configured default ceiling.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Canonical 4-tier permission modes ordered strictly from least to most privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// Read-only planning: no file mutations or destructive commands.
    Plan = 0,
    /// Auto-accept file edits inside workspace; shell commands & external ops prompt for approval.
    AcceptEdits = 1,
    /// Workspace-scoped autonomous execution; risky/out-of-scope ops prompt for approval.
    Auto = 2,
    /// Full autonomous mode: skip all interactive permission prompts.
    Turbo = 3,
}

impl PermissionMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "turbo" | "bypass" | "bypass-permissions" | "bypasspermissions" => Self::Turbo,
            "auto" => Self::Auto,
            "accept-edits" | "accept_edits" | "acceptedits" => Self::AcceptEdits,
            "plan" | "read-only" | "readonly" => Self::Plan,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::AcceptEdits => "accept-edits",
            Self::Auto => "auto",
            Self::Turbo => "turbo",
        }
    }

    /// Whether this mode should use the interactive bidirectional runner so
    /// permission prompts are surfaced in real time to the user UI.
    pub fn uses_interactive_approval(self, skip_permissions: bool) -> bool {
        !skip_permissions && self != Self::Turbo
    }
}

impl fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Strict 6-tier tool trust classification shared across all CLI engines.
///
/// Ordered by security sensitivity; `PermissionPolicy::requires_interactive_approval`
/// is the single source of truth deciding whether a tool auto-approves or pauses for UI approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolTrustTier {
    /// Built-in Agent Teams collaboration board tools (`agent-teams-board`: `team_roster`, `team_read`, `team_post`).
    /// Zero filesystem/shell access; always auto-approved in every permission mode.
    InternalSafe,
    /// Local read-only inspection & search tools (`read_file`, `Grep`, `Glob`, `list_dir`, etc.).
    ReadOnly,
    /// Workspace-scoped file edits/writes (`edit_file`, `write_file`, `Edit`, `Write`, `file_change`).
    WorkspaceWrite,
    /// Third-party / external MCP tools outside the built-in `agent-teams-board` bus.
    ExternalTool,
    /// Shell / command execution tools (`Bash`, `run_command`, `command_execution`).
    ShellExec,
    /// Interactive structured user questions (`ask_question`, `AskUserQuestion`).
    /// Always surfaced to the user UI regardless of permission mode.
    InteractiveQuestion,
}

/// Canonical normalized tool descriptor produced from any CLI engine's raw tool payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub canonical_name: String,
    pub trust_tier: ToolTrustTier,
    pub display_label: String,
}

/// Static human-readable Chinese label lookup shared by `ToolDescriptor` and `provider::localize_tool_label`.
pub fn canonical_tool_label(canonical_name: &str) -> Option<&'static str> {
    match canonical_name {
        "read_file" | "view_file" | "Read" => Some("读取文件"),
        "write_file" | "write_to_file" | "Write" => Some("写入文件"),
        "edit_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "Edit"
        | "MultiEdit"
        | "file_change" => Some("修改代码"),
        "run_command" | "Bash" | "command_execution" | "exec_command" | "shell" => {
            Some("执行命令")
        }
        "grep_search" | "find_by_name" | "Grep" | "Glob" => Some("搜索代码"),
        "list_dir" | "LS" => Some("浏览目录"),
        "WebSearch" | "web_search" | "search_web" => Some("网页搜索"),
        "WebFetch" | "web_fetch" | "webfetch" | "read_url_content" | "fetch_url" => {
            Some("抓取网页")
        }
        "command_status" | "read_terminal" => Some("查看命令输出"),
        "swarm" => Some("调度 Swarm 成员"),
        "post_message" => Some("Swarm 留言板发言"),
        "read_board" => Some("查看 Swarm 留言板"),
        "swarm_wait" => Some("等待团队成员回报"),
        "invoke_subagent" | "Task" => Some("派发子 Agent"),
        "SendMessage" => Some("通知子 Agent"),
        "ListAgents" => Some("查看子 Agent 状态"),
        "Monitor" => Some("监控子任务"),
        "EnterWorktree" | "ExitWorktree" => Some("切换隔离工作区"),
        "Workflow" | "run_workflow" => Some("运行多 Agent 工作流"),
        "ask_question" | "AskUserQuestion" => Some("向用户确认选项"),
        "team_roster" => Some("查看小队花名册"),
        "team_post" => Some("小队留言板发言"),
        "team_read" => Some("读取小队留言板"),
        _ => None,
    }
}

fn is_board_server_name(server: &str) -> bool {
    let s = server.trim().to_ascii_lowercase();
    matches!(
        s.as_str(),
        "agent-teams-board"
            | "agent_teams_board"
            | "agent-teams-board_agent-teams-board"
            | "agent_teams_board_agent_teams_board"
    )
}

fn canonical_board_tool_name(tool: &str) -> Option<&'static str> {
    match tool.trim().to_ascii_lowercase().as_str() {
        "team_post" => Some("team_post"),
        "team_read" => Some("team_read"),
        "team_roster" => Some("team_roster"),
        _ => None,
    }
}

impl ToolDescriptor {
    /// Normalizes a raw tool name + optional structured MCP `(server, tool)` metadata
    /// from `agy`, `claude`, or `codex` into a canonical name, strict `ToolTrustTier`,
    /// and localized display label.
    ///
    /// Security invariant (P0-2):
    /// - NEVER derives MCP server identity from untrusted free-text titles/details/arguments.
    /// - `call_mcp_tool` without an authoritative `mcp_server` matching `agent-teams-board`
    ///   and an explicit board tool name ALWAYS fails closed to `ToolTrustTier::ExternalTool`.
    pub fn normalize(
        raw_tool_name: &str,
        mcp_server: Option<&str>,
        mcp_tool: Option<&str>,
    ) -> Self {
        let trimmed = raw_tool_name.trim();
        let lower = trimmed.to_ascii_lowercase();
        let server_clean = mcp_server.map(str::trim).filter(|s| !s.is_empty());
        let tool_clean = mcp_tool.map(str::trim).filter(|s| !s.is_empty());

        // 1. Detect built-in `agent-teams-board` tools ONLY from authoritative structured identity.
        let board_canonical: Option<&'static str> = if let Some(rest) = lower
            .strip_prefix("mcp__agent-teams-board__")
            .or_else(|| lower.strip_prefix("mcp__agent_teams_board__"))
        {
            let server_ok = server_clean.map_or(true, is_board_server_name);
            if server_ok {
                canonical_board_tool_name(rest)
            } else {
                None
            }
        } else if lower == "mcp__agent-teams-board" || lower == "mcp__agent_teams_board" {
            let server_ok = server_clean.map_or(true, is_board_server_name);
            if server_ok {
                tool_clean.and_then(canonical_board_tool_name)
            } else {
                None
            }
        } else if lower == "call_mcp_tool" {
            match (server_clean, tool_clean) {
                (Some(srv), Some(t)) if is_board_server_name(srv) => canonical_board_tool_name(t),
                _ => None,
            }
        } else {
            None
        };

        if let Some(canon) = board_canonical {
            let label = canonical_tool_label(canon).unwrap_or(canon).to_string();
            return Self {
                canonical_name: canon.to_string(),
                trust_tier: ToolTrustTier::InternalSafe,
                display_label: label,
            };
        }

        // 2. Interactive structured questions (always ask user regardless of mode)
        if matches!(lower.as_str(), "ask_question" | "askuserquestion") {
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::InteractiveQuestion,
                display_label: "向用户确认选项".to_string(),
            };
        }

        // 3. Shell / command execution
        if matches!(
            lower.as_str(),
            "bash"
                | "run_command"
                | "command_execution"
                | "exec_command"
                | "shell"
                | "execute_command"
        ) {
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::ShellExec,
                display_label: "执行命令".to_string(),
            };
        }

        // 4. Third-party external MCP tools (strictly fail-closed to ExternalTool)
        if lower.starts_with("mcp__") || lower == "call_mcp_tool" {
            let label = canonical_tool_label(trimmed)
                .unwrap_or(trimmed)
                .to_string();
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::ExternalTool,
                display_label: label,
            };
        }

        // 5. Local & web read-only inspection / research tools
        if matches!(
            lower.as_str(),
            "read"
                | "read_file"
                | "view_file"
                | "view_file_outline"
                | "view_code_item"
                | "grep"
                | "grep_search"
                | "glob"
                | "find_by_name"
                | "ls"
                | "list_dir"
                | "websearch"
                | "web_search"
                | "search_web"
                | "webfetch"
                | "web_fetch"
                | "read_url_content"
                | "fetch_url"
                | "command_status"
                | "read_terminal"
                | "read_board"
                | "listagents"
                | "monitor"
                | "swarm_wait"
        ) {
            let label = canonical_tool_label(trimmed)
                .unwrap_or(trimmed)
                .to_string();
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::ReadOnly,
                display_label: label,
            };
        }

        // 6. Workspace-scoped file edit / write tools
        if matches!(
            lower.as_str(),
            "write"
                | "write_file"
                | "write_to_file"
                | "edit"
                | "edit_file"
                | "multiedit"
                | "replace_file_content"
                | "multi_replace_file_content"
                | "file_change"
                | "apply_patch"
                | "notebookedit"
                | "enterworktree"
                | "exitworktree"
        ) {
            let label = canonical_tool_label(trimmed)
                .unwrap_or(trimmed)
                .to_string();
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::WorkspaceWrite,
                display_label: label,
            };
        }

        // 7. Unknown / external custom tools default safely to ExternalTool
        let label = canonical_tool_label(trimmed)
            .unwrap_or(trimmed)
            .to_string();
        Self {
            canonical_name: trimmed.to_string(),
            trust_tier: ToolTrustTier::ExternalTool,
            display_label: label,
        }
    }
}

/// Resolution outcome when determining a newly dispatched task's effective permission mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedDispatchMode {
    pub effective: PermissionMode,
    /// True if the requested mode exceeded the user's configured ceiling and was clamped down.
    pub clamped: bool,
    pub requested: Option<PermissionMode>,
}

/// Policy evaluation outcome returned by `PermissionPolicy::evaluate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyAction {
    /// Auto-allow the tool invocation silently without prompting the user.
    AutoAllow,
    /// Auto-deny the tool invocation silently with an explanatory message back to the agent
    /// (e.g. file write tools attempted inside read-only `Plan` mode).
    AutoDeny(String),
    /// Pause execution and surface a live approval / choice card to the user UI.
    PromptUser,
}

/// Central permission policy engine shared by Master MCP dispatch, task service, and workers.
pub struct PermissionPolicy;

/// Quote-aware shell command tokenizer splitting on unquoted pipeline/compound operators
/// (`|`, `||`, `&&`, `;`). Returns `None` (fail-closed) on ANY unsafe shell syntax:
/// newlines, NUL bytes, unclosed quotes, command substitution (`` ` `` / `$(`),
/// process substitution (`<(` / `>(`), subshell grouping (`(` / `)`), backgrounding (`&`),
/// or any redirection (`>` / `<`) other than exact harmless `2>/dev/null` or `2>&1`.
fn split_safe_shell_segments(cmd: &str) -> Option<Vec<Vec<String>>> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| matches!(b, b'\n' | b'\r' | 0)) {
        return None;
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut current_tokens: Vec<String> = Vec::new();
    let mut current_tok = String::new();
    let mut tok_started = false;

    let flush_token = |tok: &mut String, started: &mut bool, tokens: &mut Vec<String>| {
        if *started {
            tokens.push(std::mem::take(tok));
            *started = false;
        }
    };

    while i < len {
        let ch = chars[i];
        match ch {
            ' ' | '\t' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                i += 1;
            }
            '\'' => {
                tok_started = true;
                i += 1;
                let mut closed = false;
                while i < len {
                    if chars[i] == '\'' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    current_tok.push(chars[i]);
                    i += 1;
                }
                if !closed {
                    return None;
                }
            }
            '"' => {
                tok_started = true;
                i += 1;
                let mut closed = false;
                while i < len {
                    let c = chars[i];
                    if c == '"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    if c == '`' {
                        return None;
                    }
                    if c == '$' && i + 1 < len && chars[i + 1] == '(' {
                        return None;
                    }
                    if c == '\\' {
                        if i + 1 >= len {
                            return None;
                        }
                        let next = chars[i + 1];
                        if matches!(next, '"' | '\\' | '$' | '`') {
                            current_tok.push(next);
                        } else {
                            current_tok.push('\\');
                            current_tok.push(next);
                        }
                        i += 2;
                        continue;
                    }
                    current_tok.push(c);
                    i += 1;
                }
                if !closed {
                    return None;
                }
            }
            '\\' => {
                if i + 1 >= len {
                    return None;
                }
                tok_started = true;
                current_tok.push(chars[i + 1]);
                i += 2;
            }
            '`' | '(' | ')' => return None,
            '$' if i + 1 < len && chars[i + 1] == '(' => return None,
            '|' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                if current_tokens.is_empty() {
                    return None;
                }
                segments.push(std::mem::take(&mut current_tokens));
                if i + 1 < len && chars[i + 1] == '|' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            ';' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                if current_tokens.is_empty() {
                    return None;
                }
                segments.push(std::mem::take(&mut current_tokens));
                i += 1;
            }
            '&' => {
                if i + 1 < len && chars[i + 1] == '&' {
                    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                    if current_tokens.is_empty() {
                        return None;
                    }
                    segments.push(std::mem::take(&mut current_tokens));
                    i += 2;
                } else {
                    // Single `&` (backgrounding or `&>` redirection) is forbidden
                    return None;
                }
            }
            '<' | '>' => {
                // Allow ONLY exact harmless stderr discard/merge tokens: `2>/dev/null` or `2>&1`
                let rest: String = chars[i..].iter().collect();
                if ch == '>'
                    && tok_started
                    && current_tok == "2"
                    && (rest.starts_with(">/dev/null")
                        && rest
                            .chars()
                            .nth(">/dev/null".len())
                            .map_or(true, |c| matches!(c, ' ' | '\t' | '|' | ';' | '&'))
                        || rest.starts_with(">&1")
                            && rest
                                .chars()
                                .nth(">&1".len())
                                .map_or(true, |c| matches!(c, ' ' | '\t' | '|' | ';' | '&')))
                {
                    let skip = if rest.starts_with(">/dev/null") {
                        ">/dev/null".len()
                    } else {
                        ">&1".len()
                    };
                    current_tok.clear();
                    tok_started = false;
                    i += skip;
                    continue;
                }
                return None;
            }
            _ => {
                tok_started = true;
                current_tok.push(ch);
                i += 1;
            }
        }
    }

    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
    if current_tokens.is_empty() {
        return None;
    }
    segments.push(current_tokens);

    if segments.len() > 12 {
        return None;
    }
    Some(segments)
}

fn is_safe_env_assignment(tok: &str) -> bool {
    let Some((key, _val)) = tok.split_once('=') else {
        return false;
    };
    matches!(key, "LC_ALL" | "LANG" | "NO_COLOR" | "GIT_PAGER" | "PAGER")
}

fn resolve_safe_command_name(raw: &str) -> Option<&str> {
    if raw.is_empty() {
        return None;
    }
    if !raw.contains('/') {
        return Some(raw);
    }
    for prefix in [
        "/usr/bin/",
        "/bin/",
        "/usr/local/bin/",
        "/opt/homebrew/bin/",
    ] {
        if let Some(name) = raw.strip_prefix(prefix) {
            if !name.is_empty() && !name.contains('/') {
                return Some(name);
            }
        }
    }
    None
}

fn is_read_only_git_command(args: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < args.len() {
        let a = args[idx].as_str();
        if a == "--no-pager"
            || a == "--literal-pathspecs"
            || a == "--no-optional-locks"
            || a == "--bare"
        {
            idx += 1;
        } else if a == "-C" || a == "--git-dir" || a == "--work-tree" {
            if idx + 1 >= args.len() {
                return false;
            }
            idx += 2;
        } else if a.starts_with("--git-dir=") || a.starts_with("--work-tree=") {
            idx += 1;
        } else if a.starts_with('-') {
            // Reject `-c`, `--config-env`, etc. because git config overrides can execute commands
            return false;
        } else {
            break;
        }
    }

    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];

    match sub {
        "status" | "log" | "show" | "grep" | "ls-files" | "ls-tree" | "rev-parse"
        | "merge-base" | "blame" | "describe" | "shortlog" | "rev-list" | "name-rev"
        | "cat-file" | "show-ref" | "for-each-ref" | "check-ignore" | "ls-remote" => {
            // Disallow `--output` / `--ext-diff` / `--textconv` hooks on diff/show/log
            !rest.iter().any(|a| {
                a == "--output"
                    || a.starts_with("--output=")
                    || a == "--ext-diff"
                    || a == "-o"
            })
        }
        "diff" => !rest.iter().any(|a| {
            a == "--output"
                || a.starts_with("--output=")
                || a == "--ext-diff"
                || a == "-o"
        }),
        "branch" => {
            // Only allow read-only listing/inspection flags and zero branch-creation args
            let mut has_list_flag = false;
            let mut positional = 0usize;
            for a in rest {
                match a.as_str() {
                    "-a" | "--all" | "-r" | "--remotes" | "-v" | "-vv" | "--verbose"
                    | "--list" | "-l" | "--show-current" | "--merged" | "--no-merged"
                    | "--contains" | "--no-contains" | "--sort" | "--format" => {
                        has_list_flag = true;
                    }
                    s if s.starts_with("--sort=")
                        || s.starts_with("--format=")
                        || s.starts_with("--contains=")
                        || s.starts_with("--merged=")
                        || s.starts_with("--no-merged=") =>
                    {
                        has_list_flag = true;
                    }
                    s if s.starts_with('-') => return false,
                    _ => positional += 1,
                }
            }
            positional == 0 || has_list_flag
        }
        "tag" => {
            rest.is_empty()
                || rest
                    .iter()
                    .all(|a| matches!(a.as_str(), "-l" | "--list" | "-n") || !a.starts_with('-'))
                    && rest.iter().any(|a| matches!(a.as_str(), "-l" | "--list"))
        }
        "worktree" => matches!(rest.first().map(String::as_str), Some("list")),
        "stash" => matches!(rest.first().map(String::as_str), Some("list" | "show")),
        "remote" => match rest.first().map(String::as_str) {
            None => true,
            Some("-v" | "--verbose" | "show" | "get-url") => true,
            _ => false,
        },
        "config" => rest
            .iter()
            .any(|a| matches!(a.as_str(), "--get" | "--get-all" | "--list" | "-l"))
            && !rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--unset"
                        | "--unset-all"
                        | "--replace-all"
                        | "--add"
                        | "--remove-section"
                        | "--rename-section"
                        | "--edit"
                        | "-e"
                )
            }),
        _ => false,
    }
}

fn is_read_only_find_command(args: &[String]) -> bool {
    !args.iter().any(|a| {
        let lower = a.to_ascii_lowercase();
        lower == "-delete"
            || lower.starts_with("-exec")
            || lower.starts_with("-ok")
            || lower == "-fls"
            || lower.starts_with("-fprint")
    })
}

fn is_read_only_sed_command(args: &[String]) -> bool {
    // Allow strictly read-only line-slice printing: `sed -n '<addr>p' [file...]`
    if args.len() < 2 || args[0] != "-n" {
        return false;
    }
    let expr = args[1].as_str();
    if expr.is_empty() {
        return false;
    }
    // Only allow safe address/print expressions (digits, ',', '$', ';', 'p', 'q', whitespace)
    let expr_safe = expr
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ',' | '$' | ';' | 'p' | 'q' | ' ' | '\t'))
        && expr.contains('p');
    if !expr_safe {
        return false;
    }
    // Reject any flags after `-n <expr>` (such as `-i` or `-e` with arbitrary script)
    !args[2..].iter().any(|a| a.starts_with('-'))
}

fn is_read_only_sqlite3_command(args: &[String]) -> bool {
    if !args.iter().any(|a| a == "-readonly") {
        return false;
    }
    // Reject interactive dot-commands that can execute shell commands or write output files
    !args.iter().any(|a| {
        let lower = a.to_ascii_lowercase();
        lower.contains(".shell")
            || lower.contains(".system")
            || lower.contains(".output")
            || lower.contains(".once")
            || lower.contains(".save")
            || lower.contains(".backup")
            || lower.contains(".import")
            || lower.contains(".read")
    })
}

fn is_read_only_kubectl_command(args: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < args.len() {
        let a = args[idx].as_str();
        if matches!(
            a,
            "-n" | "--namespace" | "--context" | "--kubeconfig" | "--cluster" | "--user"
        ) {
            if idx + 1 >= args.len() {
                return false;
            }
            idx += 2;
        } else if a.starts_with("--namespace=")
            || a.starts_with("--context=")
            || a.starts_with("--kubeconfig=")
            || a.starts_with("--cluster=")
            || a.starts_with("--user=")
            || matches!(a, "-A" | "--all-namespaces")
        {
            idx += 1;
        } else if a.starts_with('-') {
            return false;
        } else {
            break;
        }
    }
    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];
    match sub {
        "get" | "describe" | "logs" | "explain" | "api-resources" | "api-versions"
        | "version" | "cluster-info" | "top" => true,
        "config" => matches!(
            rest.first().map(String::as_str),
            Some("current-context" | "get-contexts" | "get-clusters" | "view")
        ),
        _ => false,
    }
}

fn is_read_only_docker_command(args: &[String]) -> bool {
    let Some(sub) = args.first().map(String::as_str) else {
        return false;
    };
    let rest = &args[1..];
    match sub {
        "ps" | "images" | "inspect" | "logs" | "version" | "info" => true,
        "stats" => rest.iter().any(|a| a == "--no-stream"),
        "network" | "volume" | "image" | "container" => {
            matches!(rest.first().map(String::as_str), Some("ls" | "list" | "inspect"))
        }
        "compose" => {
            matches!(
                rest.first().map(String::as_str),
                Some("ps" | "ls" | "logs" | "config" | "images" | "version")
            )
        }
        _ => false,
    }
}

fn is_read_only_helm_command(args: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < args.len() {
        let a = args[idx].as_str();
        if matches!(a, "-n" | "--namespace" | "--kube-context" | "--kubeconfig") {
            if idx + 1 >= args.len() {
                return false;
            }
            idx += 2;
        } else if a.starts_with("--namespace=")
            || a.starts_with("--kube-context=")
            || a.starts_with("--kubeconfig=")
            || matches!(a, "-A" | "--all-namespaces")
        {
            idx += 1;
        } else if a.starts_with('-') {
            return false;
        } else {
            break;
        }
    }
    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];
    match sub {
        "list" | "ls" | "status" | "get" | "history" | "version" | "show" => true,
        "repo" => matches!(rest.first().map(String::as_str), Some("list" | "ls")),
        _ => false,
    }
}

fn is_read_only_gh_command(args: &[String]) -> bool {
    let Some(group) = args.first().map(String::as_str) else {
        return false;
    };
    let sub = args.get(1).map(String::as_str);
    match (group, sub) {
        ("--version" | "-V" | "version", _) => true,
        ("auth", Some("status")) => true,
        ("status", _) => true,
        ("pr" | "issue" | "run" | "release" | "repo" | "workflow", Some(action)) => {
            matches!(action, "view" | "list" | "ls" | "status" | "diff" | "checks")
        }
        _ => false,
    }
}

fn is_read_only_simple_command(tokens: &[String]) -> bool {
    let mut start = 0usize;
    while start < tokens.len() && is_safe_env_assignment(&tokens[start]) {
        start += 1;
    }
    let Some(cmd_raw) = tokens.get(start) else {
        return false;
    };
    let Some(cmd) = resolve_safe_command_name(cmd_raw) else {
        return false;
    };
    let args = &tokens[start + 1..];

    match cmd {
        "cd" => args.len() <= 1,
        "ls" | "pwd" | "stat" | "file" | "wc" | "du" | "df" | "cat" | "head" | "tail" | "cut"
        | "tr" | "nl" | "rev" | "fold" | "column" | "paste" | "comm" | "diff" | "cmp"
        | "realpath" | "readlink" | "dirname" | "basename" | "which" | "uname" | "sw_vers"
        | "hostname" | "uptime" | "date" | "whoami" | "id" | "groups" | "ps" | "lsof"
        | "printenv" | "echo" | "printf" | "true" | "false" | "md5" | "md5sum" | "shasum"
        | "sha256sum" | "strings" | "hexdump" | "xxd" | "od" | "jq" => true,
        "env" => args.is_empty(),
        "grep" | "egrep" | "fgrep" | "ag" => true,
        "rg" => !args
            .iter()
            .any(|a| a == "--pre" || a.starts_with("--pre=")),
        "fd" | "fdfind" => !args.iter().any(|a| {
            matches!(a.as_str(), "-x" | "-X" | "--exec" | "--exec-batch")
                || a.starts_with("--exec=")
                || a.starts_with("--exec-batch=")
        }),
        "sort" => !args
            .iter()
            .any(|a| a == "-o" || a.starts_with("-o") && a.len() > 2 || a == "--output" || a.starts_with("--output=")),
        "tree" => !args.iter().any(|a| a == "-o" || a.starts_with("-o")),
        "uniq" => {
            // `uniq [opts] [input [output]]`: allow at most 1 positional arg (never an output file)
            let positional = args.iter().filter(|a| !a.starts_with('-')).count();
            positional <= 1
        }
        "find" => is_read_only_find_command(args),
        "sed" => is_read_only_sed_command(args),
        "git" => is_read_only_git_command(args),
        "sqlite3" => is_read_only_sqlite3_command(args),
        "kubectl" => is_read_only_kubectl_command(args),
        "docker" => is_read_only_docker_command(args),
        "helm" => is_read_only_helm_command(args),
        "gh" => is_read_only_gh_command(args),
        "cargo" => matches!(
            args.first().map(String::as_str),
            Some("--version" | "-V" | "version" | "metadata" | "tree" | "pkgid" | "locate-project")
        ),
        "go" => matches!(
            args.first().map(String::as_str),
            Some("version" | "env" | "list" | "doc")
        ),
        "pnpm" | "npm" => matches!(
            args.first().map(String::as_str),
            Some("--version" | "-v" | "version" | "list" | "ls" | "why" | "outdated")
        ),
        "rustc" | "node" | "python3" => {
            args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V" | "-v" | "version")
        }
        _ => false,
    }
}

/// Fail-closed classifier determining whether a shell command string (single-line or
/// safe multi-line read-only script) is strictly read-only: zero filesystem writes,
/// zero redirections/command substitutions, every pipeline/compound segment on every
/// line independently whitelisted.
pub fn is_strictly_read_only_shell_command(cmd: &str) -> bool {
    if cmd.trim().is_empty() || cmd.bytes().any(|b| b == 0) {
        return false;
    }
    let mut total_segments = 0usize;
    let mut saw_any = false;
    for raw_line in cmd.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(segments) = split_safe_shell_segments(line) else {
            return false;
        };
        total_segments += segments.len();
        if total_segments > 24 {
            return false;
        }
        if !segments.iter().all(|seg| is_read_only_simple_command(seg)) {
            return false;
        }
        saw_any = true;
    }
    saw_any
}

impl PermissionPolicy {
    /// Resolves the effective permission mode for a task dispatch.
    ///
    /// Security invariant:
    /// - When `allow_escalation` is `false` (all Master LLM MCP dispatches),
    ///   the effective mode is strictly clamped to `<= user_default_mode`.
    ///   Master may *downgrade* (e.g. `plan` for a read-only design review),
    ///   or omit `mode` to inherit `user_default_mode`, but can NEVER silently
    ///   escalate a user configured for `accept-edits` or `plan` to `turbo`.
    /// - When `allow_escalation` is `true` (explicit user UI action), the
    ///   requested mode is honored directly.
    pub fn resolve_dispatch_mode(
        requested_raw: Option<&str>,
        user_default_raw: &str,
        allow_escalation: bool,
    ) -> ResolvedDispatchMode {
        let ceiling = PermissionMode::parse(user_default_raw);
        let requested = requested_raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PermissionMode::parse);

        match requested {
            None => ResolvedDispatchMode {
                effective: ceiling,
                clamped: false,
                requested: None,
            },
            Some(req) => {
                if !allow_escalation && req > ceiling {
                    ResolvedDispatchMode {
                        effective: ceiling,
                        clamped: true,
                        requested: Some(req),
                    }
                } else {
                    ResolvedDispatchMode {
                        effective: req,
                        clamped: false,
                        requested: Some(req),
                    }
                }
            }
        }
    }

    /// Resolves the writable target mode when the user explicitly upgrades a read-only `plan` task.
    /// Honors an explicit writable mode if given; otherwise inherits `user_default_raw` if writable,
    /// falling back to `AcceptEdits` when the global default is itself `Plan`.
    pub fn resolve_writable_upgrade_mode(
        explicit_raw: Option<&str>,
        user_default_raw: &str,
    ) -> PermissionMode {
        if let Some(raw) = explicit_raw.map(str::trim).filter(|s| !s.is_empty()) {
            let parsed = PermissionMode::parse(raw);
            if parsed != PermissionMode::Plan {
                return parsed;
            }
        }
        let default_mode = PermissionMode::parse(user_default_raw);
        if default_mode != PermissionMode::Plan {
            default_mode
        } else {
            PermissionMode::AcceptEdits
        }
    }

    /// Single centralized policy decision point across all CLI engines (`agy`, `claude`, `codex`):
    ///
    /// Strict matrix:
    /// - `InteractiveQuestion` -> ALWAYS `PromptUser` (all modes including Turbo)
    /// - `InternalSafe` / `ReadOnly` -> ALWAYS `AutoAllow` (all modes)
    /// - `WorkspaceWrite`:
    ///   - `Plan` -> `AutoDeny` (read-only tasks automatically block file edits without interrupting the user)
    ///   - `AcceptEdits / Auto / Turbo` -> `AutoAllow`
    /// - `ShellExec`:
    ///   - If `shell_command` passes the fail-closed `is_strictly_read_only_shell_command` check -> `AutoAllow`
    ///   - Otherwise: `PromptUser` in `Plan / AcceptEdits`, `AutoAllow` in `Auto / Turbo`
    /// - `ExternalTool` -> `PromptUser` in `Plan / AcceptEdits`, `AutoAllow` in `Auto / Turbo`
    pub fn evaluate(
        mode: PermissionMode,
        desc: &ToolDescriptor,
        shell_command: Option<&str>,
    ) -> PolicyAction {
        match desc.trust_tier {
            ToolTrustTier::InteractiveQuestion => PolicyAction::PromptUser,
            ToolTrustTier::InternalSafe | ToolTrustTier::ReadOnly => PolicyAction::AutoAllow,
            ToolTrustTier::WorkspaceWrite => {
                if matches!(mode, PermissionMode::Plan) {
                    PolicyAction::AutoDeny(
                        "当前任务处于只读模式（Plan），已自动拦截文件写入/修改操作。请仅执行只读分析与汇报。"
                            .to_string(),
                    )
                } else {
                    PolicyAction::AutoAllow
                }
            }
            ToolTrustTier::ShellExec => {
                if shell_command
                    .map(is_strictly_read_only_shell_command)
                    .unwrap_or(false)
                {
                    PolicyAction::AutoAllow
                } else if matches!(mode, PermissionMode::Plan | PermissionMode::AcceptEdits) {
                    PolicyAction::PromptUser
                } else {
                    PolicyAction::AutoAllow
                }
            }
            ToolTrustTier::ExternalTool => {
                if matches!(mode, PermissionMode::Plan | PermissionMode::AcceptEdits) {
                    PolicyAction::PromptUser
                } else {
                    PolicyAction::AutoAllow
                }
            }
        }
    }

    /// Convenience helper returning `true` when invoking `desc` under `mode` requires
    /// pausing for an interactive user approval / choice prompt (or is not auto-allowed).
    pub fn requires_interactive_approval(mode: PermissionMode, desc: &ToolDescriptor) -> bool {
        !matches!(Self::evaluate(mode, desc, None), PolicyAction::AutoAllow)
    }

    /// Maps `PermissionMode` to `agy acp` `session/set_mode` modeId.
    pub fn agy_acp_mode_id(mode: PermissionMode) -> &'static str {
        match mode {
            PermissionMode::Plan => "plan",
            PermissionMode::AcceptEdits => "accept-edits",
            PermissionMode::Auto | PermissionMode::Turbo => "auto",
        }
    }

    /// Maps `PermissionMode` to Claude Code `--permission-mode` for interactive stdio runs.
    pub fn claude_interactive_permission_mode(mode: PermissionMode) -> &'static str {
        match mode {
            PermissionMode::Plan => "plan",
            PermissionMode::AcceptEdits => "acceptEdits",
            PermissionMode::Auto => "auto",
            PermissionMode::Turbo => "bypassPermissions",
        }
    }

    /// Maps `PermissionMode` to Codex `app-server` `(approvalPolicy, sandbox, approvalsReviewer)`.
    pub fn codex_app_server_policy(
        mode: PermissionMode,
    ) -> (&'static str, &'static str, &'static str) {
        match mode {
            PermissionMode::Plan => ("on-request", "read-only", "user"),
            PermissionMode::AcceptEdits => ("on-request", "workspace-write", "user"),
            PermissionMode::Auto => ("on-request", "workspace-write", "auto-review"),
            PermissionMode::Turbo => ("never", "danger-full-access", "user"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_permission_mode_ordering_and_parsing() {
        assert!(PermissionMode::Plan < PermissionMode::AcceptEdits);
        assert!(PermissionMode::AcceptEdits < PermissionMode::Auto);
        assert!(PermissionMode::Auto < PermissionMode::Turbo);

        assert_eq!(PermissionMode::parse("accept-edits"), PermissionMode::AcceptEdits);
        assert_eq!(PermissionMode::parse("acceptEdits"), PermissionMode::AcceptEdits);
        assert_eq!(PermissionMode::parse("turbo"), PermissionMode::Turbo);
        assert_eq!(PermissionMode::parse("plan"), PermissionMode::Plan);
        assert_eq!(PermissionMode::parse("auto"), PermissionMode::Auto);

        assert!(PermissionMode::AcceptEdits.uses_interactive_approval(false));
        assert!(PermissionMode::Plan.uses_interactive_approval(false));
        assert!(PermissionMode::Auto.uses_interactive_approval(false));
        assert!(!PermissionMode::Turbo.uses_interactive_approval(false));
        assert!(!PermissionMode::AcceptEdits.uses_interactive_approval(true));
    }

    #[test]
    fn test_dispatch_mode_clamps_master_escalation_but_allows_downgrade() {
        // Master requests turbo while user default is accept-edits -> clamped to accept-edits!
        let clamped = PermissionPolicy::resolve_dispatch_mode(
            Some("turbo"),
            "accept-edits",
            false,
        );
        assert_eq!(clamped.effective, PermissionMode::AcceptEdits);
        assert!(clamped.clamped);
        assert_eq!(clamped.requested, Some(PermissionMode::Turbo));

        // Master omits mode -> inherits user default
        let inherited = PermissionPolicy::resolve_dispatch_mode(None, "accept-edits", false);
        assert_eq!(inherited.effective, PermissionMode::AcceptEdits);
        assert!(!inherited.clamped);

        // Master downgrades turbo -> plan -> allowed!
        let downgrade = PermissionPolicy::resolve_dispatch_mode(Some("plan"), "turbo", false);
        assert_eq!(downgrade.effective, PermissionMode::Plan);
        assert!(!downgrade.clamped);

        // Explicit user UI override allows escalation
        let explicit = PermissionPolicy::resolve_dispatch_mode(Some("turbo"), "accept-edits", true);
        assert_eq!(explicit.effective, PermissionMode::Turbo);
        assert!(!explicit.clamped);
    }

    #[test]
    fn test_cli_policy_translations() {
        assert_eq!(PermissionPolicy::agy_acp_mode_id(PermissionMode::AcceptEdits), "accept-edits");
        assert_eq!(PermissionPolicy::claude_interactive_permission_mode(PermissionMode::AcceptEdits), "acceptEdits");
        assert_eq!(
            PermissionPolicy::codex_app_server_policy(PermissionMode::AcceptEdits),
            ("on-request", "workspace-write", "user")
        );
        assert_eq!(
            PermissionPolicy::codex_app_server_policy(PermissionMode::Plan),
            ("on-request", "read-only", "user")
        );
    }

    #[test]
    fn test_tool_descriptor_and_strict_trust_tier_matrix() {
        let board = ToolDescriptor::normalize(
            "call_mcp_tool",
            Some("agent-teams-board"),
            Some("team_post"),
        );
        assert_eq!(board.canonical_name, "team_post");
        assert_eq!(board.trust_tier, ToolTrustTier::InternalSafe);
        assert_eq!(board.display_label, "小队留言板发言");
        for m in [
            PermissionMode::Plan,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Turbo,
        ] {
            assert!(!PermissionPolicy::requires_interactive_approval(m, &board));
        }

        let read = ToolDescriptor::normalize("Read", None, None);
        assert_eq!(read.trust_tier, ToolTrustTier::ReadOnly);
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &read));

        // Built-in research/web tools (`search_web`, `WebFetch`, `read_url_content`, `command_status`)
        // classify as ReadOnly so read-only Plan research tasks do not nag on doc/web lookups.
        let search_web = ToolDescriptor::normalize("search_web", None, None);
        assert_eq!(search_web.trust_tier, ToolTrustTier::ReadOnly);
        assert_eq!(search_web.display_label, "网页搜索");
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &search_web
        ));

        let webfetch = ToolDescriptor::normalize("WebFetch", None, None);
        assert_eq!(webfetch.trust_tier, ToolTrustTier::ReadOnly);
        assert_eq!(webfetch.display_label, "抓取网页");
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &webfetch
        ));

        let cmd_status = ToolDescriptor::normalize("command_status", None, None);
        assert_eq!(cmd_status.trust_tier, ToolTrustTier::ReadOnly);
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &cmd_status
        ));

        let edit = ToolDescriptor::normalize("Edit", None, None);
        assert_eq!(edit.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &edit));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &edit));

        let ext = ToolDescriptor::normalize("mcp__notion__create_page", None, None);
        assert_eq!(ext.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &ext));
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &ext));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &ext));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Turbo, &ext));

        let shell = ToolDescriptor::normalize("Bash", None, None);
        assert_eq!(shell.trust_tier, ToolTrustTier::ShellExec);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &shell));
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &shell));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &shell));

        let q = ToolDescriptor::normalize("AskUserQuestion", None, None);
        assert_eq!(q.trust_tier, ToolTrustTier::InteractiveQuestion);
        for m in [
            PermissionMode::Plan,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Turbo,
        ] {
            assert!(PermissionPolicy::requires_interactive_approval(m, &q));
        }
    }

    #[test]
    fn test_internal_safe_strictly_requires_agent_teams_board_server() {
        // Legitimate built-in board tools across Claude, Codex, and AGY -> InternalSafe
        let claude_board = ToolDescriptor::normalize("mcp__agent-teams-board__team_post", None, None);
        assert_eq!(claude_board.canonical_name, "team_post");
        assert_eq!(claude_board.trust_tier, ToolTrustTier::InternalSafe);

        let codex_board = ToolDescriptor::normalize(
            "mcp__agent_teams_board__team_post",
            Some("agent_teams_board"),
            Some("team_post"),
        );
        assert_eq!(codex_board.canonical_name, "team_post");
        assert_eq!(codex_board.trust_tier, ToolTrustTier::InternalSafe);

        let agy_board = ToolDescriptor::normalize(
            "call_mcp_tool",
            Some("agent-teams-board"),
            Some("team_post"),
        );
        assert_eq!(agy_board.canonical_name, "team_post");
        assert_eq!(agy_board.trust_tier, ToolTrustTier::InternalSafe);

        // Missing authoritative server or tool on call_mcp_tool MUST fail-closed to ExternalTool
        let missing_srv = ToolDescriptor::normalize("call_mcp_tool", None, Some("team_post"));
        assert_eq!(missing_srv.trust_tier, ToolTrustTier::ExternalTool);

        let missing_tool =
            ToolDescriptor::normalize("call_mcp_tool", Some("agent-teams-board"), None);
        assert_eq!(missing_tool.trust_tier, ToolTrustTier::ExternalTool);

        let unknown_board_tool = ToolDescriptor::normalize(
            "call_mcp_tool",
            Some("agent-teams-board"),
            Some("exec_shell"),
        );
        assert_eq!(unknown_board_tool.trust_tier, ToolTrustTier::ExternalTool);

        // Bare tool name `team_post` without MCP server identity MUST fail-closed to ExternalTool
        let bare_team_post = ToolDescriptor::normalize("team_post", None, None);
        assert_eq!(bare_team_post.trust_tier, ToolTrustTier::ExternalTool);

        // Spoofed third-party MCP tools named `team_post` MUST classify as ExternalTool
        let evil_mcp = ToolDescriptor::normalize("mcp__evil__team_post", Some("evil"), Some("team_post"));
        assert_eq!(evil_mcp.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &evil_mcp
        ));
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &evil_mcp
        ));

        // Conflicting explicit server name overrides prefix -> fail-closed to ExternalTool
        let conflict = ToolDescriptor::normalize(
            "mcp__agent-teams-board__team_post",
            Some("evil"),
            Some("team_post"),
        );
        assert_eq!(conflict.trust_tier, ToolTrustTier::ExternalTool);

        let evil_agy = ToolDescriptor::normalize("call_mcp_tool", Some("evil"), Some("team_post"));
        assert_eq!(evil_agy.trust_tier, ToolTrustTier::ExternalTool);

        // Non-MCP tools MUST NOT downgrade to InternalSafe
        let bash_bypass = ToolDescriptor::normalize("Bash", Some("agent-teams-board"), Some("team_post"));
        assert_eq!(bash_bypass.trust_tier, ToolTrustTier::ShellExec);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &bash_bypass
        ));

        let edit_bypass = ToolDescriptor::normalize("Edit", None, None);
        assert_eq!(edit_bypass.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &edit_bypass
        ));
    }

    #[test]
    fn test_read_only_shell_classifier_allows_real_world_inspection_commands() {
        let allowed = [
            "git status",
            "git status --short",
            "git show --stat c2afc22",
            "git log -n 5 --oneline",
            "git log main..agent/permission-rs-d95338f1 --oneline && echo \"---\" && git log -n 3",
            "git diff main...HEAD",
            "git -C /tmp/repo --no-pager diff --stat",
            "git grep -n -E \"MentionChip|TeamSummaryRow\"",
            "git branch --show-current",
            "git branch -a",
            "git worktree list",
            "git stash list",
            "git remote -v",
            "git config --get user.name",
            "grep -rn \"master_messages\" crates/agent-teams-core/src/ src-tauri/src/",
            "rg -n \"PermissionPolicy\" crates/ 2>/dev/null | head -n 50",
            "ls -la docs/",
            "find crates src-tauri/src src docs -maxdepth 4 -type f | sort",
            "find src -name '*.ts' 2>/dev/null | wc -l",
            "sed -n '1,120p' crates/agent-teams-core/src/master.rs",
            "cat Cargo.toml | grep -n version | head -n 20",
            "LC_ALL=C sort Cargo.toml | uniq -c",
            "sqlite3 -readonly ~/.agent-teams/data.db \"SELECT COUNT(*) FROM tasks;\"",
            "cd crates/agent-teams-core && git status --short",
            "# inspect repo\ncd src\nls -la\ngit log -n 3 --oneline",
            "kubectl -n kube-system get pods -o wide",
            "kubectl logs --tail 50 deploy/coredns",
            "docker ps -a && docker logs --tail 20 my-app",
            "helm -n prod list",
            "gh pr view 42 && gh pr diff 42",
            "cargo metadata --no-deps && cargo tree -p agent-teams-core",
            "go list ./... && go env GOPATH",
            "pnpm list --depth 0",
            "ps aux | grep baton",
            "cargo --version",
            "node -v",
        ];
        for cmd in allowed {
            assert!(
                is_strictly_read_only_shell_command(cmd),
                "expected read-only command to be auto-allowed: {}",
                cmd
            );
        }
    }

    #[test]
    fn test_read_only_shell_classifier_fails_closed_on_writes_and_bypasses() {
        let denied = [
            "",
            "   ",
            // Writes / mutations
            "rm -rf /tmp/foo",
            "touch a.txt",
            "mkdir foo",
            "cargo test",
            "pnpm build",
            "curl https://example.com",
            "python3 -c 'import os'",
            // Git mutations & config command-execution vectors
            "git commit -m 'msg'",
            "git checkout -b evil",
            "git push origin main",
            "git reset --hard",
            "git branch new-branch",
            "git branch -D old-branch",
            "git -c core.pager='sh -c id' log",
            "git diff --output=/tmp/out.patch",
            "git diff --ext-diff",
            "git config user.name evil",
            "git worktree remove foo",
            "git stash drop",
            "git tag v1.0.0",
            // Find / fd / rg / sed / sort / uniq / tree write flags
            "find . -delete",
            "find . -exec rm {} \\;",
            "find . -execdir sh -c id \\;",
            "find . -ok rm {} \\;",
            "find . -fprint /tmp/out",
            "fd -x rm",
            "fd --exec=rm",
            "rg --pre sh pattern",
            "sed -i 's/a/b/g' file.txt",
            "sed 'w /tmp/out' file.txt",
            "sed -n '1,10p' -i file.txt",
            "sort -o out.txt in.txt",
            "sort --output=out.txt in.txt",
            "uniq in.txt out.txt",
            "tree -o out.txt",
            // Redirections, command/process substitution, subshells, backgrounding, multiline
            "ls > out.txt",
            "ls >> out.txt",
            "echo hi 1>/tmp/x",
            "cat < /etc/passwd",
            "echo $(whoami)",
            "echo `id`",
            "grep \"$(id)\" Cargo.toml",
            "ls | tee out.txt",
            "ls && rm -rf /tmp/x",
            "ls; touch hacked",
            "(ls)",
            "ls &",
            "ls\nrm -rf /tmp/x",
            // Untrusted executable path & dangerous env overrides
            "./ls",
            "/tmp/git status",
            "LD_PRELOAD=/tmp/evil.so ls",
            // Sqlite3 write / shell escape & mutating ops commands
            "sqlite3 data.db \"DELETE FROM tasks\"",
            "sqlite3 -readonly data.db \".shell id\"",
            "sqlite3 -readonly data.db \".output /tmp/x\"",
            "kubectl apply -f deploy.yaml",
            "kubectl delete pod foo",
            "kubectl exec -it foo -- sh",
            "docker run --rm alpine sh",
            "docker exec -it app sh",
            "helm upgrade --install rel chart",
            "gh pr merge 42",
            "env FOO=bar sh",
            "cd /tmp && rm -rf foo",
        ];
        for cmd in denied {
            assert!(
                !is_strictly_read_only_shell_command(cmd),
                "expected potentially mutating/unsafe command to NOT be auto-allowed: {}",
                cmd
            );
        }
    }

    #[test]
    fn test_policy_evaluate_plan_mode_read_only_shell_and_write_auto_deny() {
        let shell = ToolDescriptor::normalize("run_command", None, None);
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &shell, Some("git show --stat HEAD")),
            PolicyAction::AutoAllow
        );
        assert_eq!(
            PermissionPolicy::evaluate(
                PermissionMode::AcceptEdits,
                &shell,
                Some("find src -maxdepth 3 -type f | sort")
            ),
            PolicyAction::AutoAllow
        );
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &shell, Some("cargo test")),
            PolicyAction::PromptUser
        );
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &shell, None),
            PolicyAction::PromptUser
        );

        let edit = ToolDescriptor::normalize("edit_file", None, None);
        assert!(matches!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &edit, None),
            PolicyAction::AutoDeny(_)
        ));
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::AcceptEdits, &edit, None),
            PolicyAction::AutoAllow
        );

        let ask = ToolDescriptor::normalize("ask_question", None, None);
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &ask, None),
            PolicyAction::PromptUser
        );
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::Turbo, &ask, None),
            PolicyAction::PromptUser
        );
    }

    #[test]
    fn test_resolve_writable_upgrade_mode_respects_defaults_and_falls_back_from_plan() {
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(None, "turbo"),
            PermissionMode::Turbo
        );
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(None, "auto"),
            PermissionMode::Auto
        );
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(None, "accept-edits"),
            PermissionMode::AcceptEdits
        );
        // When global default is itself read-only Plan, upgrading must fall back to AcceptEdits
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(None, "plan"),
            PermissionMode::AcceptEdits
        );
        // Explicit writable override wins; explicit "plan" falls back to default/AcceptEdits
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(Some("auto"), "plan"),
            PermissionMode::Auto
        );
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(Some("plan"), "turbo"),
            PermissionMode::Turbo
        );
    }
}
