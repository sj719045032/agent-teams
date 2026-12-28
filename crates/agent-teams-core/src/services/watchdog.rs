//! Background stall watchdog monitoring running tasks for silent hangs
//! and orphaned/long-running in-flight tool calls.

use crate::i18n;
use crate::orchestrator::Orchestrator;
use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use crate::worker::provider::truncate_hint;
use crate::worker::WorkerRuntimeActivity;
use chrono::Utc;
use std::collections::HashSet;
use std::sync::Arc;

/// Minimum silent duration before a long-running in-flight tool triggers a stall warning
/// at `effective_threshold` (avoids false alarms when the worker is actively progressing
/// on other steps while a background command is open; tools exceeding `2 * effective_threshold`
/// are always flagged).
pub(crate) const STALL_TOOL_QUIET_GRACE_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StallReason {
    SilentInactivity {
        silent_ms: i64,
    },
    StalledBackgroundTool {
        tool_name: String,
        title: String,
        tool_elapsed_ms: i64,
        silent_ms: i64,
        prose_flushed_after_tool: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StallFinding {
    pub reason: StallReason,
    pub effective_threshold_ms: i64,
}

/// Pure, deterministic stall evaluator for a single running task.
///
/// Checks both:
/// 1. In-flight active tool duration (`now_ms - tool.started_at_ms >= effective_threshold`)
///    when the task is quiet (`>= 60s`), parked after flushing prose, or over `2x` threshold —
///    catching orphaned background commands even when intermediate prose bumped `last_activity_at`.
/// 2. Classic silent inactivity (`now_ms - last_activity_at >= effective_threshold`).
pub(crate) fn evaluate_task_stall(
    latest_step_text: &str,
    last_activity_at: i64,
    runtime_activity: Option<&WorkerRuntimeActivity>,
    threshold_ms: i64,
    now_ms: i64,
) -> Option<StallFinding> {
    let is_swarm_wait = latest_step_text.contains("等待团队")
        || latest_step_text.contains("Swarm")
        || latest_step_text.contains("swarm_wait");
    let effective_threshold = if is_swarm_wait {
        threshold_ms.saturating_mul(3)
    } else {
        threshold_ms
    };
    let silent_ms = (now_ms - last_activity_at).max(0);

    if let Some(activity) = runtime_activity {
        if let Some(oldest_tool) = activity
            .active_tools
            .iter()
            .min_by_key(|t| t.started_at_ms)
        {
            let tool_elapsed_ms = (now_ms - oldest_tool.started_at_ms).max(0);
            let prose_flushed_after_tool = activity
                .last_prose_flushed_at_ms
                .map(|ts| ts >= oldest_tool.started_at_ms)
                .unwrap_or(false);
            let tool_exceeded = tool_elapsed_ms >= effective_threshold;
            let quiet_enough = silent_ms >= STALL_TOOL_QUIET_GRACE_MS
                || prose_flushed_after_tool
                || tool_elapsed_ms >= effective_threshold.saturating_mul(2);

            if tool_exceeded && quiet_enough {
                return Some(StallFinding {
                    reason: StallReason::StalledBackgroundTool {
                        tool_name: oldest_tool.tool_name.clone(),
                        title: oldest_tool.title.clone(),
                        tool_elapsed_ms,
                        silent_ms,
                        prose_flushed_after_tool,
                    },
                    effective_threshold_ms: effective_threshold,
                });
            }
        }
    }

    if silent_ms >= effective_threshold {
        return Some(StallFinding {
            reason: StallReason::SilentInactivity { silent_ms },
            effective_threshold_ms: effective_threshold,
        });
    }

    None
}

/// Formats `(master_callback_detail, drawer_alert_text, native_notification_detail)`.
pub(crate) fn format_stall_messages(
    finding: &StallFinding,
    latest_step_text: &str,
    loc: i18n::Locale,
) -> (String, String, String) {
    match &finding.reason {
        StallReason::StalledBackgroundTool {
            tool_name,
            title,
            tool_elapsed_ms,
            silent_ms,
            prose_flushed_after_tool,
        } => {
            let tool_mins = (tool_elapsed_ms / 60_000).max(1);
            let silent_mins = silent_ms / 60_000;
            let tool_desc = if title.trim().is_empty() {
                tool_name.clone()
            } else {
                truncate_hint(title.trim(), 120)
            };
            let master_detail = if *prose_flushed_after_tool {
                format!(
                    "该任务已输出结论并静默 {} 分钟，但更早启动的后台命令（{}，已运行 {} 分钟）仍未退出导致进程阻塞。若确认输出结论已完整，可建议用户停止任务以保留现有结果。",
                    silent_mins, tool_desc, tool_mins
                )
            } else {
                format!(
                    "该任务中的后台命令（{}）已连续运行 {} 分钟未完成（最近 {} 分钟无新进展），可能卡在慢速全盘搜索或外部依赖上。",
                    tool_desc, tool_mins, silent_mins
                )
            };
            let drawer_alert = match loc {
                i18n::Locale::ZhCn => {
                    if *prose_flushed_after_tool {
                        format!(
                            "**疑似卡在后台命令**：子 Agent 已输出结论并静默 {} 分钟，但更早启动的 `{}` 已运行 **{} 分钟** 仍未退出，导致回合无法自动结束。若上方结论已完整，可直接点击「停止」保留当前结果。",
                            silent_mins, tool_desc, tool_mins
                        )
                    } else {
                        format!(
                            "**疑似卡在后台命令**：`{}` 已连续运行 **{} 分钟** 仍未完成（最近 {} 分钟无新进展），可能卡在慢速搜索或外部依赖上。",
                            tool_desc, tool_mins, silent_mins
                        )
                    }
                }
                i18n::Locale::EnUs => {
                    if *prose_flushed_after_tool {
                        format!(
                            "**Possible background command hang**: the worker has been quiet for {}m after outputting results, while an earlier `{}` has been running for **{}m** without exiting. If the output above is complete, you can Stop safely to keep it.",
                            silent_mins, tool_desc, tool_mins
                        )
                    } else {
                        format!(
                            "**Possible background command hang**: `{}` has been running for **{}m** without finishing (quiet for {}m). It may be stuck on a slow search or external dependency.",
                            tool_desc, tool_mins, silent_mins
                        )
                    }
                }
            };
            let notif_detail = match loc {
                i18n::Locale::ZhCn => format!("后台命令已运行 {} 分钟未退出", tool_mins),
                i18n::Locale::EnUs => format!("Background tool stuck for {}m", tool_mins),
            };
            (master_detail, drawer_alert, notif_detail)
        }
        StallReason::SilentInactivity { silent_ms } => {
            let mins = (silent_ms / 60_000).max(1);
            let master_detail = format!(
                "该任务已连续 {} 分钟没有新步骤输出（最后状态：{}），可能卡在长命令或外部依赖上。",
                mins, latest_step_text
            );
            let drawer_alert = match loc {
                i18n::Locale::ZhCn => format!(
                    "**疑似静默卡住**：该任务已连续 **{} 分钟** 无新步骤输出（最后状态：{}），可能卡在长命令或外部依赖上。",
                    mins, latest_step_text
                ),
                i18n::Locale::EnUs => format!(
                    "**Possible silent stall**: no new output for **{}m** (last state: {}). The worker may be stuck on a long command or external dependency.",
                    mins, latest_step_text
                ),
            };
            let notif_detail = match loc {
                i18n::Locale::ZhCn => format!("已 {} 分钟无新进展", mins),
                i18n::Locale::EnUs => format!("No output for {}m", mins),
            };
            (master_detail, drawer_alert, notif_detail)
        }
    }
}

impl Orchestrator {
    pub(crate) async fn run_stall_watchdog(self: Arc<Self>) {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            let settings = self.db.load_settings().ok();
            let timeout_mins = settings
                .as_ref()
                .map(|s| s.stall_timeout_minutes)
                .unwrap_or(8)
                .max(1);
            let loc = i18n::normalize_locale(
                settings
                    .as_ref()
                    .map(|s| s.language.as_str())
                    .unwrap_or_default(),
            );
            let threshold_ms = timeout_mins * 60 * 1000;
            let now = Utc::now().timestamp_millis();

            if let Ok(tasks) = self.db.list_tasks(false) {
                let mut to_notify = Vec::new();
                {
                    let mut notified = self
                        .stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let active_ids: HashSet<String> = tasks
                        .iter()
                        .filter(|t| t.status == "running")
                        .map(|t| t.id.clone())
                        .collect();
                    notified.retain(|id| active_ids.contains(id));

                    for t in tasks {
                        if t.status == "running" && !notified.contains(&t.id) {
                            let runtime_activity = self.workers.runtime_activity(&t.id);
                            if let Some(finding) = evaluate_task_stall(
                                &t.latest_step_text,
                                t.last_activity_at,
                                runtime_activity.as_ref(),
                                threshold_ms,
                                now,
                            ) {
                                notified.insert(t.id.clone());
                                to_notify.push((t, finding));
                            }
                        }
                    }
                }

                for (t, finding) in to_notify {
                    let (detail, drawer_alert, stall_detail) =
                        format_stall_messages(&finding, &t.latest_step_text, loc);
                    if let Ok(ev) = self.db.append_task_event(
                        &t.id,
                        "stall_warning",
                        None,
                        Some("stall_warning"),
                        &drawer_alert,
                    ) {
                        self.emit_event("task-event", ev);
                    }
                    let notif = i18n::notification_text_with_detail(
                        "stalled",
                        &t.project_name,
                        &t.title,
                        Some(&stall_detail),
                        loc,
                    );
                    self.send_native_notification(&notif.title, &notif.body);
                    let _ = self.system_callback_tx.send(CallbackSignal::Event(
                        SystemCallbackEvent {
                            task_id: t.id,
                            project_name: t.project_name,
                            task_title: t.title,
                            kind: "stalled".to_string(),
                            detail,
                        },
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::ActiveToolCall;

    const MIN_MS: i64 = 60_000;

    #[test]
    fn test_evaluate_task_stall_detects_orphaned_background_tool_after_prose_flush() {
        // Reproduces the real incident:
        // - 21:47:47 (t=0): subagent starts `grep -rn ... crates/ src-tauri/`
        // - 21:51:08 (t=3m21s): parent finishes full report; idle flush bumps last_activity_at
        // - 21:55:47 (t=8m00s): silent_ms is only 4m39s (< 8m), BUT background grep reached 8m!
        let t0 = 1_700_000_000_000_i64;
        let prose_flushed_at = t0 + 201_000;
        let now = t0 + 8 * MIN_MS;

        let activity = WorkerRuntimeActivity {
            active_tools: vec![ActiveToolCall {
                call_id: "call_grep".to_string(),
                tool_name: "run_command".to_string(),
                title: "grep -rn \"task-stream\" crates/ src-tauri/".to_string(),
                started_at_ms: t0,
            }],
            last_prose_flushed_at_ms: Some(prose_flushed_at),
        };

        let finding = evaluate_task_stall(
            "已完成全面排查与性能评估",
            prose_flushed_at,
            Some(&activity),
            8 * MIN_MS,
            now,
        )
        .expect("should detect orphaned background tool once tool runtime reaches 8m");

        assert_eq!(
            finding.reason,
            StallReason::StalledBackgroundTool {
                tool_name: "run_command".to_string(),
                title: "grep -rn \"task-stream\" crates/ src-tauri/".to_string(),
                tool_elapsed_ms: 8 * MIN_MS,
                silent_ms: now - prose_flushed_at,
                prose_flushed_after_tool: true,
            }
        );

        let (master_msg, drawer_msg, notif_msg) =
            format_stall_messages(&finding, "已完成全面排查与性能评估", i18n::Locale::ZhCn);
        assert!(master_msg.contains("grep -rn"));
        assert!(master_msg.contains("已运行 8 分钟"));
        assert!(drawer_msg.contains("停止"));
        assert!(notif_msg.contains("8 分钟"));
    }

    #[test]
    fn test_evaluate_task_stall_does_not_false_alarm_while_worker_is_actively_progressing() {
        let t0 = 1_700_000_000_000_i64;
        let now = t0 + 8 * MIN_MS + 10_000;
        // Worker emitted another step 15 seconds ago (not quiet, no prose flush)
        let recent_activity_at = now - 15_000;

        let activity = WorkerRuntimeActivity {
            active_tools: vec![ActiveToolCall {
                call_id: "call_1".to_string(),
                tool_name: "run_command".to_string(),
                title: "cargo watch".to_string(),
                started_at_ms: t0,
            }],
            last_prose_flushed_at_ms: None,
        };

        assert!(
            evaluate_task_stall(
                "读取文件: src/App.tsx",
                recent_activity_at,
                Some(&activity),
                8 * MIN_MS,
                now,
            )
            .is_none(),
            "active worker progressing within 60s should not trigger tool stall at 1x threshold"
        );

        // Once the same unfinished tool exceeds 2x threshold, flag even with recent chatter
        let very_late = t0 + 16 * MIN_MS;
        let finding = evaluate_task_stall(
            "读取文件: src/App.tsx",
            very_late - 10_000,
            Some(&activity),
            8 * MIN_MS,
            very_late,
        );
        assert!(matches!(
            finding.map(|f| f.reason),
            Some(StallReason::StalledBackgroundTool { .. })
        ));
    }

    #[test]
    fn test_evaluate_task_stall_respects_classic_silent_inactivity_and_swarm_multiplier() {
        let t0 = 1_700_000_000_000_i64;
        // Under 8m -> None
        assert!(evaluate_task_stall("执行命令: cargo test", t0, None, 8 * MIN_MS, t0 + 7 * MIN_MS).is_none());
        // At 8m -> SilentInactivity
        let finding = evaluate_task_stall("执行命令: cargo test", t0, None, 8 * MIN_MS, t0 + 8 * MIN_MS)
            .expect("should trigger silent inactivity at 8m");
        assert_eq!(
            finding.reason,
            StallReason::SilentInactivity {
                silent_ms: 8 * MIN_MS
            }
        );
        // Swarm wait gets 3x multiplier (24m)
        assert!(
            evaluate_task_stall("等待团队成员回报", t0, None, 8 * MIN_MS, t0 + 20 * MIN_MS).is_none()
        );
        assert!(
            evaluate_task_stall("等待团队成员回报", t0, None, 8 * MIN_MS, t0 + 24 * MIN_MS).is_some()
        );
    }
}
