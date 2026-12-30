//! Transient Master callback prompt assembly and post-task receipt / retry formatting.
//!
//! All prompts generated here are transient runtime payloads injected at CLI dispatch time
//! and NEVER persisted to SQLite (`AGENTS.md §1.3`).

use super::policy::{CallbackDirective, PassiveCallbackReason};
use crate::i18n::{normalize_locale, Locale};
use crate::models::{AutonomyLevel, WorkflowRun};
use crate::services::report_batch::SystemCallbackEvent;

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
                Locale::EnUs => format!(
                    "[Post-Task Verification & Delivery Receipt]\n{}\n\n",
                    items.join("\n")
                ),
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
            "[系统回调 · 自动续推已达熔断上限 ({}/{}) — 无需调用任何工具：2~3 句说明阶段成果、暂停原因与建议下一步（禁 <ui_cards>、禁暴露内部工具/字段名），末尾附 <next_actions>]\n\n",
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
            "[System Callback · Autonomous hop limit reached ({}/{}) — no tool calls: in 2–3 sentences summarize progress, pause reason, and next steps (no <ui_cards>, no internal tool/field names); append <next_actions>]\n\n",
            hops_used, max_hops
        ),
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::ZhCn) if is_multi_batch => {
            String::from(
                "[同批后台任务完成汇总 — 无需调用任何工具：1 句总览 + 每任务 1 行精炼结论（≤40字/条，禁长日志与 <ui_cards>、禁暴露内部工具/字段名），末尾附 <next_actions>]\n\n",
            )
        }
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::EnUs) if is_multi_batch => {
            String::from(
                "[Batch Task Summary — no tool calls: 1 summary sentence + 1 crisp line per task (no log walls, no <ui_cards>, no internal tool/field names); append <next_actions>]\n\n",
            )
        }
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::ZhCn) => String::from(
            "[系统回调 — 无需调用任何工具：2~3 句说明结果/报错与建议下一步（禁长日志与 <ui_cards>、禁暴露内部工具/字段名），末尾附 <next_actions>]\n\n",
        ),
        (CallbackDirective::PassiveSummaryOnly { .. }, Locale::EnUs) => String::from(
            "[System Callback — no tool calls: in 2–3 sentences explain outcome/error and next step (no log walls, no <ui_cards>, no internal tool/field names); append <next_actions>]\n\n",
        ),
        (
            CallbackDirective::AutonomousContinue {
                hop_number,
                max_hops,
                autonomy: AutonomyLevel::HandsFree,
            },
            Locale::ZhCn,
        ) => format!(
            "[系统回调 · HandsFree 全自动续推已授权（第 {}/{} 跳）— 结合原始诉求、[待衔接目标]、[活跃工作流]与[回执]决策：\n\
             - 仍有未完成步骤时立即调编排工具衔接（勿重复回执中已完成的合并/清理；需等新任务时续填 `continuation_goal`），1~2 句自然语言简报（禁 <ui_cards>）；\n\
             - 目标已达成或遇歧义/不可逆风险时勿强行调工具，2~3 句总结并附 <next_actions>；严禁修改控制面配置或绕过不可逆闸门。]\n\n",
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
            "[System Callback · HandsFree autonomous continuation (hop {}/{}) — Act based on user goal, pending continuation, active workflow, and receipt:\n\
             - If steps remain, invoke orchestration tools now (do NOT repeat completed merge/cleanup; keep `continuation_goal` if waiting on new work) and report in 1–2 sentences (no <ui_cards>);\n\
             - If complete or blocked by ambiguity/irreversible risk, skip tools and summarize in 2–3 sentences with <next_actions>; never alter control-plane settings or bypass irreversible gates.]\n\n",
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
            "[系统回调 · Milestone 自主续推已授权（第 {}/{} 跳）— 结合阶段结果、[待衔接目标]与工作流决策：\n\
             - 仍有明确中间阶段（非终局交付/闸门）时调编排工具推进，1~2 句简报（禁 <ui_cards>）；\n\
             - 已达终局交付确认点、目标完成或遇歧义/不可逆风险时停下，2~3 句总结并附 <next_actions>；严禁修改控制面配置或绕过不可逆闸门。]\n\n",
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
            "[System Callback · Milestone autonomous continuation (hop {}/{}) — Decide from stage result, pending continuation, and workflow:\n\
             - If a clear intermediate stage remains (non-gate, non-final delivery), invoke orchestration tools now and report in 1–2 sentences (no <ui_cards>);\n\
             - At final delivery gate, completion, or ambiguity/irreversible risk, stop and summarize in 2–3 sentences with <next_actions>; never alter control-plane settings or bypass irreversible gates.]\n\n",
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

pub(super) fn format_workflow_run_summary(run: &WorkflowRun) -> String {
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

pub(super) fn format_post_task_outcome_note(
    ev: &SystemCallbackEvent,
    locale: Locale,
) -> Option<String> {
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
                Locale::ZhCn => {
                    "系统已按项目交付策略自动完成合入/清理或提 PR（请勿重复合并）".to_string()
                }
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

pub(super) fn build_verify_retry_prompt(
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

/// Builds a transient runtime prompt for bounded remote PR CI failure self-healing.
/// Never persisted to SQLite (`AGENTS.md §1.3`) and never bypasses `VerificationReceipt` gating.
pub(super) fn build_ci_self_heal_prompt(
    pr_url: Option<&str>,
    head_sha: &str,
    failed_checks: &[String],
    attempt: u8,
    max_retries: u8,
    failure_summary: &str,
    verify_command: Option<&str>,
) -> String {
    let short_sha: String = head_sha.trim().chars().take(8).collect();
    let pr_line = pr_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|u| format!("关联 PR：{}\n", u))
        .unwrap_or_default();
    let sha_line = if short_sha.is_empty() {
        String::new()
    } else {
        format!("失败提交：`{}`\n", short_sha)
    };
    let checks_line = if failed_checks.is_empty() {
        String::new()
    } else {
        format!("失败检查项：{}\n", failed_checks.join("、"))
    };
    let verify_line = verify_command
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|cmd| {
            format!(
                "修复完成后请在本 Worktree 中运行本地验证门禁（`{}`）确认通过；系统将重新签发绑定当前工作区树哈希的验证凭证后再走后续交付流程，严禁跳过验证。",
                cmd
            )
        })
        .unwrap_or_else(|| {
            "修复完成后请在本 Worktree 中复跑相关测试确认通过，确保改动干净且符合原有需求。"
                .to_string()
        });
    let preview: String = failure_summary.trim().chars().take(2000).collect();
    format!(
        "远端 PR CI 检查未通过（自动自愈第 {}/{} 次重试）。\n\
         {}{}{}\
         失败摘要与日志尾部：\n```\n{}\n```\n\
         请直接定位并修复上述 CI 失败根因，{}",
        attempt, max_retries, pr_line, sha_line, checks_line, preview, verify_line
    )
}

#[cfg(test)]
mod tests {
    use super::super::engine::MasterContinuationEngine;
    use super::super::policy::CallbackContinuationContext;
    use super::*;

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
}
