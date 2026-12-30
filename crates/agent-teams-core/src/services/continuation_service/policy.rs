//! Pure post-task autonomy policy and Master callback mode decision functions.

use crate::models::{
    clamp_auto_orchestrator_hops, clamp_auto_verify_retries, AppSettings, AutonomyLevel, CiStatus,
    DeliveryPolicy, Project, TaskStatus,
};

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
    PausedByUser,
    AutoPromotedDownstream,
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
    /// True when there is an active multi-stage intent (explicit `continuation_goal`,
    /// active `WorkflowRun` awaiting next stage, or `HandsFree` session-dispatched completion).
    pub has_multi_stage_intent: bool,
    /// True when the callback indicates a user decision / pause / error gate that requires human input.
    pub requires_human_intervention: bool,
    /// True when the user explicitly cancelled Master in this session (stays paused until next user turn).
    pub paused_by_user: bool,
    /// True when a DAG downstream task was already auto-promoted to running for this completion.
    pub has_auto_promoted_downstream: bool,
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
    /// Authorize Master to invoke orchestration tools for bounded hop `hop_number / max_hops`
    /// under the resolved `autonomy` policy (`Milestone` vs `HandsFree`).
    AutonomousContinue {
        hop_number: u8,
        max_hops: u8,
        autonomy: AutonomyLevel,
    },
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

/// Conservatively aggregates the effective `AutonomyLevel` across all projects represented in
/// a coalesced callback batch (`Supervised < Milestone < HandsFree`), guaranteeing a `HandsFree`
/// project can NEVER escalate a `Supervised` project in the same batch.
pub fn effective_batch_autonomy_level(
    settings: &AppSettings,
    projects: &[Project],
) -> AutonomyLevel {
    projects
        .iter()
        .map(|p| effective_autonomy_level(settings, Some(p)))
        .min()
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
    if ctx.paused_by_user {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::PausedByUser,
        };
    }
    if ctx.requires_human_intervention {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::HumanInterventionRequired,
        };
    }
    if ctx.has_auto_promoted_downstream {
        return CallbackDirective::PassiveSummaryOnly {
            reason: PassiveCallbackReason::AutoPromotedDownstream,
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
        autonomy: ctx.autonomy,
    }
}

/// Structured Fail-Closed reason why automatic CI self-healing is blocked while read-only CI
/// status remains visible in `task_ci_states` and the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CiSelfHealBlockReason {
    NotFailing,
    NonWorktree,
    SharedWorktree,
    WorktreeDirty,
    TaskNotDone,
    TeamNotResumable,
    HeadShaMismatch,
    SupervisedMode,
    AlreadyHealedForSha,
    RetryBudgetExhausted,
    LogFetchDegraded,
    DispatchFailed,
}

impl CiSelfHealBlockReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotFailing => "not_failing",
            Self::NonWorktree => "non_worktree",
            Self::SharedWorktree => "shared_worktree",
            Self::WorktreeDirty => "worktree_dirty",
            Self::TaskNotDone => "task_not_done",
            Self::TeamNotResumable => "team_not_resumable",
            Self::HeadShaMismatch => "head_sha_mismatch",
            Self::SupervisedMode => "supervised_mode",
            Self::AlreadyHealedForSha => "already_healed_for_sha",
            Self::RetryBudgetExhausted => "retry_budget_exhausted",
            Self::LogFetchDegraded => "log_fetch_degraded",
            Self::DispatchFailed => "dispatch_failed",
        }
    }
}

/// Pure input context for deterministic bounded CI failure self-healing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiFailureContext {
    pub autonomy: AutonomyLevel,
    pub ci_status: CiStatus,
    pub task_status: Option<TaskStatus>,
    /// True when the task has no team or its team is `Active` / `Completed` (blocks `Paused` / `Disbanded`).
    pub team_allows_self_heal: bool,
    /// True only for an isolated `ISOLATION_WORKTREE` task whose directory exists on disk.
    pub is_isolated_worktree: bool,
    /// True when the local worktree has uncommitted or untracked changes.
    pub is_worktree_dirty: bool,
    /// True when any peer task shares this worktree (team reviewer, `ISOLATION_SHARED`, or `inherit_workdir_from`).
    pub is_shared_worktree: bool,
    /// True only when remote PR `headRefOid` matches the local worktree `HEAD` SHA.
    pub head_sha_matches_local: bool,
    /// True when this exact failing `head_sha` already triggered a CI self-heal attempt.
    pub already_healed_for_sha: bool,
    /// Automatic verification / CI self-heal retries already consumed for this task.
    pub verify_retries_used: u8,
    /// Configured retry ceiling (`AppSettings::max_auto_verify_retries`, clamped to `0..=5`).
    pub max_auto_verify_retries: u8,
    pub failure_summary: String,
}

/// Deterministic decision for an open PR with failing remote CI checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiFailureDirective {
    TriggerSelfHeal {
        attempt: u8,
        max_retries: u8,
        failure_summary: String,
    },
    BlockReadOnly {
        reason: CiSelfHealBlockReason,
        escalate_to_user: bool,
    },
}

/// Pure Fail-Closed decision function for remote PR CI failure self-healing.
///
/// Safety invariants:
/// - Non-worktree, shared worktree, and dirty worktree tasks NEVER auto-heal (read-only sensing only).
/// - Only settled `TaskStatus::Done` tasks whose local `HEAD` matches remote PR `headRefOid` may auto-heal.
/// - `Supervised` mode NEVER auto-heals.
/// - Each failing `head_sha` triggers at most one auto-heal attempt, and total retries are strictly
///   bounded by `clamp_auto_verify_retries(max_auto_verify_retries)`.
pub fn decide_ci_failure_action(ctx: &CiFailureContext) -> CiFailureDirective {
    if ctx.ci_status != CiStatus::Failing {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::NotFailing,
            escalate_to_user: false,
        };
    }
    if !ctx.is_isolated_worktree {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::NonWorktree,
            escalate_to_user: false,
        };
    }
    if ctx.is_shared_worktree {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::SharedWorktree,
            escalate_to_user: false,
        };
    }
    if ctx.is_worktree_dirty {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::WorktreeDirty,
            escalate_to_user: false,
        };
    }
    if ctx.task_status != Some(TaskStatus::Done) {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::TaskNotDone,
            escalate_to_user: false,
        };
    }
    if !ctx.team_allows_self_heal {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::TeamNotResumable,
            escalate_to_user: false,
        };
    }
    if !ctx.head_sha_matches_local {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::HeadShaMismatch,
            escalate_to_user: false,
        };
    }
    if ctx.autonomy == AutonomyLevel::Supervised {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::SupervisedMode,
            escalate_to_user: false,
        };
    }
    if ctx.already_healed_for_sha {
        return CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::AlreadyHealedForSha,
            escalate_to_user: false,
        };
    }

    let max_retries = clamp_auto_verify_retries(ctx.max_auto_verify_retries);
    if ctx.verify_retries_used < max_retries {
        CiFailureDirective::TriggerSelfHeal {
            attempt: ctx.verify_retries_used.saturating_add(1),
            max_retries,
            failure_summary: ctx.failure_summary.clone(),
        }
    } else {
        CiFailureDirective::BlockReadOnly {
            reason: CiSelfHealBlockReason::RetryBudgetExhausted,
            escalate_to_user: true,
        }
    }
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
        let settings = AppSettings {
            default_autonomy_level: AutonomyLevel::Milestone,
            ..AppSettings::default()
        };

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
    fn test_decide_ci_failure_action_enforces_all_safety_and_budget_boundaries() {
        let base = CiFailureContext {
            autonomy: AutonomyLevel::Milestone,
            ci_status: CiStatus::Failing,
            task_status: Some(TaskStatus::Done),
            team_allows_self_heal: true,
            is_isolated_worktree: true,
            is_worktree_dirty: false,
            is_shared_worktree: false,
            head_sha_matches_local: true,
            already_healed_for_sha: false,
            verify_retries_used: 0,
            max_auto_verify_retries: 2,
            failure_summary: "cargo-test failed".into(),
        };

        // Clean isolated Done worktree within budget -> TriggerSelfHeal
        assert_eq!(
            decide_ci_failure_action(&base),
            CiFailureDirective::TriggerSelfHeal {
                attempt: 1,
                max_retries: 2,
                failure_summary: "cargo-test failed".into(),
            }
        );

        // Dirty worktree -> strictly blocked even in HandsFree
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                autonomy: AutonomyLevel::HandsFree,
                is_worktree_dirty: true,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::WorktreeDirty,
                escalate_to_user: false,
            }
        );

        // Shared worktree -> strictly blocked even in HandsFree
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                autonomy: AutonomyLevel::HandsFree,
                is_shared_worktree: true,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::SharedWorktree,
                escalate_to_user: false,
            }
        );

        // Non-worktree -> blocked
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                is_isolated_worktree: false,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::NonWorktree,
                escalate_to_user: false,
            }
        );

        // Non-Done task -> blocked
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                task_status: Some(TaskStatus::Stopped),
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::TaskNotDone,
                escalate_to_user: false,
            }
        );

        // Paused / Disbanded team -> blocked
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                team_allows_self_heal: false,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::TeamNotResumable,
                escalate_to_user: false,
            }
        );

        // Local HEAD mismatch -> blocked
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                head_sha_matches_local: false,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::HeadShaMismatch,
                escalate_to_user: false,
            }
        );

        // Supervised mode -> read-only only
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                autonomy: AutonomyLevel::Supervised,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::SupervisedMode,
                escalate_to_user: false,
            }
        );

        // Same head_sha already healed -> idempotent block
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                already_healed_for_sha: true,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::AlreadyHealedForSha,
                escalate_to_user: false,
            }
        );

        // Retry budget exhausted -> blocked + escalate_to_user
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                verify_retries_used: 2,
                max_auto_verify_retries: 2,
                ..base.clone()
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::RetryBudgetExhausted,
                escalate_to_user: true,
            }
        );

        // max_auto_verify_retries clamped to cap (5)
        assert_eq!(
            decide_ci_failure_action(&CiFailureContext {
                verify_retries_used: 5,
                max_auto_verify_retries: 99,
                ..base
            }),
            CiFailureDirective::BlockReadOnly {
                reason: CiSelfHealBlockReason::RetryBudgetExhausted,
                escalate_to_user: true,
            }
        );
    }
}
