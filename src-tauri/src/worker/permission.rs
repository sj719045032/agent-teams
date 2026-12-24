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
}
