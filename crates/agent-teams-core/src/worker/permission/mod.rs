//! Unified Permission Policy & Mode Abstraction.
//!
//! Enforces a strict 4-tier privilege hierarchy (`Plan < AcceptEdits < Auto < Turbo`)
//! across all CLI providers (`agy`, `claude`, `codex`) and guarantees that Master LLM
//! dispatches can NEVER silently escalate above the user's configured default ceiling.
//!
//! Submodule layout:
//! - [`tool_descriptor`]: CLI tool normalization (`ToolDescriptor`, `ToolTrustTier`, localized labels)
//! - [`shell_lexer`]: Quote-aware shell command tokenizer & harmless redirection parser
//! - [`shell_readonly`]: Read-only shell classifier, shell wrappers, and POSIX/text validators
//! - [`shell_cli`]: Read-only subcommand allowlists for dev & ops CLIs (`git`, `gh`, `kubectl`, etc.)

mod shell_cli;
mod shell_lexer;
mod shell_readonly;
mod tool_descriptor;

pub use shell_readonly::is_strictly_read_only_shell_command;
pub use tool_descriptor::{canonical_tool_label, ToolDescriptor, ToolTrustTier};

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
        let clamped = PermissionPolicy::resolve_dispatch_mode(
            Some("turbo"),
            "accept-edits",
            false,
        );
        assert_eq!(clamped.effective, PermissionMode::AcceptEdits);
        assert!(clamped.clamped);
        assert_eq!(clamped.requested, Some(PermissionMode::Turbo));

        let inherited = PermissionPolicy::resolve_dispatch_mode(None, "accept-edits", false);
        assert_eq!(inherited.effective, PermissionMode::AcceptEdits);
        assert!(!inherited.clamped);

        let downgrade = PermissionPolicy::resolve_dispatch_mode(Some("plan"), "turbo", false);
        assert_eq!(downgrade.effective, PermissionMode::Plan);
        assert!(!downgrade.clamped);

        let explicit = PermissionPolicy::resolve_dispatch_mode(Some("turbo"), "accept-edits", true);
        assert_eq!(explicit.effective, PermissionMode::Turbo);
        assert!(!explicit.clamped);
    }

    #[test]
    fn test_cli_policy_translations() {
        assert_eq!(PermissionPolicy::agy_acp_mode_id(PermissionMode::AcceptEdits), "accept-edits");
        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode(PermissionMode::AcceptEdits),
            "acceptEdits"
        );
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
        assert_eq!(
            PermissionPolicy::resolve_writable_upgrade_mode(None, "plan"),
            PermissionMode::AcceptEdits
        );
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
