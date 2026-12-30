//! Unified Permission Policy & Mode Abstraction.
//!
//! Enforces a crisp 2-tier privilege hierarchy (`Auto < Turbo`) across all CLI
//! providers (`agy`, `claude`, `codex`) and guarantees that Master LLM dispatches
//! can NEVER silently escalate above the user's configured default ceiling.
//!
//! **Dual-Axis Orthogonality Invariant**:
//! `PermissionMode` governs *worker-internal tool privileges* and is strictly orthogonal to
//! `crate::models::AutonomyLevel`, which governs *cross-stage orchestration & delivery*.
//! `PermissionPolicy::evaluate` never depends on `AutonomyLevel`.
//!
//! Submodule layout:
//! - [`tool_descriptor`]: CLI tool normalization (`ToolDescriptor`, `ToolTrustTier`, localized labels)
//! - [`workspace_lock`]: Workspace write lock & cross-directory write protection (`WorkspaceWritePolicy`)

mod tool_descriptor;
mod workspace_lock;

pub use tool_descriptor::{canonical_tool_label, ToolDescriptor, ToolTrustTier};
pub(crate) use workspace_lock::resolve_path_best_effort;
pub use workspace_lock::{WorkspaceWriteMode, WorkspaceWritePolicy, WriteLockViolation};

use crate::i18n::{normalize_locale, Locale};
use crate::models::AutonomyLevel;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Canonical 2-tier permission modes ordered strictly from least to most privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// Supervised workspace execution: safe in-workspace edits & routine commands run
    /// automatically inside the CLI, while risky/out-of-scope escalations prompt for approval.
    Auto = 0,
    /// Full autonomous mode: skip all interactive permission prompts.
    Turbo = 1,
}

impl PermissionMode {
    /// Strict parser that recognizes canonical modes (`auto` / `turbo`) and legacy
    /// aliases, returning `Err` for any unknown, empty, or corrupted mode string.
    pub fn try_parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "turbo" | "bypass" | "bypass-permissions" | "bypasspermissions" => Ok(Self::Turbo),
            "auto" | "accept-edits" | "accept_edits" | "acceptedits" | "plan" | "read-only"
            | "readonly" => Ok(Self::Auto),
            other => Err(format!("不支持的权限模式: '{}'", other)),
        }
    }

    /// Lossy Fail-Closed parser: any unknown, empty, corrupted, or legacy value
    /// ALWAYS tightens to `PermissionMode::Auto` and NEVER fails-open to `Turbo`.
    pub fn parse(raw: &str) -> Self {
        Self::try_parse(raw).unwrap_or(Self::Auto)
    }

    pub fn as_str(self) -> &'static str {
        match self {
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
    ///   Master can NEVER silently escalate a user configured for `auto` to `turbo`.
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

    /// Single centralized policy decision point across all CLI engines (`agy`, `claude`, `codex`):
    ///
    /// Strict 2-tier matrix:
    /// - `InteractiveQuestion` -> ALWAYS `PromptUser` (all modes including Turbo)
    /// - `InternalSafe` / `ReadOnly` -> ALWAYS `AutoAllow` (all modes)
    /// - `WorkspaceWrite` / `ShellExec` / `ExternalTool`:
    ///   - `Auto` -> `PromptUser` (routine workspace ops are already auto-approved inside each CLI;
    ///     any request escalated to Baton represents a risky or out-of-scope action needing approval)
    ///   - `Turbo` -> `AutoAllow`
    pub fn evaluate(mode: PermissionMode, desc: &ToolDescriptor) -> PolicyAction {
        match desc.trust_tier {
            ToolTrustTier::InteractiveQuestion => PolicyAction::PromptUser,
            ToolTrustTier::InternalSafe | ToolTrustTier::ReadOnly => PolicyAction::AutoAllow,
            ToolTrustTier::WorkspaceWrite
            | ToolTrustTier::ShellExec
            | ToolTrustTier::ExternalTool => match mode {
                PermissionMode::Auto => PolicyAction::PromptUser,
                PermissionMode::Turbo => PolicyAction::AutoAllow,
            },
        }
    }

    /// Convenience helper returning `true` when invoking `desc` under `mode` requires
    /// pausing for an interactive user approval / choice prompt.
    pub fn requires_interactive_approval(mode: PermissionMode, desc: &ToolDescriptor) -> bool {
        !matches!(Self::evaluate(mode, desc), PolicyAction::AutoAllow)
    }

    /// Maps `PermissionMode` to `agy acp` `session/set_mode` modeId.
    pub fn agy_acp_mode_id(_mode: PermissionMode) -> &'static str {
        "auto"
    }

    /// Write-lock-aware `agy acp` `session/set_mode` modeId selection:
    /// - `ReadOnlyLocked` (`direct` Git main repo / cleaned worktree) -> `"plan"` so `agy`
    ///   never auto-approves in-cwd edits without consulting Baton.
    /// - Otherwise -> `"auto"`.
    pub fn agy_acp_mode_id_for_policy(
        mode: PermissionMode,
        write_policy: &WorkspaceWritePolicy,
    ) -> &'static str {
        if write_policy.is_read_only_locked() {
            "plan"
        } else {
            Self::agy_acp_mode_id(mode)
        }
    }

    /// Returns whether `agy acp` should enable `--sandbox` (terminal restrictions) at launch.
    /// Enforced for read-only locked main repos and unbound General workspace tasks.
    pub fn agy_acp_uses_sandbox(write_policy: &WorkspaceWritePolicy) -> bool {
        write_policy.is_read_only_locked() || write_policy.is_unbound_workspace
    }

    /// Returns whether `agy acp` may launch with `--dangerously-skip-permissions`.
    /// Read-only locked (`direct` Git repo), unbound General workspace tasks, AND worktree
    /// tasks with protected main repositories keep permission callbacks active so
    /// `WorkspaceWritePolicy` enforces hard write locks & cross-directory protection even
    /// in Turbo (while `decide_tool_permission` auto-allows valid in-worktree ops silently).
    pub fn agy_acp_allows_skip_permissions(
        mode: PermissionMode,
        write_policy: &WorkspaceWritePolicy,
    ) -> bool {
        mode == PermissionMode::Turbo
            && !write_policy.enforce_cli_sandbox
            && !write_policy.is_read_only_locked()
            && write_policy.protected_repo_roots.is_empty()
    }

    /// Maps `PermissionMode` to Claude Code `--permission-mode` for interactive stdio runs.
    pub fn claude_interactive_permission_mode(mode: PermissionMode) -> &'static str {
        match mode {
            PermissionMode::Auto => "auto",
            PermissionMode::Turbo => "bypassPermissions",
        }
    }

    /// Write-lock-aware Claude Code `--permission-mode` selection:
    /// - `ReadOnlyLocked` -> `"plan"` (strict read-only + stdio approval callbacks)
    /// - `enforce_cli_sandbox` or non-empty `protected_repo_roots` -> `"auto"` (keeps
    ///   `can_use_tool` callbacks active for cross-directory protection even in Turbo, while
    ///   `decide_tool_permission` auto-allows valid in-worktree ops without prompting)
    /// - Otherwise delegates to [`Self::claude_interactive_permission_mode`].
    pub fn claude_interactive_permission_mode_for_policy(
        mode: PermissionMode,
        write_policy: &WorkspaceWritePolicy,
    ) -> &'static str {
        if write_policy.is_read_only_locked() {
            "plan"
        } else if write_policy.enforce_cli_sandbox || !write_policy.protected_repo_roots.is_empty()
        {
            "auto"
        } else {
            Self::claude_interactive_permission_mode(mode)
        }
    }

    /// Maps `PermissionMode` to Codex `app-server` `(approvalPolicy, sandbox, approvalsReviewer)`.
    pub fn codex_app_server_policy(
        mode: PermissionMode,
    ) -> (&'static str, &'static str, &'static str) {
        match mode {
            PermissionMode::Auto => ("on-request", "workspace-write", "auto-review"),
            PermissionMode::Turbo => ("never", "danger-full-access", "user"),
        }
    }

    /// Write-lock-aware Codex `app-server` `(approvalPolicy, sandbox, approvalsReviewer)` selection:
    /// - `ReadOnlyLocked` -> `("on-request", "read-only", "user")` (OS read-only sandbox)
    /// - `enforce_cli_sandbox` (e.g. unbound General workspace) -> `("on-request", "workspace-write", "auto-review")`
    /// - Isolated `worktree` tasks in `Turbo` retain `("never", "danger-full-access", "user")`
    ///   because Git worktrees must write to `<main_repo>/.git/worktrees/<id>` for `git add`/`commit`
    ///   (which Codex's OS `workspace-write` sandbox blocks); in `Auto` mode `workspace-write` +
    ///   `on-request` callbacks still enforce cross-directory protection via `WorkspaceWritePolicy`.
    pub fn codex_app_server_policy_for_policy(
        mode: PermissionMode,
        write_policy: &WorkspaceWritePolicy,
    ) -> (&'static str, &'static str, &'static str) {
        if write_policy.is_read_only_locked() {
            ("on-request", "read-only", "user")
        } else if write_policy.enforce_cli_sandbox {
            ("on-request", "workspace-write", "auto-review")
        } else {
            Self::codex_app_server_policy(mode)
        }
    }
}

/// Builds transient autonomy-aware execution guidance injected dynamically into the worker
/// runtime preamble at CLI dispatch time (NEVER persisted to `tasks.prompt` or `task_events`
/// per `AGENTS.md §1.3`).
///
/// - `Supervised`: returns `None` (preserves standard interactive behavior).
/// - `Milestone` / `HandsFree`: instructs workers to resolve low-impact, reversible details
///   using repository conventions and record assumptions in their final summary instead of
///   blocking background execution with `ask_question`, while still escalating genuinely
///   irreversible or high-impact architectural decisions.
pub fn build_autonomy_worker_guidance(autonomy: AutonomyLevel, lang: &str) -> Option<String> {
    let locale = normalize_locale(lang);
    match (autonomy, locale) {
        (AutonomyLevel::Supervised, _) => None,
        (AutonomyLevel::Milestone, Locale::ZhCn) => Some(String::from(
            "[后台自治执行约定 · 里程碑模式]\n\
             - 对于可逆、低影响的局部实现细节（命名、代码风格、常规错误处理、测试组织），请直接遵循当前仓库既有约定与最佳实践自行推进，并在最终总结中显式列出关键假设，不要为此调用交互提问打断后台队列。\n\
             - 仅当遇到真正不可逆操作、破坏性变更或存在重大返工风险的架构/产品歧义时，才向用户发起交互确认。",
        )),
        (AutonomyLevel::Milestone, Locale::EnUs) => Some(String::from(
            "[Autonomous Execution Guidance · Milestone Mode]\n\
             - For reversible, low-impact implementation details (naming, style, standard error handling, test structure), follow existing repository conventions and document your assumptions clearly in the final summary instead of interrupting background execution with interactive questions.\n\
             - Reserve interactive questions strictly for genuinely irreversible actions, destructive operations, or high-impact architectural ambiguities.",
        )),
        (AutonomyLevel::HandsFree, Locale::ZhCn) => Some(String::from(
            "[后台自治执行约定 · 全自动收尾模式]\n\
             - 对于可逆、低影响的局部实现细节（命名、代码风格、常规错误处理、测试组织），请直接遵循当前仓库既有约定自行推进，并在最终总结中显式列出关键假设，不要为此调用交互提问打断后台流水线。\n\
             - 完成后请尽量在当前工作区内跑通相关编译/单测并简要汇报验证结果，以便下游验证门禁与自动交付顺利衔接。\n\
             - 仅当遇到真正不可逆操作、破坏性变更或存在重大返工风险的架构/产品歧义时，才向用户发起交互确认。",
        )),
        (AutonomyLevel::HandsFree, Locale::EnUs) => Some(String::from(
            "[Autonomous Execution Guidance · Hands-Free Mode]\n\
             - For reversible, low-impact implementation details (naming, style, standard error handling, test structure), follow existing repository conventions and document your assumptions clearly in the final summary instead of interrupting the background pipeline with interactive questions.\n\
             - Before finishing, run relevant local build/test checks and summarize verifiable evidence concisely so downstream verification and automated delivery gates can proceed cleanly.\n\
             - Reserve interactive questions strictly for genuinely irreversible actions, destructive operations, or high-impact architectural ambiguities.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_permission_mode_ordering_and_parsing() {
        assert!(PermissionMode::Auto < PermissionMode::Turbo);

        assert_eq!(PermissionMode::parse("auto"), PermissionMode::Auto);
        assert_eq!(PermissionMode::parse("turbo"), PermissionMode::Turbo);
        // Legacy values safely downgrade to Auto
        assert_eq!(PermissionMode::parse("accept-edits"), PermissionMode::Auto);
        assert_eq!(PermissionMode::parse("acceptEdits"), PermissionMode::Auto);
        assert_eq!(PermissionMode::parse("plan"), PermissionMode::Auto);
        assert_eq!(PermissionMode::parse("read-only"), PermissionMode::Auto);
        // Unknown / empty / typo values MUST Fail-Closed to Auto and be rejected by try_parse
        for invalid in ["", "  ", "turb0", "yolo", "admin", "danger-full-access", "invalid"] {
            assert_eq!(PermissionMode::parse(invalid), PermissionMode::Auto);
            assert!(PermissionMode::try_parse(invalid).is_err());
        }
        assert_eq!(PermissionMode::try_parse("turbo").unwrap(), PermissionMode::Turbo);
        assert_eq!(PermissionMode::try_parse("auto").unwrap(), PermissionMode::Auto);

        assert!(PermissionMode::Auto.uses_interactive_approval(false));
        assert!(!PermissionMode::Turbo.uses_interactive_approval(false));
        assert!(!PermissionMode::Auto.uses_interactive_approval(true));
    }

    #[test]
    fn test_dispatch_mode_clamps_master_escalation_but_allows_downgrade() {
        let clamped = PermissionPolicy::resolve_dispatch_mode(
            Some("turbo"),
            "auto",
            false,
        );
        assert_eq!(clamped.effective, PermissionMode::Auto);
        assert!(clamped.clamped);
        assert_eq!(clamped.requested, Some(PermissionMode::Turbo));

        let inherited = PermissionPolicy::resolve_dispatch_mode(None, "auto", false);
        assert_eq!(inherited.effective, PermissionMode::Auto);
        assert!(!inherited.clamped);

        let downgrade = PermissionPolicy::resolve_dispatch_mode(Some("auto"), "turbo", false);
        assert_eq!(downgrade.effective, PermissionMode::Auto);
        assert!(!downgrade.clamped);

        let explicit = PermissionPolicy::resolve_dispatch_mode(Some("turbo"), "auto", true);
        assert_eq!(explicit.effective, PermissionMode::Turbo);
        assert!(!explicit.clamped);
    }

    #[test]
    fn test_cli_policy_translations() {
        assert_eq!(PermissionPolicy::agy_acp_mode_id(PermissionMode::Auto), "auto");
        assert_eq!(PermissionPolicy::agy_acp_mode_id(PermissionMode::Turbo), "auto");
        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode(PermissionMode::Auto),
            "auto"
        );
        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode(PermissionMode::Turbo),
            "bypassPermissions"
        );
        assert_eq!(
            PermissionPolicy::codex_app_server_policy(PermissionMode::Auto),
            ("on-request", "workspace-write", "auto-review")
        );
        assert_eq!(
            PermissionPolicy::codex_app_server_policy(PermissionMode::Turbo),
            ("never", "danger-full-access", "user")
        );

        // Write-lock-aware CLI policy overrides even in Turbo mode
        let wt_no_protected = WorkspaceWritePolicy::scoped_to_workdir("/tmp/wt", vec![]);
        let wt_with_protected =
            WorkspaceWritePolicy::scoped_to_workdir("/tmp/wt", vec!["/tmp/repo".into()]);
        let gen_policy = WorkspaceWritePolicy::unbound_workspace("/tmp/ws", vec!["/tmp/repo".into()]);
        let ro_policy = WorkspaceWritePolicy::read_only_locked(
            "/tmp/repo",
            vec!["/tmp/repo".into()],
            "direct read-only lock",
        );

        assert_eq!(
            PermissionPolicy::agy_acp_mode_id_for_policy(PermissionMode::Turbo, &wt_with_protected),
            "auto"
        );
        assert_eq!(
            PermissionPolicy::agy_acp_mode_id_for_policy(PermissionMode::Turbo, &gen_policy),
            "auto"
        );
        assert_eq!(
            PermissionPolicy::agy_acp_mode_id_for_policy(PermissionMode::Turbo, &ro_policy),
            "plan"
        );
        assert!(!PermissionPolicy::agy_acp_uses_sandbox(&wt_with_protected));
        assert!(PermissionPolicy::agy_acp_uses_sandbox(&gen_policy));
        assert!(PermissionPolicy::agy_acp_uses_sandbox(&ro_policy));

        assert!(PermissionPolicy::agy_acp_allows_skip_permissions(
            PermissionMode::Turbo,
            &wt_no_protected
        ));
        assert!(!PermissionPolicy::agy_acp_allows_skip_permissions(
            PermissionMode::Turbo,
            &wt_with_protected
        ));
        assert!(!PermissionPolicy::agy_acp_allows_skip_permissions(
            PermissionMode::Turbo,
            &gen_policy
        ));
        assert!(!PermissionPolicy::agy_acp_allows_skip_permissions(
            PermissionMode::Turbo,
            &ro_policy
        ));

        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode_for_policy(
                PermissionMode::Turbo,
                &wt_no_protected
            ),
            "bypassPermissions"
        );
        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode_for_policy(
                PermissionMode::Turbo,
                &wt_with_protected
            ),
            "auto"
        );
        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode_for_policy(
                PermissionMode::Turbo,
                &gen_policy
            ),
            "auto"
        );
        assert_eq!(
            PermissionPolicy::claude_interactive_permission_mode_for_policy(
                PermissionMode::Turbo,
                &ro_policy
            ),
            "plan"
        );

        assert_eq!(
            PermissionPolicy::codex_app_server_policy_for_policy(
                PermissionMode::Turbo,
                &wt_with_protected
            ),
            ("never", "danger-full-access", "user")
        );
        assert_eq!(
            PermissionPolicy::codex_app_server_policy_for_policy(
                PermissionMode::Auto,
                &wt_with_protected
            ),
            ("on-request", "workspace-write", "auto-review")
        );
        assert_eq!(
            PermissionPolicy::codex_app_server_policy_for_policy(
                PermissionMode::Turbo,
                &gen_policy
            ),
            ("on-request", "workspace-write", "auto-review")
        );
        assert_eq!(
            PermissionPolicy::codex_app_server_policy_for_policy(
                PermissionMode::Turbo,
                &ro_policy
            ),
            ("on-request", "read-only", "user")
        );
    }

    #[test]
    fn test_policy_evaluate_two_tier_auto_and_turbo() {
        let read = ToolDescriptor::normalize("read_file", None, None);
        let board = ToolDescriptor::normalize("mcp__agent-teams-board__team_post", None, None);
        let edit = ToolDescriptor::normalize("edit_file", None, None);
        let shell = ToolDescriptor::normalize("run_command", None, None);
        let ext = ToolDescriptor::normalize("mcp__github__create_issue", None, None);
        let ask = ToolDescriptor::normalize("ask_question", None, None);

        // ReadOnly & InternalSafe auto-allow in both Auto and Turbo
        for mode in [PermissionMode::Auto, PermissionMode::Turbo] {
            assert_eq!(PermissionPolicy::evaluate(mode, &read), PolicyAction::AutoAllow);
            assert_eq!(PermissionPolicy::evaluate(mode, &board), PolicyAction::AutoAllow);
            assert_eq!(PermissionPolicy::evaluate(mode, &ask), PolicyAction::PromptUser);
        }

        // Escalated write / shell / external tools prompt user in Auto, auto-allow in Turbo
        for tool in [&edit, &shell, &ext] {
            assert_eq!(
                PermissionPolicy::evaluate(PermissionMode::Auto, tool),
                PolicyAction::PromptUser
            );
            assert_eq!(
                PermissionPolicy::evaluate(PermissionMode::Turbo, tool),
                PolicyAction::AutoAllow
            );
        }
    }

    #[test]
    fn test_dual_axis_permission_policy_is_strictly_orthogonal_to_autonomy() {
        let modes = [PermissionMode::Auto, PermissionMode::Turbo];
        let autonomies = [
            AutonomyLevel::Supervised,
            AutonomyLevel::Milestone,
            AutonomyLevel::HandsFree,
        ];

        let read_tool = ToolDescriptor::normalize("read_file", None, None);
        let write_tool = ToolDescriptor::normalize("edit_file", None, None);
        let shell_tool = ToolDescriptor::normalize("run_command", None, None);
        let ext_tool = ToolDescriptor::normalize("mcp__github__create_issue", None, None);
        let ask_tool = ToolDescriptor::normalize("ask_question", None, None);
        let board_tool = ToolDescriptor::normalize("mcp__agent-teams-board__team_post", None, None);

        for _autonomy in autonomies {
            for mode in modes {
                assert_eq!(
                    PermissionPolicy::evaluate(mode, &board_tool),
                    PolicyAction::AutoAllow
                );
                assert_eq!(
                    PermissionPolicy::evaluate(mode, &read_tool),
                    PolicyAction::AutoAllow
                );
                assert_eq!(
                    PermissionPolicy::evaluate(mode, &ask_tool),
                    PolicyAction::PromptUser
                );

                let expected_escalated = match mode {
                    PermissionMode::Auto => PolicyAction::PromptUser,
                    PermissionMode::Turbo => PolicyAction::AutoAllow,
                };
                assert_eq!(
                    PermissionPolicy::evaluate(mode, &write_tool),
                    expected_escalated
                );
                assert_eq!(
                    PermissionPolicy::evaluate(mode, &shell_tool),
                    expected_escalated
                );
                assert_eq!(
                    PermissionPolicy::evaluate(mode, &ext_tool),
                    expected_escalated
                );
            }
        }
    }

    #[test]
    fn test_build_autonomy_worker_guidance_by_level_and_locale() {
        assert!(build_autonomy_worker_guidance(AutonomyLevel::Supervised, "zh-CN").is_none());
        assert!(build_autonomy_worker_guidance(AutonomyLevel::Supervised, "en-US").is_none());

        let m_zh = build_autonomy_worker_guidance(AutonomyLevel::Milestone, "zh-CN")
            .expect("milestone zh guidance");
        assert!(m_zh.contains("里程碑模式"));
        assert!(m_zh.contains("不可逆"));

        let m_en = build_autonomy_worker_guidance(AutonomyLevel::Milestone, "en-US")
            .expect("milestone en guidance");
        assert!(m_en.contains("Milestone Mode"));
        assert!(m_en.contains("repository conventions"));
        assert!(m_en.contains("irreversible"));

        let h_zh = build_autonomy_worker_guidance(AutonomyLevel::HandsFree, "zh-CN")
            .expect("hands-free zh guidance");
        assert!(h_zh.contains("全自动收尾模式"));
        assert!(h_zh.contains("验证"));

        let h_en = build_autonomy_worker_guidance(AutonomyLevel::HandsFree, "en-US")
            .expect("hands-free en guidance");
        assert!(h_en.contains("Hands-Free Mode"));
        assert!(h_en.contains("verifiable evidence"));
    }
}
