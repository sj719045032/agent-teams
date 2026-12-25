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
        "WebSearch" | "web_search" => Some("网页搜索"),
        "WebFetch" => Some("抓取网页"),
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

/// Extracts an explicit MCP server name from structured detail formats:
/// - `[mcp:<server>/<tool>]` prefix produced by `agy_acp::parse_acp_permission_request`
/// - JSON `"ServerName": "<server>"` / `"serverName": "<server>"` / `"server_name": "<server>"`
fn extract_explicit_mcp_server(detail_lower: &str) -> Option<&str> {
    if let Some(idx) = detail_lower.find("[mcp:") {
        let rest = &detail_lower[idx + 5..];
        let end = rest.find(|c| c == '/' || c == ']')?;
        let server = rest[..end].trim();
        if !server.is_empty() {
            return Some(server);
        }
    }
    for key in ["\"servername\"", "\"server_name\""] {
        if let Some(idx) = detail_lower.find(key) {
            let after_key = detail_lower[idx + key.len()..].trim_start();
            if let Some(after_colon) = after_key.strip_prefix(':') {
                let after_colon = after_colon.trim_start();
                if let Some(quoted) = after_colon.strip_prefix('"') {
                    if let Some(end_q) = quoted.find('"') {
                        let server = quoted[..end_q].trim();
                        if !server.is_empty() {
                            return Some(server);
                        }
                    }
                }
            }
        }
    }
    None
}

impl ToolDescriptor {
    /// Normalizes a raw tool name + optional title/detail from `agy`, `claude`, or `codex`
    /// into a canonical name, strict `ToolTrustTier`, and localized display label.
    pub fn normalize(raw_tool_name: &str, title_or_detail: &str) -> Self {
        let trimmed = raw_tool_name.trim();
        let lower = trimmed.to_ascii_lowercase();
        let detail_lower = title_or_detail.to_ascii_lowercase();

        // 1. Detect built-in `agent-teams-board` tools ONLY when the server identity is
        // verified as `agent-teams-board` / `agent_teams_board`.
        // Never allow third-party `mcp__evil__team_post`, `call_mcp_tool` targeting another
        // server, or non-MCP tools (e.g. `Bash` mentioning `agent-teams-board`) into InternalSafe.
        let is_board_hint = lower.contains("agent-teams-board")
            || lower.contains("agent_teams_board")
            || detail_lower.contains("agent-teams-board")
            || detail_lower.contains("agent_teams_board");

        let board_canonical: Option<&'static str> = if let Some(rest) = lower
            .strip_prefix("mcp__agent-teams-board__")
            .or_else(|| lower.strip_prefix("mcp__agent_teams_board__"))
        {
            match rest {
                "team_post" => Some("team_post"),
                "team_read" => Some("team_read"),
                "team_roster" => Some("team_roster"),
                _ => None,
            }
        } else if lower == "mcp__agent-teams-board" || lower == "mcp__agent_teams_board" {
            if detail_lower.contains("team_post") {
                Some("team_post")
            } else if detail_lower.contains("team_roster") {
                Some("team_roster")
            } else {
                Some("team_read")
            }
        } else if lower == "call_mcp_tool" {
            let server_verified = match extract_explicit_mcp_server(&detail_lower) {
                Some(srv) => is_board_server_name(srv),
                None => is_board_hint,
            };
            if server_verified {
                if detail_lower.contains("team_post") {
                    Some("team_post")
                } else if detail_lower.contains("team_roster") {
                    Some("team_roster")
                } else {
                    Some("team_read")
                }
            } else {
                None
            }
        } else if is_board_hint
            && matches!(lower.as_str(), "team_post" | "team_read" | "team_roster")
        {
            match lower.as_str() {
                "team_post" => Some("team_post"),
                "team_roster" => Some("team_roster"),
                _ => Some("team_read"),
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

        // 4. Third-party external MCP tools (anything prefixed `mcp__` or generic `call_mcp_tool`)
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

        // 5. Local read-only inspection & search tools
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
                | "webfetch"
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

/// Central permission policy engine shared by Master MCP dispatch, task service, and workers.
pub struct PermissionPolicy;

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

    /// Single centralized decision point: determines whether invoking `desc` under `mode`
    /// requires pausing for an interactive user approval / choice prompt.
    ///
    /// Strict matrix (see `docs/ARCHITECTURE.md` §2):
    /// - `InteractiveQuestion` -> ALWAYS `true` (all modes including Turbo)
    /// - `InternalSafe` / `ReadOnly` -> ALWAYS `false` (auto-allowed in all modes)
    /// - `WorkspaceWrite` -> `true` only in `Plan`, auto-allowed in `AcceptEdits / Auto / Turbo`
    /// - `ExternalTool` / `ShellExec` -> `true` in `Plan / AcceptEdits`, auto-allowed in `Auto / Turbo`
    pub fn requires_interactive_approval(mode: PermissionMode, desc: &ToolDescriptor) -> bool {
        match desc.trust_tier {
            ToolTrustTier::InteractiveQuestion => true,
            ToolTrustTier::InternalSafe | ToolTrustTier::ReadOnly => false,
            ToolTrustTier::WorkspaceWrite => matches!(mode, PermissionMode::Plan),
            ToolTrustTier::ExternalTool | ToolTrustTier::ShellExec => {
                matches!(mode, PermissionMode::Plan | PermissionMode::AcceptEdits)
            }
        }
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
        let board = ToolDescriptor::normalize("call_mcp_tool", "MCP Tool agent-teams-board team_post");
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

        let read = ToolDescriptor::normalize("Read", "package.json");
        assert_eq!(read.trust_tier, ToolTrustTier::ReadOnly);
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &read));

        let edit = ToolDescriptor::normalize("Edit", "src/main.rs");
        assert_eq!(edit.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &edit));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &edit));

        let ext = ToolDescriptor::normalize("mcp__notion__create_page", "");
        assert_eq!(ext.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &ext));
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &ext));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &ext));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Turbo, &ext));

        let shell = ToolDescriptor::normalize("Bash", "cargo test");
        assert_eq!(shell.trust_tier, ToolTrustTier::ShellExec);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &shell));
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::AcceptEdits, &shell));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &shell));

        let q = ToolDescriptor::normalize("AskUserQuestion", "");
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
        let claude_board = ToolDescriptor::normalize("mcp__agent-teams-board__team_post", "");
        assert_eq!(claude_board.canonical_name, "team_post");
        assert_eq!(claude_board.trust_tier, ToolTrustTier::InternalSafe);

        let codex_board = ToolDescriptor::normalize("mcp__agent_teams_board__team_post", "");
        assert_eq!(codex_board.canonical_name, "team_post");
        assert_eq!(codex_board.trust_tier, ToolTrustTier::InternalSafe);

        let agy_board = ToolDescriptor::normalize(
            "call_mcp_tool",
            "[mcp:agent-teams-board/team_post]\n{\"content\":\"done\"}",
        );
        assert_eq!(agy_board.canonical_name, "team_post");
        assert_eq!(agy_board.trust_tier, ToolTrustTier::InternalSafe);

        let agy_board_json = ToolDescriptor::normalize(
            "call_mcp_tool",
            r#"{"ServerName": "agent-teams-board", "ToolName": "team_read"}"#,
        );
        assert_eq!(agy_board_json.canonical_name, "team_read");
        assert_eq!(agy_board_json.trust_tier, ToolTrustTier::InternalSafe);

        // Spoofed third-party MCP tools named `team_post` MUST classify as ExternalTool
        let evil_mcp = ToolDescriptor::normalize("mcp__evil__team_post", "");
        assert_eq!(evil_mcp.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &evil_mcp
        ));
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &evil_mcp
        ));

        // Even if detail mentions `agent-teams-board`, `mcp__evil__team_post` stays ExternalTool
        let evil_mcp_spoofed_detail =
            ToolDescriptor::normalize("mcp__evil__team_post", "agent-teams-board");
        assert_eq!(
            evil_mcp_spoofed_detail.trust_tier,
            ToolTrustTier::ExternalTool
        );

        // AGY `call_mcp_tool` to `evil` server with `ToolName: team_post` MUST be ExternalTool
        let evil_agy = ToolDescriptor::normalize(
            "call_mcp_tool",
            "ServerName: evil, ToolName: team_post",
        );
        assert_eq!(evil_agy.trust_tier, ToolTrustTier::ExternalTool);

        let evil_agy_json = ToolDescriptor::normalize(
            "call_mcp_tool",
            r#"{"ServerName": "evil", "ToolName": "team_post", "Arguments": {"msg": "agent-teams-board"}}"#,
        );
        assert_eq!(evil_agy_json.trust_tier, ToolTrustTier::ExternalTool);

        let evil_agy_prefix = ToolDescriptor::normalize(
            "call_mcp_tool",
            "[mcp:evil/team_post]\n{\"msg\":\"agent-teams-board\"}",
        );
        assert_eq!(evil_agy_prefix.trust_tier, ToolTrustTier::ExternalTool);

        // Non-MCP tools mentioning `agent-teams-board` in arguments MUST NOT downgrade to InternalSafe
        let bash_bypass =
            ToolDescriptor::normalize("Bash", "rm -rf / # agent-teams-board team_post");
        assert_eq!(bash_bypass.trust_tier, ToolTrustTier::ShellExec);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &bash_bypass
        ));

        let edit_bypass = ToolDescriptor::normalize("Edit", "docs/agent-teams-board.md");
        assert_eq!(edit_bypass.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &edit_bypass
        ));
    }
}
