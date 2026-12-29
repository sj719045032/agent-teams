//! Bounded Multi-Stage Autonomous Continuation & Post-Task Governance Engine.
//!
//! Implements the pure Rust decision layer for:
//! - Deterministic post-task transitions (`decide_post_task_action` -> `PostTaskDirective`):
//!   verification gate trigger, bounded verification-failure self-heal retries,
//!   `HandsFree` auto-delivery vs `Milestone` delivery gate, and `Supervised` passive reporting.
//! - Bounded Master callback continuation (`MasterContinuationEngine` + `decide_callback_mode`
//!   `+ build_callback_prompt`): per-session hop accounting with a hard circuit breaker at
//!   `max_auto_orchestrator_hops` and dynamic transient prompt assembly (NEVER persisted to DB
//!   per `AGENTS.md §1.3`).

use crate::git;
use crate::i18n::{normalize_locale, Locale};
use crate::logging;
use crate::models::{
    clamp_auto_orchestrator_hops, clamp_auto_verify_retries, AppSettings, AutonomyLevel,
    DeliveryPolicy, Project, Task, Team, WorkflowRun, WorkflowRunStatus, WorkflowStepStatus,
};
use crate::orchestrator::Orchestrator;
use crate::services::report_batch::{CallbackSignal, PostTaskOutcomeSummary, SystemCallbackEvent};
use crate::services::workflow_service::WorkflowStepOutcome;
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use uuid::Uuid;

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
    PausedByUser,
    AutoPromotedDownstream,
    GoalCompleted,
    NoPendingContinuation,
    HumanInterventionRequired,
    HopBudgetExhausted { hops_used: u8, max_hops: u8 },
}

/// First-class lightweight continuation contract registered when Master dispatches an
/// intermediate step (`dispatch_task` / `send_to_task` / `create_team` / `post_team_message`)
/// as part of a multi-step user request (e.g. rebase -> merge -> cleanup -> build package).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingContinuation {
    pub id: String,
    pub session_id: String,
    /// Task IDs or `"team:<team_id>"` entities whose completion triggers this continuation.
    pub trigger_ids: Vec<String>,
    /// Concise natural-language description of what remains after the trigger finishes.
    pub goal: String,
    pub created_at: i64,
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

/// First-class bounded continuation state engine tracking per-session orchestrator hop budgets,
/// user cancellation pause fences, session-dispatched entities, and explicit continuation intents.
#[derive(Debug, Default)]
pub struct MasterContinuationEngine {
    hops_by_session: RwLock<HashMap<String, u8>>,
    paused_sessions: RwLock<HashSet<String>>,
    pending_continuations: RwLock<HashMap<String, Vec<PendingContinuation>>>,
    dispatched_in_session: RwLock<HashMap<String, HashSet<String>>>,
}

impl MasterContinuationEngine {
    pub fn new() -> Self {
        Self::default()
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

    /// Invoked whenever the user sends a fresh message in `session_id`: resets the autonomous
    /// hop budget and clears any prior user-cancel pause fence.
    pub fn on_new_user_turn(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        self.reset_hops(key);
        self.paused_sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// Invoked when the user explicitly cancels Master (`cancel_master_turn`): pauses autonomous
    /// continuation and clears pending continuation intents for `session_id` until the user sends
    /// a new message.
    pub fn mark_user_cancelled(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        self.paused_sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string());
        self.pending_continuations
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// Returns `true` when autonomous continuation is paused because the user cancelled Master.
    pub fn is_paused_by_user(&self, session_id: &str) -> bool {
        let key = normalize_session_key(session_id);
        self.paused_sessions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(key)
    }

    /// Clears all in-memory continuation state for `session_id` (invoked on session reset/switch).
    pub fn reset_session(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        self.hops_by_session
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        self.paused_sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        self.pending_continuations
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        self.dispatched_in_session
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// Records that Master dispatched or continued `entity_id` (`task_id` or `"team:<team_id>"`)
    /// in `session_id`, so `HandsFree` completion callbacks know the entity belongs to the active
    /// orchestration chain.
    pub fn record_session_dispatch(&self, session_id: &str, entity_id: &str) {
        let clean_entity = entity_id.trim();
        if clean_entity.is_empty() {
            return;
        }
        let key = normalize_session_key(session_id);
        let mut map = self
            .dispatched_in_session
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let set = map.entry(key.to_string()).or_default();
        if set.len() >= 128 {
            set.clear();
        }
        set.insert(clean_entity.to_string());
    }

    /// Returns whether `entity_id` was dispatched/continued by Master during `session_id`.
    pub fn is_dispatched_in_session(&self, session_id: &str, entity_id: &str) -> bool {
        let key = normalize_session_key(session_id);
        self.dispatched_in_session
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|set| set.contains(entity_id.trim()))
            .unwrap_or(false)
    }

    /// Registers a structured continuation intent bound to `trigger_ids` in `session_id`.
    /// Empty goals or empty trigger lists are ignored cleanly.
    pub fn register_continuation_intent(
        &self,
        session_id: &str,
        trigger_ids: Vec<String>,
        goal: String,
    ) -> Option<PendingContinuation> {
        let trimmed_goal = goal.trim();
        if trimmed_goal.is_empty() {
            return None;
        }
        let mut clean_triggers: Vec<String> = Vec::new();
        for raw in trigger_ids {
            let t = raw.trim();
            if !t.is_empty() && !clean_triggers.iter().any(|x| x == t) {
                clean_triggers.push(t.to_string());
            }
        }
        if clean_triggers.is_empty() {
            return None;
        }

        let key = normalize_session_key(session_id);
        for tid in &clean_triggers {
            self.record_session_dispatch(key, tid);
        }

        let entry = PendingContinuation {
            id: Uuid::new_v4().to_string(),
            session_id: key.to_string(),
            trigger_ids: clean_triggers.clone(),
            goal: trimmed_goal.chars().take(600).collect(),
            created_at: Utc::now().timestamp_millis(),
        };

        let mut map = self
            .pending_continuations
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let list = map.entry(key.to_string()).or_default();
        // Replace any stale plan targeting the exact same single trigger so re-dispatching
        // `send_to_task` with a newer continuation_goal updates cleanly instead of duplicating.
        if clean_triggers.len() == 1 {
            let single = &clean_triggers[0];
            list.retain(|existing| {
                !(existing.trigger_ids.len() == 1 && existing.trigger_ids[0] == *single)
            });
        }
        if list.len() >= 16 {
            list.remove(0);
        }
        list.push(entry.clone());
        Some(entry)
    }

    /// Consumes and returns any `PendingContinuation` entries in `session_id` whose triggers have
    /// all settled by `settled_ids` (matching partial multi-trigger sets retain remaining triggers).
    pub fn take_matching_continuations(
        &self,
        session_id: &str,
        settled_ids: &[String],
    ) -> Vec<PendingContinuation> {
        if settled_ids.is_empty() {
            return Vec::new();
        }
        let settled_set: HashSet<&str> = settled_ids.iter().map(|s| s.trim()).collect();
        let key = normalize_session_key(session_id);
        let mut map = self
            .pending_continuations
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(list) = map.get_mut(key) else {
            return Vec::new();
        };

        let mut ready = Vec::new();
        let mut remaining = Vec::with_capacity(list.len());
        for mut plan in list.drain(..) {
            let matched = plan
                .trigger_ids
                .iter()
                .any(|t| settled_set.contains(t.as_str()));
            if !matched {
                remaining.push(plan);
                continue;
            }
            plan.trigger_ids
                .retain(|t| !settled_set.contains(t.as_str()));
            if plan.trigger_ids.is_empty() {
                ready.push(plan);
            } else {
                remaining.push(plan);
            }
        }
        if remaining.is_empty() {
            map.remove(key);
        } else {
            *list = remaining;
        }
        ready
    }

    /// Returns a snapshot of currently pending continuation intents for `session_id`
    /// (for `<LIVE_WORKSPACE_STATE>` injection).
    pub fn peek_pending_continuations(&self, session_id: &str) -> Vec<PendingContinuation> {
        let key = normalize_session_key(session_id);
        self.pending_continuations
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
            .unwrap_or_default()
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
    /// and pause state, consuming one hop if (and only if) autonomous continuation is authorized.
    pub fn evaluate_and_consume_callback(
        &self,
        session_id: &str,
        mut ctx: CallbackContinuationContext,
    ) -> CallbackDirective {
        let effective_max = clamp_auto_orchestrator_hops(ctx.max_hops);
        ctx.max_hops = effective_max;
        ctx.hops_used = self.hops_used(session_id);
        ctx.paused_by_user = ctx.paused_by_user || self.is_paused_by_user(session_id);

        match decide_callback_mode(&ctx) {
            CallbackDirective::PassiveSummaryOnly { reason } => {
                CallbackDirective::PassiveSummaryOnly { reason }
            }
            CallbackDirective::AutonomousContinue {
                max_hops, autonomy, ..
            } => match self.try_consume_hop(session_id, max_hops) {
                Ok(hop_number) => CallbackDirective::AutonomousContinue {
                    hop_number,
                    max_hops,
                    autonomy,
                },
                Err(hops_used) => CallbackDirective::PassiveSummaryOnly {
                    reason: PassiveCallbackReason::HopBudgetExhausted {
                        hops_used,
                        max_hops,
                    },
                },
            },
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

/// Structured transient context passed to `build_callback_prompt_with_context`.
#[derive(Debug, Clone, Default)]
pub struct CallbackPromptContext<'a> {
    pub events_summary: &'a str,
    pub batch_len: usize,
    pub active_workflow_summary: Option<&'a str>,
    pub continuation_goals: &'a [String],
    pub post_task_notes: &'a [String],
    pub lang: &'a str,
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
    build_callback_prompt_with_context(
        directive,
        &CallbackPromptContext {
            events_summary,
            batch_len: 1,
            active_workflow_summary,
            continuation_goals: &[],
            post_task_notes: &[],
            lang,
        },
    )
}

/// Full structured variant of `build_callback_prompt` injecting transient continuation goals,
/// active workflow context, post-task verification/delivery receipts, and `Milestone` vs
/// `HandsFree` authorization boundaries.
pub fn build_callback_prompt_with_context(
    directive: &CallbackDirective,
    ctx: &CallbackPromptContext<'_>,
) -> String {
    let locale = normalize_locale(ctx.lang);
    let workflow_block = ctx
        .active_workflow_summary
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|summary| match locale {
            Locale::ZhCn => format!("[当前活跃工作流状态]\n{}\n\n", summary),
            Locale::EnUs => format!("[Active Workflow Context]\n{}\n\n", summary),
        })
        .unwrap_or_default();

    let continuation_block = if ctx.continuation_goals.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = ctx
            .continuation_goals
            .iter()
            .map(|g| g.trim())
            .filter(|g| !g.is_empty())
            .map(|g| format!("- {}", g))
            .collect();
        if items.is_empty() {
            String::new()
        } else {
            match locale {
                Locale::ZhCn => format!("[待衔接目标]\n{}\n\n", items.join("\n")),
                Locale::EnUs => format!("[Pending Continuation Goal]\n{}\n\n", items.join("\n")),
            }
        }
    };

    let post_task_block = if ctx.post_task_notes.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = ctx
            .post_task_notes
            .iter()
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
            .map(|n| format!("- {}", n))
            .collect();
        if items.is_empty() {
            String::new()
        } else {
            match locale {
                Locale::ZhCn => format!("[后置验证与交付回执]\n{}\n\n", items.join("\n")),
                Locale::EnUs => format!("[Post-Task Verification & Delivery Receipt]\n{}\n\n", items.join("\n")),
            }
        }
    };

    let is_multi_batch = ctx.batch_len > 1;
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
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::ZhCn) if is_multi_batch => {
            String::from(
                "[同批后台任务全部完成汇总 — 请直接向用户做极简合并汇报（无需调用任何工具）：用 1 句总览 + 每个任务 1 行精炼结论（≤40字/条，不要贴大段原始命令输出或冗余代码框，严禁附带 <ui_cards>，严禁暴露内部工具名或 JSON 字段名）；末尾附 <next_actions>[...]</next_actions> 给出 2~3 个一键下一步动作]\n\n",
            )
        }
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::EnUs) if is_multi_batch => {
            String::from(
                "[Batch Task Completion Summary — Report concisely to the user (no tool calls): 1 summary sentence + 1 crisp line per task (no log walls, no <ui_cards>, never expose internal MCP tool or JSON field names); append <next_actions>[...]</next_actions> with 2–3 one-click follow-up actions]\n\n",
            )
        }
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
                autonomy: AutonomyLevel::HandsFree,
            },
            Locale::ZhCn,
        ) => format!(
            "[系统事件自动回调 · 全自动续推已授权（HandsFree · 第 {}/{} 跳）— 请结合用户原始诉求、[待衔接目标]、[活跃工作流]与[后置验证与交付回执]立即决定下一步：\n\
             - 若用户已明确交代的后续环节尚未完成（例如子 Agent 完成 rebase/修复后还需合并分支、清理工作区、验证交付或派发构建新包，或推进工作流下一步），请直接调用编排工具立即衔接推进；切勿重复执行回执中已由系统自动完成的合并/清理；若还要等待新派发子任务完成后再衔接，请继续填写 `continuation_goal`；并用 1~2 句自然语言简报已衔接动作（禁附 <ui_cards>）；\n\
             - 若用户全部目标已完全达成、或遇到需要用户拍板的真实歧义/不可逆发版风险，请勿强行调用工具，直接用 2~3 句自然语言总结最终成果并附 <next_actions>[...]</next_actions>；\n\
             - 严禁向用户暴露内部工具名或 JSON 字段名，也禁止尝试修改控制面权限、自治级别或绕过不可逆闸门。]\n\n",
            hop_number, max_hops
        ),
        (
            CallbackDirective::AutonomousContinue {
                hop_number,
                max_hops,
                autonomy: AutonomyLevel::HandsFree,
            },
            Locale::EnUs,
        ) => format!(
            "[System Event Callback · HandsFree autonomous continuation authorized (hop {}/{}) — Inspect the user's goal, pending continuation goal, active workflow, and post-task receipt to act now:\n\
             - If remaining steps requested by the user are still pending (e.g., after rebase/fix finishes, merge the branch, clean up the worktree, deliver, dispatch a follow-up build task, or advance the workflow), invoke the orchestration tools immediately; do NOT repeat merge/cleanup already completed in the post-task receipt; include `continuation_goal` if another stage awaits the newly dispatched work; report the handoff in 1–2 natural sentences (no <ui_cards>);\n\
             - If the user's goal is already fully satisfied, or blocked on genuine ambiguity / an irreversible release gate, do NOT force tool calls—summarize concisely in 2–3 sentences with <next_actions>[...]</next_actions>;\n\
             - Never expose internal MCP tool or JSON field names to the user, and never attempt to modify control-plane permissions/autonomy or bypass irreversible gates.]\n\n",
            hop_number, max_hops
        ),
        (
            CallbackDirective::AutonomousContinue {
                hop_number,
                max_hops,
                autonomy: _,
            },
            Locale::ZhCn,
        ) => format!(
            "[系统事件自动回调 · 里程碑自主续推已授权（Milestone · 第 {}/{} 跳）— 根据刚完成的阶段结果、[待衔接目标]与活跃工作流判断是否推进下一中间阶段：\n\
             - 若多阶段目标仍有明确的中间环节（如调研后派发修复/实现、组建写审小队、解决前置阻塞或推进非闸门工作流步骤），请直接调用编排工具推进，并用 1~2 句自然语言简报已衔接的下一步（禁附 <ui_cards>）；\n\
             - 若已到达最终交付/合入里程碑确认点（且非用户本轮明确要求立即执行的中间排障收尾）、目标已完成、或遇到真实歧义/不可逆风险，请勿强行派发，直接用 2~3 句总结并附 <next_actions>[...]</next_actions>；\n\
             - 严禁向用户暴露内部工具名或 JSON 字段名，也禁止尝试修改控制面权限或自治配置。]\n\n",
            hop_number, max_hops
        ),
        (
            CallbackDirective::AutonomousContinue {
                hop_number,
                max_hops,
                autonomy: _,
            },
            Locale::EnUs,
        ) => format!(
            "[System Event Callback · Milestone autonomous continuation authorized (hop {}/{}) — Inspect the completed stage, pending continuation goal, and active workflow context:\n\
             - If the multi-stage goal clearly requires another intermediate stage (e.g., dispatch implementation/fix after research, start a coder-reviewer team, or advance a non-gate workflow step), invoke the orchestration tools now and report the handoff in 1–2 natural sentences (no <ui_cards>);\n\
             - If you have reached a final delivery/merge milestone gate, the goal is complete, or there is genuine ambiguity/irreversible risk, do not force extra dispatches—summarize concisely in 2–3 sentences with <next_actions>[...]</next_actions>;\n\
             - Never expose internal MCP tool or JSON field names to the user, and never attempt to modify control-plane permissions or autonomy settings.]\n\n",
            hop_number, max_hops
        ),
    };

    format!(
        "{}{}{}{}{}",
        header,
        continuation_block,
        workflow_block,
        post_task_block,
        ctx.events_summary.trim()
    )
}

/// Resolved execution plan for a coalesced batch of background callbacks in `run_system_callback_loop`.
#[derive(Debug, Clone)]
pub struct CallbackBatchPlan {
    pub session_id: String,
    pub effective_autonomy: AutonomyLevel,
    pub directive: CallbackDirective,
    pub prompt: String,
    pub continuation_goals: Vec<String>,
    pub post_task_notes: Vec<String>,
}

fn task_has_code_changes(task: &Task) -> bool {
    if !task.tracks_code_diff() {
        return false;
    }
    if task.diff_files_count > 0 || task.diff_additions > 0 || task.diff_deletions > 0 {
        return true;
    }
    task.isolation_type == "worktree"
        && git::worktree_has_unmerged_changes(&task.workdir, task.base_branch.as_deref())
}

fn format_workflow_run_summary(run: &WorkflowRun) -> String {
    let total = run.steps.len();
    let cur_idx = (run.current_step_index.max(0) as usize).min(total.saturating_sub(1));
    let cur_step = run.steps.get(cur_idx);
    let step_desc = cur_step
        .map(|s| {
            format!(
                "step {}/{}: {} [{} / {}]",
                cur_idx + 1,
                total,
                s.name,
                s.kind.as_str(),
                s.status.as_str()
            )
        })
        .unwrap_or_else(|| format!("{} steps", total));
    format!(
        "Workflow `{}` ({}) — status: {} | {} | goal: {}",
        run.id,
        run.autonomy_level.as_str(),
        run.status.as_str(),
        step_desc,
        run.goal
    )
}

fn format_post_task_outcome_note(ev: &SystemCallbackEvent, locale: Locale) -> Option<String> {
    let outcome = ev.post_task_outcome.as_ref()?;
    let mut parts: Vec<String> = Vec::new();
    if let Some(passed) = outcome.verification_passed {
        let rid = outcome
            .verification_receipt_id
            .as_deref()
            .map(|id| id.chars().take(8).collect::<String>())
            .unwrap_or_default();
        match (passed, locale) {
            (true, Locale::ZhCn) => parts.push(if rid.is_empty() {
                "确定性验证门禁通过".to_string()
            } else {
                format!("确定性验证门禁通过（凭证 {}）", rid)
            }),
            (true, Locale::EnUs) => parts.push(if rid.is_empty() {
                "Verification gate passed".to_string()
            } else {
                format!("Verification gate passed (receipt {})", rid)
            }),
            (false, Locale::ZhCn) => parts.push("确定性验证门禁未通过（重试预算已耗尽）".to_string()),
            (false, Locale::EnUs) => {
                parts.push("Verification gate failed (retry budget exhausted)".to_string())
            }
        }
    }
    if outcome.auto_delivered {
        if let Some(ref summary) = outcome.delivery_summary {
            parts.push(summary.clone());
        } else {
            parts.push(match locale {
                Locale::ZhCn => "系统已按项目交付策略自动完成合入/清理或提 PR（请勿重复合并）".to_string(),
                Locale::EnUs => {
                    "Auto-delivered by project policy (do NOT repeat merge/cleanup)".to_string()
                }
            });
        }
    }
    if let Some(ref reason) = outcome.delivery_downgraded_reason {
        parts.push(match locale {
            Locale::ZhCn => format!("自动交付已安全降级保留 Worktree：{}", reason),
            Locale::EnUs => format!("Auto-delivery downgraded (worktree preserved): {}", reason),
        });
    }
    if let Some(ref reason) = outcome.delivery_blocked_reason {
        parts.push(match locale {
            Locale::ZhCn => format!("自动交付受阻（Worktree 已完整保留）：{}", reason),
            Locale::EnUs => format!("Auto-delivery blocked (worktree preserved): {}", reason),
        });
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!(
            "[{}] 《{}》：{}",
            ev.project_name,
            ev.task_title,
            parts.join("；")
        ))
    }
}

fn build_verify_retry_prompt(
    verify_command: &str,
    attempt: u8,
    max_retries: u8,
    failure_tail: &str,
) -> String {
    let preview: String = failure_tail.trim().chars().take(1800).collect();
    format!(
        "确定性验证门禁未通过（自动自愈第 {}/{} 次重试）。\n\
         验证命令：`{}`\n\
         失败日志尾部：\n```\n{}\n```\n\
         请直接修复上述验证失败问题，确保改动符合原有需求并在本 Worktree 中复跑确认通过。",
        attempt, max_retries, verify_command, preview
    )
}

impl Orchestrator {
    /// Returns the canonical Master session key used for hop accounting & continuation intents.
    /// Uses `active_master_session_id` so underlying CLI session compaction/rotation never
    /// resets or splits hop accounting mid-conversation.
    pub fn active_master_session_key(&self) -> String {
        self.db
            .get_setting("active_master_session_id")
            .ok()
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| GLOBAL_SESSION_KEY.to_string())
    }

    /// Synchronizes any active `WorkflowRun` steps linked to the settled callback batch.
    pub(crate) fn sync_workflow_steps_for_callback_batch(&self, batch: &[SystemCallbackEvent]) {
        let active_runs = match self.db.list_workflow_runs(None) {
            Ok(runs) => runs,
            Err(_) => return,
        };
        if active_runs.is_empty() {
            return;
        }

        for ev in batch {
            let matching_run = if let Some(ref run_id) = ev.workflow_run_id {
                active_runs.iter().find(|r| r.id == *run_id)
            } else {
                active_runs.iter().find(|r| {
                    if !matches!(
                        r.status,
                        WorkflowRunStatus::Running
                            | WorkflowRunStatus::Verifying
                            | WorkflowRunStatus::Delivering
                    ) {
                        return false;
                    }
                    let idx = r.current_step_index.max(0) as usize;
                    r.steps.get(idx).is_some_and(|step| {
                        step.linked_task_id.as_deref() == Some(ev.task_id.as_str())
                            || (ev.team_id.is_some() && step.linked_team_id == ev.team_id)
                    })
                })
            };

            let Some(run) = matching_run else {
                continue;
            };
            if !matches!(
                run.status,
                WorkflowRunStatus::Running
                    | WorkflowRunStatus::Verifying
                    | WorkflowRunStatus::Delivering
            ) {
                continue;
            }
            let step_idx = run.current_step_index.max(0) as usize;
            let Some(step) = run.steps.get(step_idx) else {
                continue;
            };
            if let Some(ref target_step_id) = ev.workflow_step_id {
                if step.id != *target_step_id {
                    continue;
                }
            }
            if step.status != WorkflowStepStatus::Running {
                continue;
            }

            let receipt_id = ev
                .post_task_outcome
                .as_ref()
                .and_then(|o| o.verification_receipt_id.clone());

            match ev.kind.as_str() {
                "done" | "delivered" | "team_completed" => {
                    let brief: String = ev.detail.chars().take(400).collect();
                    let _ = self.advance_workflow_step(
                        &run.id,
                        step_idx,
                        WorkflowStepOutcome::Passed {
                            summary: Some(brief),
                            linked_task_id: ev.team_id.is_none().then(|| ev.task_id.clone()),
                            linked_team_id: ev.team_id.clone(),
                            verification_receipt_id: receipt_id,
                        },
                    );
                }
                "error" | "verification_failed" | "team_paused" => {
                    let err_brief: String = ev.detail.chars().take(400).collect();
                    let _ = self.advance_workflow_step(
                        &run.id,
                        step_idx,
                        WorkflowStepOutcome::Failed {
                            error: err_brief,
                            verification_receipt_id: receipt_id,
                        },
                    );
                }
                _ => {}
            }
        }
    }

    /// Evaluates a coalesced callback batch through `MasterContinuationEngine` and builds the
    /// exact transient Master callback prompt (pure decision + hop accounting; does not invoke CLI).
    pub fn resolve_callback_batch_plan(&self, batch: &[SystemCallbackEvent]) -> CallbackBatchPlan {
        self.sync_workflow_steps_for_callback_batch(batch);

        let settings = self.db.load_settings().unwrap_or_default();
        let locale = normalize_locale(&settings.language);
        let session_id = self.active_master_session_key();

        // 1. Collect all unique projects involved across standalone tasks & team members
        let mut project_ids: HashSet<String> = HashSet::new();
        for ev in batch {
            if let Some(ref pid) = ev.project_id {
                if !pid.trim().is_empty() {
                    project_ids.insert(pid.clone());
                }
            }
            if let Some(ref tid) = ev.team_id {
                if let Ok(members) = self.db.list_tasks_for_team(tid) {
                    for m in members {
                        if !m.project_id.trim().is_empty() {
                            project_ids.insert(m.project_id);
                        }
                    }
                }
            } else if ev.project_id.is_none() {
                if let Ok(Some(task)) = self.db.get_task(&ev.task_id) {
                    if !task.project_id.trim().is_empty() {
                        project_ids.insert(task.project_id);
                    }
                }
            }
        }
        let mut projects: Vec<Project> = Vec::with_capacity(project_ids.len());
        for pid in &project_ids {
            if let Ok(Some(p)) = self.db.get_project(pid) {
                projects.push(p);
            }
        }
        let effective_autonomy = effective_batch_autonomy_level(&settings, &projects);

        // 2. Consume matching explicit `PendingContinuation` intents for settled entities
        let settled_ids: Vec<String> = batch.iter().map(|e| e.task_id.clone()).collect();
        let matched_continuations = self
            .continuation
            .take_matching_continuations(&session_id, &settled_ids);
        let continuation_goals: Vec<String> = matched_continuations
            .into_iter()
            .map(|c| c.goal)
            .collect();

        // 3. Inspect linked / project active `WorkflowRun`s after step sync
        let all_runs = self.db.list_workflow_runs(None).unwrap_or_default();
        let linked_run_ids: HashSet<&str> = batch
            .iter()
            .filter_map(|e| e.workflow_run_id.as_deref())
            .collect();
        let mut active_workflow_lines: Vec<String> = Vec::new();
        let mut has_active_workflow_next_stage = false;
        let mut workflow_requires_human_gate = false;
        let mut linked_workflow_completed = false;

        for run in &all_runs {
            let is_linked = linked_run_ids.contains(run.id.as_str())
                || run.steps.iter().any(|s| {
                    batch.iter().any(|ev| {
                        s.linked_task_id.as_deref() == Some(ev.task_id.as_str())
                            || (ev.team_id.is_some() && s.linked_team_id == ev.team_id)
                    })
                });
            let matches_project = project_ids.contains(&run.project_id);

            match run.status {
                WorkflowRunStatus::Running
                | WorkflowRunStatus::Verifying
                | WorkflowRunStatus::Delivering
                    if is_linked || matches_project =>
                {
                    has_active_workflow_next_stage = true;
                    active_workflow_lines.push(format_workflow_run_summary(run));
                }
                WorkflowRunStatus::AwaitingGate | WorkflowRunStatus::Paused if is_linked => {
                    workflow_requires_human_gate = true;
                    active_workflow_lines.push(format_workflow_run_summary(run));
                }
                WorkflowRunStatus::Completed if is_linked => {
                    linked_workflow_completed = true;
                    active_workflow_lines.push(format_workflow_run_summary(run));
                }
                _ => {}
            }
        }
        let active_workflow_summary = (!active_workflow_lines.is_empty())
            .then(|| active_workflow_lines.join("\n"));

        // 4. Evaluate human-intervention / DAG-auto-promotion / multi-stage intent signals
        let has_auto_promoted_downstream =
            !batch.is_empty() && batch.iter().all(|e| e.has_auto_promoted_downstream);

        let has_hard_human_gate = batch.iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "error" | "waiting_input" | "stalled" | "team_paused" | "verification_failed"
            )
        });
        let has_delivery_blocked = batch.iter().any(|e| e.kind == "delivery_blocked");
        // In HandsFree mode, a merge conflict (`delivery_blocked`) can be handed back to Master
        // within the hop budget to dispatch a `send_to_task` rebase fix; in Milestone/Supervised
        // it requires human intervention immediately.
        let requires_human_intervention = has_hard_human_gate
            || workflow_requires_human_gate
            || (has_delivery_blocked && effective_autonomy != AutonomyLevel::HandsFree);

        let has_session_dispatched_settlement = batch.iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "done" | "delivered" | "team_completed" | "delivery_blocked"
            ) && self
                .continuation
                .is_dispatched_in_session(&session_id, &e.task_id)
        });

        let has_multi_stage_intent = !continuation_goals.is_empty()
            || has_active_workflow_next_stage
            || (effective_autonomy == AutonomyLevel::HandsFree
                && (has_session_dispatched_settlement || has_delivery_blocked));

        let is_terminal_goal = linked_workflow_completed
            && !has_active_workflow_next_stage
            && continuation_goals.is_empty();

        let directive = self.continuation.evaluate_and_consume_callback(
            &session_id,
            CallbackContinuationContext {
                autonomy: effective_autonomy,
                is_terminal_goal,
                has_multi_stage_intent,
                requires_human_intervention,
                paused_by_user: false,
                has_auto_promoted_downstream,
                hops_used: 0,
                max_hops: settings.max_auto_orchestrator_hops,
            },
        );

        // 5. Assemble transient events summary & post-task receipt notes
        let mut events_summary = String::new();
        let mut post_task_notes: Vec<String> = Vec::new();
        for (idx, ev) in batch.iter().enumerate() {
            if let Some(note) = format_post_task_outcome_note(ev, locale) {
                post_task_notes.push(note);
            }
            events_summary.push_str(&format!(
                "{}. [{}] 任务《{}》(task_id: {}) — 事件类型: {}\n{}\n\n",
                idx + 1,
                ev.project_name,
                ev.task_title,
                ev.task_id,
                ev.kind,
                ev.detail
            ));
        }

        let prompt = build_callback_prompt_with_context(
            &directive,
            &CallbackPromptContext {
                events_summary: &events_summary,
                batch_len: batch.len(),
                active_workflow_summary: active_workflow_summary.as_deref(),
                continuation_goals: &continuation_goals,
                post_task_notes: &post_task_notes,
                lang: &settings.language,
            },
        );

        CallbackBatchPlan {
            session_id,
            effective_autonomy,
            directive,
            prompt,
            continuation_goals,
            post_task_notes,
        }
    }

    /// Spawns non-blocking deterministic post-task governance (`decide_post_task_action` ->
    /// `run_task_verification` -> bounded `RetryVerificationFailure` self-heal ->
    /// `HandsFree` `auto_deliver_task_by_policy` / `Milestone` delivery gate) off the worker
    /// event loop so other concurrent workers are never stalled.
    pub(crate) fn spawn_post_task_governance_and_notify(
        self: &Arc<Self>,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
    ) {
        let orch = Arc::clone(self);
        self.runtime.spawn(async move {
            orch.run_post_task_governance_and_notify(
                task,
                base_detail,
                has_auto_promoted_downstream,
            )
            .await;
        });
    }

    /// Runs deterministic post-task governance for a single settled standalone task and emits
    /// the resulting `SystemCallbackEvent` (unless a bounded verification self-heal retry was
    /// automatically dispatched to the worker).
    pub async fn run_post_task_governance_and_notify(
        self: &Arc<Self>,
        task: Task,
        base_detail: String,
        has_auto_promoted_downstream: bool,
    ) {
        let settings = self.db.load_settings().unwrap_or_default();
        let project = self.db.get_project(&task.project_id).ok().flatten();
        let autonomy = effective_autonomy_level(&settings, project.as_ref());
        let delivery_policy = project
            .as_ref()
            .map(|p| p.delivery_policy)
            .unwrap_or_default();
        let verify_cmd = project
            .as_ref()
            .and_then(|p| p.verify_command.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let has_code_changes = task_has_code_changes(&task);

        let initial_fresh = if verify_cmd.is_some() && has_code_changes {
            self.check_verification_freshness(&task.id)
                .ok()
                .and_then(|(is_fresh, latest, _)| {
                    if is_fresh {
                        latest.map(|r| PostTaskReceiptSnapshot {
                            receipt_id: r.id,
                            passed: r.passed,
                            output_tail: r.output_tail,
                        })
                    } else {
                        None
                    }
                })
        } else {
            None
        };

        let mut ctx = PostTaskContext {
            autonomy,
            delivery_policy,
            has_code_changes,
            has_verify_command: verify_cmd.is_some(),
            task_failed_or_stopped: task.status != "done",
            fresh_receipt: initial_fresh,
            verify_retries_used: task.verify_retries_used.clamp(0, u8::MAX as i64) as u8,
            max_auto_verify_retries: settings.max_auto_verify_retries,
        };

        let mut directive = decide_post_task_action(&ctx);

        // Execute deterministic verification gate when required.
        if directive == PostTaskDirective::RunVerification {
            let _ = self.db.update_task_status_if(
                &task.id,
                &["done"],
                "done",
                Some("正在执行确定性验证门禁..."),
                None,
                None,
                None,
            );
            self.emit_task_updated(&task.id);

            match self.run_task_verification(&task.id).await {
                Ok(receipt) => {
                    // Abort silently if user/Master superseded the task while verification ran.
                    let still_done = self
                        .db
                        .get_task(&task.id)
                        .ok()
                        .flatten()
                        .map(|cur| {
                            cur.status == "done"
                                && self.workers.runtime_activity(&task.id).is_none()
                        })
                        .unwrap_or(false);
                    if !still_done {
                        return;
                    }
                    ctx.fresh_receipt = Some(PostTaskReceiptSnapshot {
                        receipt_id: receipt.id,
                        passed: receipt.passed,
                        output_tail: receipt.output_tail,
                    });
                    directive = decide_post_task_action(&ctx);
                }
                Err(err_msg) => {
                    let outcome = PostTaskOutcomeSummary {
                        verification_passed: Some(false),
                        delivery_blocked_reason: Some(err_msg.clone()),
                        ..Default::default()
                    };
                    let detail = format!("{}\n\n[验证门禁执行异常]\n{}", base_detail, err_msg);
                    let _ = self.system_callback_tx.send(CallbackSignal::Event(
                        SystemCallbackEvent::new(
                            task.id,
                            task.project_name,
                            task.title,
                            "verification_failed",
                            detail,
                        )
                        .with_project_id(task.project_id)
                        .with_workflow(task.workflow_run_id, task.workflow_step_id)
                        .with_auto_promoted_downstream(has_auto_promoted_downstream)
                        .with_post_task_outcome(outcome),
                    ));
                    return;
                }
            }
        }

        match directive {
            PostTaskDirective::PassiveReport => {
                let _ = self.system_callback_tx.send(CallbackSignal::Event(
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "done",
                        base_detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream),
                ));
            }
            PostTaskDirective::RetryVerificationFailure {
                attempt,
                max_retries,
                failure_tail,
            } => {
                let _ = self.db.increment_task_verify_retries(&task.id);
                let cmd_label = verify_cmd.as_deref().unwrap_or("verify_command");
                let retry_prompt =
                    build_verify_retry_prompt(cmd_label, attempt, max_retries, &failure_tail);
                if let Err(e) = self.send_to_task_for_verify_retry(&task.id, retry_prompt) {
                    logging::warn(
                        "post-task-verify",
                        &format!("触发任务 {} 验证失败自动修复失败: {}", task.id, e),
                    );
                    let outcome = PostTaskOutcomeSummary {
                        verification_receipt_id: ctx
                            .fresh_receipt
                            .as_ref()
                            .map(|r| r.receipt_id.clone()),
                        verification_passed: Some(false),
                        delivery_blocked_reason: Some(format!("自动触发修复重试失败: {}", e)),
                        ..Default::default()
                    };
                    let detail = format!(
                        "{}\n\n[验证门禁未通过（自动自愈派发失败）]\n{}",
                        base_detail, failure_tail
                    );
                    let _ = self.system_callback_tx.send(CallbackSignal::Event(
                        SystemCallbackEvent::new(
                            task.id,
                            task.project_name,
                            task.title,
                            "verification_failed",
                            detail,
                        )
                        .with_project_id(task.project_id)
                        .with_workflow(task.workflow_run_id, task.workflow_step_id)
                        .with_post_task_outcome(outcome),
                    ));
                }
            }
            PostTaskDirective::PauseVerificationExhausted { failure_tail } => {
                let _ = self.db.update_task_status_if(
                    &task.id,
                    &["done"],
                    "done",
                    Some("验证门禁未通过（重试耗尽，待人工处理）"),
                    None,
                    None,
                    None,
                );
                self.emit_task_updated(&task.id);
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: ctx
                        .fresh_receipt
                        .as_ref()
                        .map(|r| r.receipt_id.clone()),
                    verification_passed: Some(false),
                    ..Default::default()
                };
                let detail = format!(
                    "{}\n\n[验证门禁未通过（已达最大自动重试上限）]\n{}",
                    base_detail,
                    failure_tail.chars().take(1200).collect::<String>()
                );
                let _ = self.system_callback_tx.send(CallbackSignal::Event(
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "verification_failed",
                        detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_post_task_outcome(outcome),
                ));
            }
            PostTaskDirective::AutoDeliverByPolicy => {
                match self.auto_deliver_task_by_policy(&task.id).await {
                    Ok(deliv) if deliv.merged || deliv.pr_url.is_some() => {
                        let summary = if deliv.merged {
                            format!(
                                "已通过验证门禁并自动合入主分支、清理 Worktree{}",
                                if deliv.archived { "并归档任务" } else { "" }
                            )
                        } else {
                            format!(
                                "已通过验证门禁并自动创建 PR：{}",
                                deliv.pr_url.as_deref().unwrap_or("")
                            )
                        };
                        let outcome = PostTaskOutcomeSummary {
                            verification_receipt_id: deliv.receipt_id.or_else(|| {
                                ctx.fresh_receipt.as_ref().map(|r| r.receipt_id.clone())
                            }),
                            verification_passed: Some(true),
                            auto_delivered: true,
                            delivery_summary: Some(summary.clone()),
                            ..Default::default()
                        };
                        let detail = format!("{}\n\n[自动交付结果]\n{}", base_detail, summary);
                        let _ = self.system_callback_tx.send(CallbackSignal::Event(
                            SystemCallbackEvent::new(
                                task.id,
                                task.project_name,
                                task.title,
                                "delivered",
                                detail,
                            )
                            .with_project_id(task.project_id)
                            .with_workflow(task.workflow_run_id, task.workflow_step_id)
                            .with_auto_promoted_downstream(has_auto_promoted_downstream)
                            .with_post_task_outcome(outcome),
                        ));
                    }
                    Ok(deliv) => {
                        let outcome = PostTaskOutcomeSummary {
                            verification_receipt_id: deliv.receipt_id.or_else(|| {
                                ctx.fresh_receipt.as_ref().map(|r| r.receipt_id.clone())
                            }),
                            verification_passed: Some(true),
                            delivery_downgraded_reason: deliv.downgraded_reason.clone(),
                            ..Default::default()
                        };
                        let detail = match deliv.downgraded_reason {
                            Some(reason) => {
                                format!("{}\n\n[自动交付降级保留 Worktree]\n{}", base_detail, reason)
                            }
                            None => base_detail,
                        };
                        let _ = self.system_callback_tx.send(CallbackSignal::Event(
                            SystemCallbackEvent::new(
                                task.id,
                                task.project_name,
                                task.title,
                                "done",
                                detail,
                            )
                            .with_project_id(task.project_id)
                            .with_workflow(task.workflow_run_id, task.workflow_step_id)
                            .with_auto_promoted_downstream(has_auto_promoted_downstream)
                            .with_post_task_outcome(outcome),
                        ));
                    }
                    Err(err_msg) => {
                        let outcome = PostTaskOutcomeSummary {
                            verification_receipt_id: ctx
                                .fresh_receipt
                                .as_ref()
                                .map(|r| r.receipt_id.clone()),
                            verification_passed: Some(true),
                            delivery_blocked_reason: Some(err_msg.clone()),
                            ..Default::default()
                        };
                        let detail = format!(
                            "{}\n\n[自动交付受阻（Worktree 已保留，可能需要先 rebase/解决冲突）]\n{}",
                            base_detail, err_msg
                        );
                        let _ = self.system_callback_tx.send(CallbackSignal::Event(
                            SystemCallbackEvent::new(
                                task.id,
                                task.project_name,
                                task.title,
                                "delivery_blocked",
                                detail,
                            )
                            .with_project_id(task.project_id)
                            .with_workflow(task.workflow_run_id, task.workflow_step_id)
                            .with_post_task_outcome(outcome),
                        ));
                    }
                }
            }
            PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id } => {
                if receipt_id.is_some() {
                    let _ = self.db.update_task_status_if(
                        &task.id,
                        &["done"],
                        "done",
                        Some("验证门禁已通过，待交付验收"),
                        None,
                        None,
                        None,
                    );
                    self.emit_task_updated(&task.id);
                }
                let outcome = PostTaskOutcomeSummary {
                    verification_receipt_id: receipt_id.clone(),
                    verification_passed: receipt_id.as_ref().map(|_| true),
                    ..Default::default()
                };
                let _ = self.system_callback_tx.send(CallbackSignal::Event(
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "done",
                        base_detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream)
                    .with_post_task_outcome(outcome),
                ));
            }
            PostTaskDirective::RunVerification => {
                // Unreachable after verification branch above, fall back cleanly to done callback
                let _ = self.system_callback_tx.send(CallbackSignal::Event(
                    SystemCallbackEvent::new(
                        task.id,
                        task.project_name,
                        task.title,
                        "done",
                        base_detail,
                    )
                    .with_project_id(task.project_id)
                    .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    .with_auto_promoted_downstream(has_auto_promoted_downstream),
                ));
            }
        }
    }

    /// Spawns non-blocking deterministic post-completion governance for a completed team
    /// (runs verification gate & bounded self-heal / HandsFree auto-delivery on writable
    /// worktree members before emitting the consolidated team callback to Master).
    pub(crate) fn spawn_team_post_completion_governance_and_notify(
        self: &Arc<Self>,
        team: Team,
        members: Vec<Task>,
        base_detail: String,
    ) {
        let orch = Arc::clone(self);
        self.runtime.spawn(async move {
            orch.run_team_post_completion_governance_and_notify(team, members, base_detail)
                .await;
        });
    }

    pub async fn run_team_post_completion_governance_and_notify(
        self: &Arc<Self>,
        team: Team,
        members: Vec<Task>,
        base_detail: String,
    ) {
        let settings = self.db.load_settings().unwrap_or_default();
        let primary_project_id = members
            .iter()
            .find(|m| !m.project_id.trim().is_empty())
            .map(|m| m.project_id.clone());
        let linked_wf = members
            .iter()
            .find(|m| m.workflow_run_id.is_some())
            .map(|m| (m.workflow_run_id.clone(), m.workflow_step_id.clone()));

        let writable_members: Vec<&Task> = members
            .iter()
            .filter(|m| m.status == "done" && task_has_code_changes(m))
            .collect();

        let mut delivered_notes: Vec<String> = Vec::new();
        let mut downgraded_notes: Vec<String> = Vec::new();
        let mut blocked_notes: Vec<String> = Vec::new();
        let mut failed_notes: Vec<String> = Vec::new();
        let mut last_receipt_id: Option<String> = None;
        let mut any_verified_passed = false;
        let mut any_verified_failed = false;

        for member in &writable_members {
            let project = self.db.get_project(&member.project_id).ok().flatten();
            let autonomy = effective_autonomy_level(&settings, project.as_ref());
            let delivery_policy = project
                .as_ref()
                .map(|p| p.delivery_policy)
                .unwrap_or_default();
            let verify_cmd = project
                .as_ref()
                .and_then(|p| p.verify_command.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let initial_fresh = if verify_cmd.is_some() {
                self.check_verification_freshness(&member.id)
                    .ok()
                    .and_then(|(is_fresh, latest, _)| {
                        if is_fresh {
                            latest.map(|r| PostTaskReceiptSnapshot {
                                receipt_id: r.id,
                                passed: r.passed,
                                output_tail: r.output_tail,
                            })
                        } else {
                            None
                        }
                    })
            } else {
                None
            };

            let mut ctx = PostTaskContext {
                autonomy,
                delivery_policy,
                has_code_changes: true,
                has_verify_command: verify_cmd.is_some(),
                task_failed_or_stopped: false,
                fresh_receipt: initial_fresh,
                verify_retries_used: member.verify_retries_used.clamp(0, u8::MAX as i64) as u8,
                max_auto_verify_retries: settings.max_auto_verify_retries,
            };

            let mut directive = decide_post_task_action(&ctx);
            if directive == PostTaskDirective::RunVerification {
                match self.run_task_verification(&member.id).await {
                    Ok(receipt) => {
                        ctx.fresh_receipt = Some(PostTaskReceiptSnapshot {
                            receipt_id: receipt.id,
                            passed: receipt.passed,
                            output_tail: receipt.output_tail,
                        });
                        directive = decide_post_task_action(&ctx);
                    }
                    Err(err_msg) => {
                        any_verified_failed = true;
                        failed_notes.push(format!("@{}: {}", member.member_name, err_msg));
                        continue;
                    }
                }
            }

            match directive {
                PostTaskDirective::RetryVerificationFailure {
                    attempt,
                    max_retries,
                    failure_tail,
                } => {
                    let _ = self.db.increment_task_verify_retries(&member.id);
                    let cmd_label = verify_cmd.as_deref().unwrap_or("verify_command");
                    let retry_prompt =
                        build_verify_retry_prompt(cmd_label, attempt, max_retries, &failure_tail);
                    let reactivated = {
                        let t_lock = self.team_lock(&team.id);
                        let _g = t_lock.lock().unwrap_or_else(|e| e.into_inner());
                        self.db
                            .update_team_status_if(&team.id, "completed", "active")
                            .unwrap_or(false)
                    };
                    if reactivated {
                        let _ = self.db.append_team_message(
                            &team.id,
                            None,
                            "system",
                            std::slice::from_ref(&member.member_name),
                            &format!(
                                "验证门禁未通过，已自动唤醒 @{} 修复（第 {}/{} 次重试）。",
                                member.member_name, attempt, max_retries
                            ),
                            "",
                        );
                        self.emit_teams_changed();
                        if self
                            .send_to_task_for_verify_retry(&member.id, retry_prompt)
                            .is_ok()
                        {
                            // Wait for the retry cycle to settle before reporting team completion
                            return;
                        }
                    }
                    any_verified_failed = true;
                    failed_notes.push(format!(
                        "@{}: 验证未通过（自动自愈唤醒失败）",
                        member.member_name
                    ));
                }
                PostTaskDirective::PauseVerificationExhausted { failure_tail } => {
                    any_verified_failed = true;
                    let short: String = failure_tail.chars().take(400).collect();
                    failed_notes.push(format!("@{}: {}", member.member_name, short));
                }
                PostTaskDirective::AutoDeliverByPolicy => {
                    any_verified_passed = true;
                    last_receipt_id = ctx.fresh_receipt.as_ref().map(|r| r.receipt_id.clone());
                    match self.auto_deliver_task_by_policy(&member.id).await {
                        Ok(deliv) if deliv.merged || deliv.pr_url.is_some() => {
                            let label = if deliv.merged {
                                format!(
                                    "@{} 已自动合入主分支并清理 Worktree{}",
                                    member.member_name,
                                    if deliv.team_disbanded { "（小队已自动解散）" } else { "" }
                                )
                            } else {
                                format!(
                                    "@{} 已自动创建 PR：{}",
                                    member.member_name,
                                    deliv.pr_url.as_deref().unwrap_or("")
                                )
                            };
                            delivered_notes.push(label);
                        }
                        Ok(deliv) => {
                            if let Some(reason) = deliv.downgraded_reason {
                                downgraded_notes.push(format!("@{}: {}", member.member_name, reason));
                            }
                        }
                        Err(err_msg) => {
                            blocked_notes.push(format!("@{}: {}", member.member_name, err_msg));
                        }
                    }
                }
                PostTaskDirective::AwaitMilestoneDeliveryGate { receipt_id } => {
                    if let Some(rid) = receipt_id {
                        any_verified_passed = true;
                        last_receipt_id = Some(rid);
                    }
                }
                PostTaskDirective::PassiveReport | PostTaskDirective::RunVerification => {}
            }
        }

        let (cb_kind, extra_section) = if !failed_notes.is_empty() {
            (
                "verification_failed",
                format!("\n\n[验证门禁未通过]\n{}", failed_notes.join("\n")),
            )
        } else if !blocked_notes.is_empty() {
            (
                "delivery_blocked",
                format!("\n\n[自动交付受阻（Worktree 已保留）]\n{}", blocked_notes.join("\n")),
            )
        } else if !delivered_notes.is_empty() && delivered_notes.len() == writable_members.len() {
            (
                "delivered",
                format!("\n\n[自动交付完成]\n{}", delivered_notes.join("\n")),
            )
        } else if !downgraded_notes.is_empty() {
            (
                "team_completed",
                format!("\n\n[自动交付降级保留 Worktree]\n{}", downgraded_notes.join("\n")),
            )
        } else {
            ("team_completed", String::new())
        };

        let outcome = PostTaskOutcomeSummary {
            verification_receipt_id: last_receipt_id,
            verification_passed: if any_verified_failed {
                Some(false)
            } else if any_verified_passed {
                Some(true)
            } else {
                None
            },
            auto_delivered: !delivered_notes.is_empty(),
            delivery_summary: (!delivered_notes.is_empty()).then(|| delivered_notes.join("；")),
            delivery_downgraded_reason: (!downgraded_notes.is_empty())
                .then(|| downgraded_notes.join("；")),
            delivery_blocked_reason: (!blocked_notes.is_empty()).then(|| blocked_notes.join("；")),
        };

        let mut ev = SystemCallbackEvent::new(
            format!("team:{}", team.id),
            "协作小队",
            team.title,
            cb_kind,
            format!("{}{}", base_detail, extra_section),
        )
        .with_team_id(team.id)
        .with_post_task_outcome(outcome);
        if let Some(pid) = primary_project_id {
            ev = ev.with_project_id(pid);
        }
        if let Some((wf_run, wf_step)) = linked_wf {
            ev = ev.with_workflow(wf_run, wf_step);
        }
        let _ = self.system_callback_tx.send(CallbackSignal::Event(ev));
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
            paused_by_user: false,
            has_auto_promoted_downstream: false,
            hops_used: 0,
            max_hops: 2,
        };

        // Hop 1 authorized
        let d1 = engine.evaluate_and_consume_callback("s1", base_ctx.clone());
        assert_eq!(
            d1,
            CallbackDirective::AutonomousContinue {
                hop_number: 1,
                max_hops: 2,
                autonomy: AutonomyLevel::Milestone,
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
                max_hops: 2,
                autonomy: AutonomyLevel::Milestone,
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

    fn setup_continuation_test_orch() -> (
        std::path::PathBuf,
        Arc<crate::db::Database>,
        Arc<Orchestrator>,
    ) {
        let dir = std::env::temp_dir().join(format!("baton-cont-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(crate::db::Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        (dir, db, orch)
    }

    #[tokio::test]
    async fn test_hands_free_send_to_task_continuation_cancel_and_hop_fuse() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let mut settings = db.load_settings().unwrap();
        settings.default_autonomy_level = AutonomyLevel::Milestone;
        settings.max_auto_orchestrator_hops = 3;
        db.save_settings(&settings).unwrap();

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-hf".into(),
            name: "baton".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: now,
        })
        .unwrap();

        let session_key = orch.active_master_session_key();
        // 1. Explicit `continuation_goal` registered on send_to_task (rebase -> merge/cleanup/build)
        orch.continuation.register_continuation_intent(
            &session_key,
            vec!["task-rebase".to_string()],
            "合并主分支、清理 worktree 并派发构建新包".to_string(),
        );
        let ev1 = SystemCallbackEvent::new(
            "task-rebase",
            "baton",
            "Rebase main",
            "done",
            "已完成 rebase main，无冲突",
        )
        .with_project_id("proj-hf");

        let plan1 = orch.resolve_callback_batch_plan(&[ev1.clone()]);
        assert_eq!(plan1.effective_autonomy, AutonomyLevel::HandsFree);
        assert_eq!(
            plan1.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 1,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );
        assert!(plan1.prompt.contains("[待衔接目标]"));
        assert!(plan1.prompt.contains("合并主分支、清理 worktree 并派发构建新包"));
        assert!(plan1.prompt.contains("HandsFree"));
        assert!(!plan1.prompt.contains("无需调用任何工具"));

        // 2. Implicit HandsFree fallback: even without explicit `continuation_goal`, a session-
        //    dispatched `send_to_task` completion still gets bounded AutonomousContinue review.
        orch.record_turn_dispatched_task("task-build");
        let ev2 = SystemCallbackEvent::new(
            "task-build",
            "baton",
            "Build app",
            "done",
            "构建成功",
        )
        .with_project_id("proj-hf");
        let plan2 = orch.resolve_callback_batch_plan(&[ev2.clone()]);
        assert_eq!(
            plan2.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 2,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );

        // 3. Hop 3 succeeds, hop 4 trips circuit breaker
        let plan3 = orch.resolve_callback_batch_plan(&[ev2.clone()]);
        assert_eq!(
            plan3.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 3,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );
        let plan4 = orch.resolve_callback_batch_plan(&[ev2.clone()]);
        assert_eq!(
            plan4.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HopBudgetExhausted {
                    hops_used: 3,
                    max_hops: 3,
                }
            }
        );
        assert!(plan4.prompt.contains("无需调用任何工具"));

        // 4. New user turn resets hop budget; user cancel immediately pauses autonomous continuation
        orch.continuation.on_new_user_turn(&session_key);
        assert_eq!(orch.continuation.hops_used(&session_key), 0);

        orch.cancel_master_turn();
        let paused_plan = orch.resolve_callback_batch_plan(&[ev2.clone()]);
        assert_eq!(
            paused_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::PausedByUser
            }
        );
        assert_eq!(orch.continuation.hops_used(&session_key), 0);

        // Next user turn clears pause fence and re-enables hop 1
        orch.continuation.on_new_user_turn(&session_key);
        let resumed_plan = orch.resolve_callback_batch_plan(&[ev2]);
        assert_eq!(
            resumed_plan.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 1,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_supervised_milestone_dag_guard_mixed_batch_and_workflow_gate() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let now = Utc::now().timestamp_millis();
        let sup_dir = dir.join("sup");
        let ms_dir = dir.join("ms");
        let hf_dir = dir.join("hf");
        std::fs::create_dir_all(&sup_dir).unwrap();
        std::fs::create_dir_all(&ms_dir).unwrap();
        std::fs::create_dir_all(&hf_dir).unwrap();

        db.upsert_project(&Project {
            id: "proj-sup".into(),
            name: "sup-repo".into(),
            path: sup_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Supervised),
            created_at: now,
        })
        .unwrap();
        db.upsert_project(&Project {
            id: "proj-ms".into(),
            name: "ms-repo".into(),
            path: ms_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();
        db.upsert_project(&Project {
            id: "proj-hf2".into(),
            name: "hf-repo".into(),
            path: hf_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: now,
        })
        .unwrap();

        let session_key = orch.active_master_session_key();

        // 1. Supervised ALWAYS stays passive even with explicit continuation_goal
        orch.continuation.register_continuation_intent(
            &session_key,
            vec!["t-sup".to_string()],
            "尝试续推".to_string(),
        );
        let sup_ev = SystemCallbackEvent::new("t-sup", "sup-repo", "Task", "done", "ok")
            .with_project_id("proj-sup");
        let sup_plan = orch.resolve_callback_batch_plan(&[sup_ev.clone()]);
        assert_eq!(
            sup_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::SupervisedMode
            }
        );
        assert_eq!(orch.continuation.hops_used(&session_key), 0);

        // 2. Mixed batch (Supervised + HandsFree) conservatively resolves to Supervised
        orch.record_turn_dispatched_task("t-hf");
        let hf_ev = SystemCallbackEvent::new("t-hf", "hf-repo", "HF Task", "done", "ok")
            .with_project_id("proj-hf2");
        let mixed_plan = orch.resolve_callback_batch_plan(&[sup_ev, hf_ev.clone()]);
        assert_eq!(mixed_plan.effective_autonomy, AutonomyLevel::Supervised);
        assert_eq!(
            mixed_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::SupervisedMode
            }
        );

        // 3. Milestone without continuation_goal/workflow stays passive (zero noise)
        orch.record_turn_dispatched_task("t-ms-solo");
        let ms_solo = SystemCallbackEvent::new("t-ms-solo", "ms-repo", "Solo", "done", "ok")
            .with_project_id("proj-ms");
        let ms_solo_plan = orch.resolve_callback_batch_plan(&[ms_solo]);
        assert_eq!(
            ms_solo_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::NoPendingContinuation
            }
        );

        // 4. DAG auto-promoted downstream prevents premature double-dispatch even in HandsFree
        let dag_ev = SystemCallbackEvent::new("t-hf", "hf-repo", "Upstream", "done", "ok")
            .with_project_id("proj-hf2")
            .with_auto_promoted_downstream(true);
        let dag_plan = orch.resolve_callback_batch_plan(&[dag_ev]);
        assert_eq!(
            dag_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::AutoPromotedDownstream
            }
        );

        // 5. WorkflowRun reaching ReleaseCheckpoint (AwaitingGate) ALWAYS halts for human gate
        let run = orch
            .start_workflow_run(
                "proj-hf2",
                Some(&session_key),
                "发布版本",
                vec![
                    crate::services::workflow_service::WorkflowStepSpec {
                        name: "实现".into(),
                        kind: crate::models::WorkflowStepKind::Implement,
                        linked_task_id: Some("t-wf-1".into()),
                        linked_team_id: None,
                        on_failure: crate::models::WorkflowFailurePolicy::Pause,
                        max_retries: None,
                        command: None,
                        irreversible: false,
                        summary: None,
                    },
                    crate::services::workflow_service::WorkflowStepSpec {
                        name: "正式发布".into(),
                        kind: crate::models::WorkflowStepKind::ReleaseCheckpoint,
                        linked_task_id: None,
                        linked_team_id: None,
                        on_failure: crate::models::WorkflowFailurePolicy::Pause,
                        max_retries: None,
                        command: Some("pnpm run release:local".into()),
                        irreversible: true,
                        summary: None,
                    },
                ],
                None,
            )
            .unwrap();

        let wf_ev = SystemCallbackEvent::new("t-wf-1", "hf-repo", "Impl", "done", "coded")
            .with_project_id("proj-hf2")
            .with_workflow(Some(run.id.clone()), Some(run.steps[0].id.clone()));
        let wf_plan = orch.resolve_callback_batch_plan(&[wf_ev]);
        // Step 0 was synced to Passed -> step 1 entered AwaitingGate -> MUST require human intervention
        let updated_run = orch.get_workflow_run(&run.id).unwrap().unwrap();
        assert_eq!(updated_run.status, WorkflowRunStatus::AwaitingGate);
        assert_eq!(
            wf_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HumanInterventionRequired
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_post_task_governance_milestone_verify_and_hands_free_auto_deliver() {
        let suffix = Uuid::new_v4();
        let repo_dir = std::env::temp_dir().join(format!("baton-ptg-repo-{}", suffix));
        let db_dir = std::env::temp_dir().join(format!("baton-ptg-db-{}", suffix));
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&db_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "initial"]);

        let db = Arc::new(crate::db::Database::open(db_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        // Set max_auto_verify_retries = 0 so failure case exhausts cleanly without spawning a real CLI
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 0;
        db.save_settings(&settings).unwrap();

        let now = Utc::now().timestamp_millis();
        let proj_name = format!("ptg-{}", &suffix.to_string()[..8]);

        // Helper to create a done worktree task with a new file
        let make_wt_task = |proj_id: &str, title: &str, filename: &str| -> Task {
            let task_id = Uuid::new_v4().to_string();
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                &proj_name,
                &task_id,
                title,
                "worktree",
                0,
                None,
                db.worktrees_root(),
            )
            .unwrap();
            std::fs::write(std::path::Path::new(&wt.workdir).join(filename), "ok\n").unwrap();
            let task = Task {
                id: task_id,
                project_id: proj_id.to_string(),
                project_name: proj_name.clone(),
                title: title.to_string(),
                prompt: "impl".into(),
                status: "done".into(),
                mode: "turbo".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "worktree".into(),
                workdir: wt.workdir,
                branch_name: wt.branch_name,
                base_branch: wt.base_branch,
                pr_url: None,
                agy_conversation_id: None,
                latest_step_text: "done".into(),
                latest_step_kind: crate::models::default_step_kind(),
                final_summary: Some("implemented".into()),
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 1,
                diff_additions: 1,
                diff_deletions: 0,
                team_id: None,
                member_name: String::new(),
                verify_retries_used: 0,
                inherit_workdir_from: None,
                workflow_run_id: None,
                workflow_step_id: None,
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };
            db.insert_task(&task).unwrap();
            task
        };

        // 1. Milestone: auto-verifies, creates green receipt, does NOT auto-merge (worktree kept!)
        db.upsert_project(&Project {
            id: "proj-ptg".into(),
            name: proj_name.clone(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("test -f milestone.txt".into()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();

        let ms_task = make_wt_task("proj-ptg", "Milestone feature", "milestone.txt");
        orch.run_post_task_governance_and_notify(ms_task.clone(), "done".into(), false)
            .await;

        let ms_receipts = orch.list_task_verifications(&ms_task.id).unwrap();
        assert_eq!(ms_receipts.len(), 1);
        assert!(ms_receipts[0].passed);
        assert!(
            std::path::Path::new(&ms_task.workdir).exists(),
            "Milestone mode must keep worktree for delivery gate instead of auto-merging"
        );
        assert!(!repo_dir.join("milestone.txt").exists());
        let _ = git::cleanup_worktree(&repo_str, &ms_task.workdir, ms_task.branch_name.as_deref(), true);

        // 2. HandsFree: auto-verifies AND auto-delivers (merges to main, cleans worktree, archives)
        db.update_project_autonomy_config(
            "proj-ptg",
            Some("test -f handsfree.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::HandsFree),
        )
        .unwrap();

        let hf_task = make_wt_task("proj-ptg", "HandsFree feature", "handsfree.txt");
        orch.run_post_task_governance_and_notify(hf_task.clone(), "done".into(), false)
            .await;

        let hf_receipts = orch.list_task_verifications(&hf_task.id).unwrap();
        assert_eq!(hf_receipts.len(), 1);
        assert!(hf_receipts[0].passed);
        assert!(repo_dir.join("handsfree.txt").exists());
        assert!(!std::path::Path::new(&hf_task.workdir).exists());
        assert_eq!(db.get_task(&hf_task.id).unwrap().unwrap().status, "archived");

        // 3. Supervised: skips verification & delivery completely
        db.update_project_autonomy_config(
            "proj-ptg",
            Some("test -f supervised.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            Some(AutonomyLevel::Supervised),
        )
        .unwrap();
        let sup_task = make_wt_task("proj-ptg", "Supervised feature", "supervised.txt");
        orch.run_post_task_governance_and_notify(sup_task.clone(), "done".into(), false)
            .await;
        assert!(orch.list_task_verifications(&sup_task.id).unwrap().is_empty());
        assert!(std::path::Path::new(&sup_task.workdir).exists());
        let _ = git::cleanup_worktree(&repo_str, &sup_task.workdir, sup_task.branch_name.as_deref(), true);

        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&db_dir);
    }
}
