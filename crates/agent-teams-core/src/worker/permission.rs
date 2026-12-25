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
        "WebFetch" | "web_fetch" | "webfetch" => Some("抓取网页"),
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

        // 4. Third-party external MCP tools & outbound web fetch (SSRF / exfiltration surface)
        if lower.starts_with("mcp__")
            || lower == "call_mcp_tool"
            || matches!(lower.as_str(), "webfetch" | "web_fetch")
        {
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

        // P1-1: WebFetch must be ExternalTool, requiring interactive approval in Plan & AcceptEdits
        let webfetch = ToolDescriptor::normalize("WebFetch", None, None);
        assert_eq!(webfetch.trust_tier, ToolTrustTier::ExternalTool);
        assert_eq!(webfetch.display_label, "抓取网页");
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &webfetch));
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &webfetch
        ));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &webfetch));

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
}
