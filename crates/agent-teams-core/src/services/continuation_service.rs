//! Bounded Multi-Stage Autonomous Continuation & Post-Task Governance Engine.
//!
//! Implements the pure Rust decision layer for:
//! - Deterministic post-task transitions (`decide_post_task_action` -> `PostTaskDirective`):
//!   verification gate trigger, bounded verification-failure self-heal retries,
//!   `HandsFree` auto-delivery vs `Milestone` delivery gate, and `Supervised` passive reporting.
//! - Bounded Master callback continuation (`MasterContinuationEngine` + `decide_callback_mode`
//!   + `build_callback_prompt`): per-session hop accounting with a hard circuit breaker at
//!   `max_auto_orchestrator_hops` and dynamic transient prompt assembly (NEVER persisted to DB
//!   per `AGENTS.md §1.3`).
//! - Dual-axis elevation policy (`should_skip_research_to_worktree_elevation`): strictly requires
//!   `HandsFree` + (`Auto` | `Turbo`) + isolated worktree + explicit end-to-end user intent;
//!   in-place edits on the main branch NEVER skip confirmation.

use crate::i18n::{normalize_locale, Locale};
use crate::models::{
    clamp_auto_orchestrator_hops, clamp_auto_verify_retries, AppSettings, AutonomyLevel,
    DeliveryPolicy, Project,
};
use crate::worker::permission::PermissionMode;
use std::collections::HashMap;
use std::sync::RwLock;

const GLOBAL_SESSION_KEY: &str = "__global__";

fn normalize_session_key(session_id: &str) -> &str {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        GLOBAL_SESSION_KEY
    } else {
        trimmed
    }
}

/// Snapshot of a fresh `VerificationReceipt` bound to the task's current working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostTaskReceiptSnapshot {
    pub receipt_id: String,
    pub passed: bool,
    pub output_tail: String,
}

/// Pure input context for deterministic post-task autonomy routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostTaskContext {
    pub autonomy: AutonomyLevel,
    pub delivery_policy: DeliveryPolicy,
    /// True when a writable task produced code changes (`diff_files_count > 0` or dirty worktree).
    pub has_code_changes: bool,
    /// True when the project defines a non-empty deterministic `verify_command`.
    pub has_verify_command: bool,
    /// True when the task terminated in `error` or `stopped` state.
    pub task_failed_or_stopped: bool,
    /// Fresh verification receipt matching the current worktree tree hash, if already evaluated.
    pub fresh_receipt: Option<PostTaskReceiptSnapshot>,
    /// Number of automatic verification-fix retries already consumed for this task.
    pub verify_retries_used: u8,
    /// Configured retry ceiling (`AppSettings::max_auto_verify_retries`, clamped to `0..=5`).
    pub max_auto_verify_retries: u8,
}

/// Deterministic directive emitted after a writable task or team settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostTaskDirective {
    /// Code changed + `verify_command` configured + `autonomy >= Milestone` with no fresh receipt.
    RunVerification,
    /// Fresh failed receipt and `verify_retries_used < max_auto_verify_retries`.
    RetryVerificationFailure {
        attempt: u8,
        max_retries: u8,
        failure_tail: String,
    },
    /// Fresh failed receipt and retry budget is exhausted; escalate to user.
    PauseVerificationExhausted { failure_tail: String },
    /// Fresh passed receipt + `autonomy == HandsFree` + deliverable policy (`!= KeepWorktreeForReview`).
    AutoDeliverByPolicy,
    /// Fresh passed receipt + `autonomy == Milestone` (or safe fallback when no `verify_command`
    /// is configured or policy is `KeepWorktreeForReview`).
    AwaitMilestoneDeliveryGate { receipt_id: Option<String> },
    /// `autonomy == Supervised`, or no code changes / terminal error/stop no-op.
    PassiveReport,
}

/// Explicit reason why a system callback stays in passive summary mode (no tool calls).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassiveCallbackReason {
    SupervisedMode,
    GoalCompleted,
    NoPendingContinuation,
    HumanInterventionRequired,
    HopBudgetExhausted { hops_used: u8, max_hops: u8 },
}

/// Pure input context for deciding whether a Master system callback may autonomously continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackContinuationContext {
    pub autonomy: AutonomyLevel,
    /// True when the overall goal / workflow has already completed or terminated.
    pub is_terminal_goal: bool,
    /// True when there is an active multi-stage intent or active workflow awaiting next stage.
    pub has_multi_stage_intent: bool,
    /// True when the callback indicates a user decision / pause / error gate that requires human input.
    pub requires_human_intervention: bool,
    /// Number of autonomous orchestrator hops already consumed since the last user turn.
    pub hops_used: u8,
    /// Configured hop ceiling (`AppSettings::max_auto_orchestrator_hops`, clamped to `1..=12`).
    pub max_hops: u8,
}

/// Directive governing how `run_system_callback_loop` prompts Master on background events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackDirective {
    /// Keep concise summary prompt with no tool calls (notes hop fuse when exhausted).
    PassiveSummaryOnly { reason: PassiveCallbackReason },
    /// Authorize Master to invoke orchestration tools for bounded hop `hop_number / max_hops`.
    AutonomousContinue { hop_number: u8, max_hops: u8 },
}

impl CallbackDirective {
    pub fn is_autonomous(&self) -> bool {
        matches!(self, Self::AutonomousContinue { .. })
    }

    pub fn is_hop_budget_exhausted(&self) -> bool {
        matches!(
            self,
            Self::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HopBudgetExhausted { .. }
            }
        )
    }
}

/// First-class bounded continuation state engine tracking per-session orchestrator hop budgets.
#[derive(Debug, Default)]
pub struct MasterContinuationEngine {
    hops_by_session: RwLock<HashMap<String, u8>>,
}

impl MasterContinuationEngine {
    pub fn new() -> Self {
        Self {
            hops_by_session: RwLock::new(HashMap::new()),
        }
    }

    /// Resets the autonomous hop counter for `session_id` (invoked on every new user turn).
    pub fn reset_hops(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        let mut map = self
            .hops_by_session
            .write()
            .unwrap_or_else(|e| e.into_inner());
        map.remove(key);
    }

    /// Returns the number of autonomous hops consumed so far for `session_id`.
    pub fn hops_used(&self, session_id: &str) -> u8 {
        let key = normalize_session_key(session_id);
        let map = self
            .hops_by_session
            .read()
            .unwrap_or_else(|e| e.into_inner());
        map.get(key).copied().unwrap_or(0)
    }

    /// Atomically attempts to consume one autonomous continuation hop against `max_hops`.
    ///
    /// - Returns `Ok(new_hop_number)` (1-indexed) when `current < max_hops`.
    /// - Returns `Err(current)` without incrementing when the circuit breaker is reached.
    pub fn try_consume_hop(&self, session_id: &str, max_hops: u8) -> Result<u8, u8> {
        let key = normalize_session_key(session_id);
        let mut map = self
            .hops_by_session
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let current = map.get(key).copied().unwrap_or(0);
        if current >= max_hops {
            return Err(current);
        }
        let next = current.saturating_add(1);
        map.insert(key.to_string(), next);
        Ok(next)
    }

    /// Atomically evaluates callback continuation policy using the engine's tracked hop count
    /// and consumes one hop if (and only if) autonomous continuation is authorized.
    pub fn evaluate_and_consume_callback(
        &self,
        session_id: &str,
        mut ctx: CallbackContinuationContext,
    ) -> CallbackDirective {
        let effective_max = clamp_auto_orchestrator_hops(ctx.max_hops);
        ctx.max_hops = effective_max;
        ctx.hops_used = self.hops_used(session_id);

        match decide_callback_mode(&ctx) {
            CallbackDirective::PassiveSummaryOnly { reason } => {
                CallbackDirective::PassiveSummaryOnly { reason }
            }
            CallbackDirective::AutonomousContinue { max_hops, .. } => {
                match self.try_consume_hop(session_id, max_hops) {
                    Ok(hop_number) => CallbackDirective::AutonomousContinue {
                        hop_number,
                        max_hops,
                    },
                    Err(hops_used) => CallbackDirective::PassiveSummaryOnly {
                        reason: PassiveCallbackReason::HopBudgetExhausted {
                            hops_used,
                            max_hops,
                        },
                    },
                }
            }
        }
    }
}

/// Resolves the effective `AutonomyLevel` for an operation:
/// `project.autonomy_override` takes precedence over `settings.default_autonomy_level`.
pub fn effective_autonomy_level(
    settings: &AppSettings,
    project: Option<&Project>,
) -> AutonomyLevel {
    project
        .and_then(|p| p.autonomy_override)
        .unwrap_or(settings.default_autonomy_level)
}

/// Pure decision function for deterministic post-task autonomy actions.
///
/// Security & safety invariants:
/// - `Supervised` ALWAYS degrades to `PassiveReport`.
/// - `AutoDeliverByPolicy` is ONLY emitted when `autonomy == HandsFree`, a fresh `passed == true`
///   `VerificationReceipt` exists, AND `delivery_policy != KeepWorktreeForReview`.
/// - Missing `verify_command` NEVER yields `AutoDeliverByPolicy` (safely gates at
///   `AwaitMilestoneDeliveryGate { receipt_id: None }`).
/// - Verification retries are strictly bounded by `clamp_auto_verify_retries(max_auto_verify_retries)`.
pub fn decide_post_task_action(ctx: &PostTaskContext) -> PostTaskDirective {
    if ctx.autonomy == AutonomyLevel::Supervised
        || ctx.task_failed_or_stopped
        || !ctx.has_code_changes
    {
        return PostTaskDirective::PassiveReport;
    }

    if let Some(receipt) = ctx.fresh_receipt.as_ref() {
        if !receipt.passed {
            let max_retries = clamp_auto_verify_retries(ctx.max_auto_verify_retries);
            if ctx.verify_retries_used < max_retries {
                return PostTaskDirective::RetryVerificationFailure {
                    attempt: ctx.verify_retries_used.saturating_add(1),
                    max_retries,
                    failure_tail: receipt.output_tail.clone(),
                };
            }
            return PostTaskDirective::PauseVerificationExhausted {
                failure_tail: receipt.output_tail.clone(),
            };
        }

        if ctx.autonomy == AutonomyLevel::HandsFree
            && ctx.delivery_policy != DeliveryPolicy::KeepWorktreeForReview
        {
            return PostTaskDirective::AutoDeliverByPolicy;
        }

        return PostTaskDirective::AwaitMilestoneDeliveryGate {
            receipt_id: Some(receipt.receipt_id.clone()),
        };
    }

    if ctx.has_verify_command {
        PostTaskDirective::RunVerification
    } else {
        // Without a deterministic `verify_command`, never auto-deliver even in `HandsFree`.
        PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id: None }
    }
}

/// Pure decision function for Master system-callback mode.
pub fn decide_callback_mode(ctx: &CallbackContinuationContext) -> CallbackDirective {
    if ctx.autonomy == AutonomyLevel::Supervised {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::SupervisedMode,
        };
    }
    if ctx.requires_human_intervention {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::HumanInterventionRequired,
        };
    }
    if ctx.is_terminal_goal {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::GoalCompleted,
        };
    }
    if !ctx.has_multi_stage_intent {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::NoPendingContinuation,
        };
    }

    let max_hops = clamp_auto_orchestrator_hops(ctx.max_hops);
    if ctx.hops_used >= max_hops {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::HopBudgetExhausted {
                hops_used: ctx.hops_used,
                max_hops,
            },
        };
    }

    CallbackDirective::AutonomousContinue {
        hop_number: ctx.hops_used.saturating_add(1),
        max_hops,
    }
}

/// Dynamically builds the transient Master callback prompt for `run_system_callback_loop`.
///
/// Architectural invariant (`AGENTS.md §1.3`):
/// The returned string is a transient runtime instruction sent only to the Master CLI turn
/// and MUST NEVER be persisted to `master_messages`, `task_events`, or `team_messages`.
pub fn build_callback_prompt(
    directive: &CallbackDirective,
    events_summary: &str,
    active_workflow_summary: Option<&str>,
    lang: &str,
) -> String {
    let locale = normalize_locale(lang);
    let workflow_block = active_workflow_summary
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|summary| match locale {
            Locale::ZhCn => format!("[当前活跃工作流状态]\n{}\n\n", summary),
            Locale::EnUs => format!("[Active Workflow Context]\n{}\n\n", summary),
        })
        .unwrap_or_default();

    let header = match (directive, locale) {
        (
            CallbackDirective::PassiveSummaryOnly {
                reason:
                    PassiveCallbackReason::HopBudgetExhausted {
                        hops_used,
                        max_hops,
                    },
            },
            Locale::ZhCn,
        ) => format!(
            "[系统事件自动回调 · 已达自动续推熔断上限 ({}/{}) — 请直接向用户做极简汇报（无需调用任何工具）：用 2~3 句说清当前阶段成果、已自动暂停后续推进的原因及建议下一步（不要贴冗长日志墙，严禁附带 <ui_cards>，严禁暴露内部工具名或 JSON 字段名）；末尾附 <next_actions>[...]</next_actions> 给出 2~3 个一键下一步动作]\n\n",
            hops_used, max_hops
        ),
        (
            CallbackDirective::PassiveSummaryOnly {
                reason:
                    PassiveCallbackReason::HopBudgetExhausted {
                        hops_used,
                        max_hops,
                    },
            },
            Locale::EnUs,
        ) => format!(
            "[System Event Callback · Autonomous hop circuit breaker reached ({}/{}) — Report concisely to the user (no tool calls): in 2–3 sentences summarize progress so far, note that autonomous advancement paused at the hop limit, and recommend next steps (no log walls, no <ui_cards>, never expose internal MCP tool or JSON field names); append <next_actions>[...]</next_actions> with 2–3 one-click follow-up actions]\n\n",
            hops_used, max_hops
        ),
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::ZhCn) => String::from(
            "[系统事件自动回调 — 请直接向用户做极简汇报（无需调用任何工具）：用 2~3 句说清结果或报错原因及建议下一步（不要贴冗长日志墙，严禁附带 <ui_cards>，严禁暴露内部工具名或 JSON 字段名）；末尾附 <next_actions>[...]</next_actions> 给出 2~3 个一键下一步动作]\n\n",
        ),
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::EnUs) => String::from(
            "[System Event Callback — Report concisely to the user (no tool calls): in 2–3 sentences explain the outcome or failure cause and suggested next step (no log walls, no <ui_cards>, never expose internal MCP tool or JSON field names); append <next_actions>[...]</next_actions> with 2–3 one-click follow-up actions]\n\n",
        ),
        (
            CallbackDirective::AutonomousContinue {
                hop_number,
                max_hops,
            },
            Locale::ZhCn,
        ) => format!(
            "[系统事件自动回调 · 自主续推已授权（第 {}/{} 跳）— 根据刚完成的阶段结果与活跃工作流判断是否需要立即推进下一阶段：\n\
             - 若多阶段目标仍有明确的下一环节（如调研后派发修复/实现、组建写审小队、或推进工作流），请直接调用编排工具推进，并用 1~2 句自然语言简报已衔接的下一步（禁附 <ui_cards>）；\n\
             - 若目标已完成、遇到需要用户拍板的真实歧义或不可逆风险，请勿强行派发，直接用 2~3 句总结并附 <next_actions>[...]</next_actions>；\n\
             - 严禁向用户暴露内部工具名或 JSON 字段名，也禁止尝试修改控制面权限或自治配置。]\n\n",
            hop_number, max_hops
        ),
        (
            CallbackDirective::AutonomousContinue {
                hop_number,
                max_hops,
            },
            Locale::EnUs,
        ) => format!(
            "[System Event Callback · Autonomous continuation authorized (hop {}/{}) — Inspect the completed stage and active workflow context to decide the next move:\n\
             - If the multi-stage goal clearly requires another stage (e.g., dispatch implementation/fix after research, start a coder-reviewer team, or advance the workflow), invoke the needed orchestration tools now and report the handoff in 1–2 natural sentences (no <ui_cards>);\n\
             - If the goal is already complete, blocked on genuine ambiguity, or reaches an irreversible decision, do not force extra dispatches—summarize concisely in 2–3 sentences with <next_actions>[...]</next_actions>;\n\
             - Never expose internal MCP tool or JSON field names to the user, and never attempt to modify control-plane permissions or autonomy settings.]\n\n",
            hop_number, max_hops
        ),
    };

    format!("{}{}{}", header, workflow_block, events_summary.trim())
}

/// Determines whether a research-to-fix handoff may skip the interactive `request_task_elevation`
/// confirmation card and proceed directly into an isolated worktree.
///
/// Strict security invariant (all 4 conditions MUST hold):
/// 1. `autonomy == AutonomyLevel::HandsFree`
/// 2. `permission_mode` is `Auto` or `Turbo`
/// 3. `target_is_isolated_worktree == true` (in-place edits on the main branch ALWAYS return `false`)
/// 4. `user_requested_end_to_end == true`
pub fn should_skip_research_to_worktree_elevation(
    autonomy: AutonomyLevel,
    permission_mode: PermissionMode,
    target_is_isolated_worktree: bool,
    user_requested_end_to_end: bool,
) -> bool {
    autonomy == AutonomyLevel::HandsFree
        && matches!(permission_mode, PermissionMode::Auto | PermissionMode::Turbo)
        && target_is_isolated_worktree
        && user_requested_end_to_end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_project(autonomy_override: Option<AutonomyLevel>) -> Project {
        Project {
            id: "proj-1".to_string(),
            name: "baton".to_string(),
            path: "/tmp/baton".to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: Some("cargo test".to_string()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override,
            created_at: 1,
        }
    }

    #[test]
    fn test_effective_autonomy_level_respects_project_override() {
        let mut settings = AppSettings::default();
        settings.default_autonomy_level = AutonomyLevel::Milestone;

        assert_eq!(
            effective_autonomy_level(&settings, None),
            AutonomyLevel::Milestone
        );

        let proj_inherit = sample_project(None);
        assert_eq!(
            effective_autonomy_level(&settings, Some(&proj_inherit)),
            AutonomyLevel::Milestone
        );

        let proj_hands_free = sample_project(Some(AutonomyLevel::HandsFree));
        assert_eq!(
            effective_autonomy_level(&settings, Some(&proj_hands_free)),
            AutonomyLevel::HandsFree
        );

        let proj_supervised = sample_project(Some(AutonomyLevel::Supervised));
        assert_eq!(
            effective_autonomy_level(&settings, Some(&proj_supervised)),
            AutonomyLevel::Supervised
        );
    }

    #[test]
    fn test_post_task_directive_covers_verify_retry_pause_deliver_gate_and_passive() {
        // 1. Supervised always passive even with code changes & verify command
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::Supervised,
                delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                has_code_changes: true,
                has_verify_command: true,
                task_failed_or_stopped: false,
                fresh_receipt: None,
                verify_retries_used: 0,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::PassiveReport
        );

        // 2. No code changes or failed/stopped task -> PassiveReport
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::HandsFree,
                delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                has_code_changes: false,
                has_verify_command: true,
                task_failed_or_stopped: false,
                fresh_receipt: None,
                verify_retries_used: 0,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::PassiveReport
        );
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::Milestone,
                delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                has_code_changes: true,
                has_verify_command: true,
                task_failed_or_stopped: true,
                fresh_receipt: None,
                verify_retries_used: 0,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::PassiveReport
        );

        // 3. Milestone / HandsFree + code changed + verify_command + no receipt -> RunVerification
        for level in [AutonomyLevel::Milestone, AutonomyLevel::HandsFree] {
            assert_eq!(
                decide_post_task_action(&PostTaskContext {
                    autonomy: level,
                    delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                    has_code_changes: true,
                    has_verify_command: true,
                    task_failed_or_stopped: false,
                    fresh_receipt: None,
                    verify_retries_used: 0,
                    max_auto_verify_retries: 2,
                }),
                PostTaskDirective::RunVerification
            );
        }

        // 4. Failed receipt within retry budget -> RetryVerificationFailure
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::Milestone,
                delivery_policy: DeliveryPolicy::CreateDraftPr,
                has_code_changes: true,
                has_verify_command: true,
                task_failed_or_stopped: false,
                fresh_receipt: Some(PostTaskReceiptSnapshot {
                    receipt_id: "rcpt-fail-1".to_string(),
                    passed: false,
                    output_tail: "test_foo FAILED".to_string(),
                }),
                verify_retries_used: 1,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::RetryVerificationFailure {
                attempt: 2,
                max_retries: 2,
                failure_tail: "test_foo FAILED".to_string(),
            }
        );

        // 5. Failed receipt when retry budget exhausted -> PauseVerificationExhausted
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::HandsFree,
                delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                has_code_changes: true,
                has_verify_command: true,
                task_failed_or_stopped: false,
                fresh_receipt: Some(PostTaskReceiptSnapshot {
                    receipt_id: "rcpt-fail-2".to_string(),
                    passed: false,
                    output_tail: "still failing".to_string(),
                }),
                verify_retries_used: 2,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::PauseVerificationExhausted {
                failure_tail: "still failing".to_string(),
            }
        );

        // 6. Fresh passed receipt + HandsFree + deliverable policy -> AutoDeliverByPolicy
        for policy in [
            DeliveryPolicy::CreateDraftPr,
            DeliveryPolicy::CreateReadyPr,
            DeliveryPolicy::LocalMergeAndCleanup,
        ] {
            assert_eq!(
                decide_post_task_action(&PostTaskContext {
                    autonomy: AutonomyLevel::HandsFree,
                    delivery_policy: policy,
                    has_code_changes: true,
                    has_verify_command: true,
                    task_failed_or_stopped: false,
                    fresh_receipt: Some(PostTaskReceiptSnapshot {
                        receipt_id: "rcpt-pass".to_string(),
                        passed: true,
                        output_tail: String::new(),
                    }),
                    verify_retries_used: 0,
                    max_auto_verify_retries: 2,
                }),
                PostTaskDirective::AutoDeliverByPolicy
            );
        }

        // 7. Fresh passed receipt + HandsFree + KeepWorktreeForReview -> AwaitMilestoneDeliveryGate
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::HandsFree,
                delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
                has_code_changes: true,
                has_verify_command: true,
                task_failed_or_stopped: false,
                fresh_receipt: Some(PostTaskReceiptSnapshot {
                    receipt_id: "rcpt-pass".to_string(),
                    passed: true,
                    output_tail: String::new(),
                }),
                verify_retries_used: 0,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::AwaitMilestoneDeliveryGate {
                receipt_id: Some("rcpt-pass".to_string()),
            }
        );

        // 8. Fresh passed receipt + Milestone -> AwaitMilestoneDeliveryGate
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::Milestone,
                delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                has_code_changes: true,
                has_verify_command: true,
                task_failed_or_stopped: false,
                fresh_receipt: Some(PostTaskReceiptSnapshot {
                    receipt_id: "rcpt-ok-2".to_string(),
                    passed: true,
                    output_tail: String::new(),
                }),
                verify_retries_used: 0,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::AwaitMilestoneDeliveryGate {
                receipt_id: Some("rcpt-ok-2".to_string()),
            }
        );

        // 9. Missing verify_command NEVER auto-delivers, even in HandsFree + LocalMergeAndCleanup
        assert_eq!(
            decide_post_task_action(&PostTaskContext {
                autonomy: AutonomyLevel::HandsFree,
                delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
                has_code_changes: true,
                has_verify_command: false,
                task_failed_or_stopped: false,
                fresh_receipt: None,
                verify_retries_used: 0,
                max_auto_verify_retries: 2,
            }),
            PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id: None }
        );
    }

    #[test]
    fn test_continuation_engine_hop_tracking_circuit_breaker_and_reset() {
        let engine = MasterContinuationEngine::new();
        assert_eq!(engine.hops_used("sess-a"), 0);
        assert_eq!(engine.hops_used(""), 0);

        // Consume up to max_hops = 3
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(1));
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(2));
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(3));
        // Circuit breaker trips at 3
        assert_eq!(engine.try_consume_hop("sess-a", 3), Err(3));
        assert_eq!(engine.hops_used("sess-a"), 3);

        // Separate session has independent hop budget
        assert_eq!(engine.hops_used("sess-b"), 0);
        assert_eq!(engine.try_consume_hop("sess-b", 2), Ok(1));

        // New user turn resets session hop count
        engine.reset_hops("sess-a");
        assert_eq!(engine.hops_used("sess-a"), 0);
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(1));

        // Blank session ID normalizes cleanly to global bucket
        assert_eq!(engine.try_consume_hop("   ", 1), Ok(1));
        assert_eq!(engine.try_consume_hop("", 1), Err(1));
        engine.reset_hops("");
        assert_eq!(engine.hops_used("  "), 0);
    }

    #[test]
    fn test_callback_directive_and_prompt_generation_zh_and_en() {
        let engine = MasterContinuationEngine::new();
        let base_ctx = CallbackContinuationContext {
            autonomy: AutonomyLevel::Milestone,
            is_terminal_goal: false,
            has_multi_stage_intent: true,
            requires_human_intervention: false,
            hops_used: 0,
            max_hops: 2,
        };

        // Hop 1 authorized
        let d1 = engine.evaluate_and_consume_callback("s1", base_ctx.clone());
        assert_eq!(
            d1,
            CallbackDirective::AutonomousContinue {
                hop_number: 1,
                max_hops: 2
            }
        );
        assert!(d1.is_autonomous());
        assert!(!d1.is_hop_budget_exhausted());

        let zh_continue = build_callback_prompt(
            &d1,
            "1. [baton] 调研完成",
            Some("Workflow: fix-bug (step 1/3 done)"),
            "zh-CN",
        );
        assert!(zh_continue.contains("第 1/2 跳"));
        assert!(zh_continue.contains("Workflow: fix-bug"));
        assert!(zh_continue.contains("调研完成"));
        assert!(!zh_continue.contains("无需调用任何工具"));

        let en_continue = build_callback_prompt(&d1, "1. [baton] Research done", None, "en-US");
        assert!(en_continue.contains("hop 1/2"));
        assert!(en_continue.contains("orchestration tools"));

        // Hop 2 authorized
        let d2 = engine.evaluate_and_consume_callback("s1", base_ctx.clone());
        assert_eq!(
            d2,
            CallbackDirective::AutonomousContinue {
                hop_number: 2,
                max_hops: 2
            }
        );

        // Hop 3 trips circuit breaker -> PassiveSummaryOnly(HopBudgetExhausted)
        let d3 = engine.evaluate_and_consume_callback("s1", base_ctx.clone());
        assert_eq!(
            d3,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HopBudgetExhausted {
                    hops_used: 2,
                    max_hops: 2
                }
            }
        );
        assert!(!d3.is_autonomous());
        assert!(d3.is_hop_budget_exhausted());

        let zh_fuse = build_callback_prompt(&d3, "1. [baton] 修复完成", None, "zh-CN");
        assert!(zh_fuse.contains("2/2"));
        assert!(zh_fuse.contains("无需调用任何工具"));

        let en_fuse = build_callback_prompt(&d3, "1. [baton] Fix done", None, "en-US");
        assert!(en_fuse.contains("2/2"));
        assert!(en_fuse.contains("no tool calls"));

        // Supervised mode NEVER consumes a hop
        engine.reset_hops("s1");
        let sup = engine.evaluate_and_consume_callback(
            "s1",
            CallbackContinuationContext {
                autonomy: AutonomyLevel::Supervised,
                ..base_ctx.clone()
            },
        );
        assert_eq!(
            sup,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::SupervisedMode
            }
        );
        assert_eq!(engine.hops_used("s1"), 0);

        // Terminal goal or human intervention NEVER consumes a hop
        let terminal = engine.evaluate_and_consume_callback(
            "s1",
            CallbackContinuationContext {
                is_terminal_goal: true,
                ..base_ctx.clone()
            },
        );
        assert_eq!(
            terminal,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::GoalCompleted
            }
        );
        assert_eq!(engine.hops_used("s1"), 0);

        let human = engine.evaluate_and_consume_callback(
            "s1",
            CallbackContinuationContext {
                requires_human_intervention: true,
                ..base_ctx
            },
        );
        assert_eq!(
            human,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HumanInterventionRequired
            }
        );
        assert_eq!(engine.hops_used("s1"), 0);
    }

    #[test]
    fn test_dual_axis_elevation_matrix_exhaustive() {
        let autonomies = [
            AutonomyLevel::Supervised,
            AutonomyLevel::Milestone,
            AutonomyLevel::HandsFree,
        ];
        let modes = [
            PermissionMode::Plan,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Turbo,
        ];

        for autonomy in autonomies {
            for mode in modes {
                for isolated in [false, true] {
                    for end_to_end in [false, true] {
                        let actual = should_skip_research_to_worktree_elevation(
                            autonomy, mode, isolated, end_to_end,
                        );
                        let expected = autonomy == AutonomyLevel::HandsFree
                            && matches!(mode, PermissionMode::Auto | PermissionMode::Turbo)
                            && isolated
                            && end_to_end;
                        assert_eq!(
                            actual, expected,
                            "mismatch for autonomy={:?}, mode={:?}, isolated={}, end_to_end={}",
                            autonomy, mode, isolated, end_to_end
                        );
                        // In-place main branch edits MUST ALWAYS require explicit confirmation
                        if !isolated {
                            assert!(!actual);
                        }
                    }
                }
            }
        }
    }
}
