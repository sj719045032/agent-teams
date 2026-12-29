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
