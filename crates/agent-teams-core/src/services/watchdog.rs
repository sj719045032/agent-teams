//! Background stall watchdog monitoring running tasks for silent hangs
//! and orphaned/long-running in-flight tool calls.

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::models::TaskStatus;
use crate::services::approval_service::ApprovalService;
use crate::services::continuation_service::{ContinuationService, MasterContinuationEngine};
use crate::services::delivery_service::DeliveryRuntime;
use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use crate::services::send_native_notification_if_enabled;
use crate::services::task_service::TaskService;
use crate::services::team_service::TeamService;
use crate::worker::provider::truncate_hint;
use crate::worker::{WorkerPool, WorkerRuntimeActivity};
use chrono::Utc;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Minimum silent duration before a long-running in-flight tool triggers a stall warning
/// at `effective_threshold` (avoids false alarms when the worker is actively progressing
/// on other steps while a background command is open; tools exceeding `2 * effective_threshold`
/// are always flagged).
pub(crate) const STALL_TOOL_QUIET_GRACE_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StallReason {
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
pub struct StallFinding {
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
pub fn evaluate_task_stall(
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

/// Explicit dependency bundle for constructing [`WatchdogService`].
pub struct WatchdogServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub workers: Arc<WorkerPool>,
    pub continuation: Arc<MasterContinuationEngine>,
    pub stalled_notified: Arc<Mutex<HashSet<String>>>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub approval_service: Arc<ApprovalService>,
    pub task_service: Arc<TaskService>,
    pub team_service: Arc<TeamService>,
    pub continuation_service: Arc<ContinuationService>,
}

/// Background stall watchdog & safe stalled-tool auto-settlement service (`WatchdogService`).
pub struct WatchdogService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    workers: Arc<WorkerPool>,
    continuation: Arc<MasterContinuationEngine>,
    stalled_notified: Arc<Mutex<HashSet<String>>>,
    system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    approval_service: Arc<ApprovalService>,
    task_service: Arc<TaskService>,
    team_service: Arc<TeamService>,
    continuation_service: Arc<ContinuationService>,
}

impl WatchdogService {
    pub fn new(deps: WatchdogServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            workers: deps.workers,
            continuation: deps.continuation,
            stalled_notified: deps.stalled_notified,
            system_callback_tx: deps.system_callback_tx,
            approval_service: deps.approval_service,
            task_service: deps.task_service,
            team_service: deps.team_service,
            continuation_service: deps.continuation_service,
        }
    }

    /// Deterministic safe auto-settlement for a running task whose worker already flushed
    /// its final prose conclusion (`prose_flushed_after_tool == true`) while an orphaned
    /// background command remains open, provided `settings.auto_settle_stalled_tools == true`.
    ///
    /// - Returns `Ok(false)` (warning-only) when `prose_flushed_after_tool == false`,
    ///   when the stall is plain `SilentInactivity`, when `auto_settle_stalled_tools == false`,
    ///   or when the task is no longer `running`.
    /// - When settled (`Ok(true)`): cleanly detaches & stops the stuck worker process group
    ///   without losing the flushed prose summary, persists a clean `task_events` record
    ///   (`event_type = "auto_settle"`), writes an `audit_logs` entry, marks the task `done`,
    ///   and triggers normal terminal-state promotion / team reconciliation.
    pub fn try_auto_settle_stalled_tool(
        &self,
        task_id: &str,
        finding: &StallFinding,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
    ) -> Result<bool, String> {
        let (tool_name, title, tool_elapsed_ms) = match &finding.reason {
            StallReason::StalledBackgroundTool {
                tool_name,
                title,
                tool_elapsed_ms,
                prose_flushed_after_tool: true,
                ..
            } => (tool_name.as_str(), title.as_str(), *tool_elapsed_ms),
            _ => return Ok(false),
        };

        let settings = self
            .db
            .load_settings()
            .map_err(|e| format!("读取设置失败: {}", e))?;
        if !settings.auto_settle_stalled_tools {
            return Ok(false);
        }

        let Some(task) = self
            .db
            .get_task(task_id)
            .map_err(|e| format!("读取任务失败: {}", e))?
        else {
            return Ok(false);
        };
        if !task.has_status(TaskStatus::Running) {
            return Ok(false);
        }

        // Resolve the best flushed prose summary BEFORE stopping the worker.
        let mut preserved_summary = String::new();
        if let Ok(events) = self.db.list_task_events(task_id, 60) {
            for ev in events.iter().rev() {
                if (ev.step_type.as_deref() == Some("agent_response")
                    || ev.event_type == TaskStatus::Done.as_str())
                    && !ev.content.trim().is_empty()
                {
                    preserved_summary = ev.content.trim().to_string();
                    break;
                }
            }
        }
        if preserved_summary.is_empty() {
            if let Some(s) = task
                .final_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                preserved_summary = s.to_string();
            } else {
                preserved_summary = task.latest_step_text.trim().to_string();
            }
        }

        // Hold an overlap in-flight settlement reference BEFORE detaching the worker so
        // concurrent `attach_continuation_goal` calls never observe a race gap.
        let _settlement_handoff_guard = task
            .team_id
            .is_none()
            .then(|| self.continuation.guard_settlement_in_flight(task_id));

        // Detach & stop the stuck worker run BEFORE writing `done` so late WorkerEvent::Stopped
        // cannot race and overwrite `done` with `stopped`.
        self.approval_service.cancel_for_task(task_id);
        self.task_service.detach_and_stop_task_worker(task_id);
        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.task_service.remove_queued_launch(task_id);

        // Best-effort refresh of git diff stats for writable tasks.
        if task.tracks_code_diff() {
            if let Ok(diff) = crate::git::get_diff(
                &task.workdir,
                task.base_branch.as_deref(),
                &task.isolation_type,
            ) {
                let _ = self.db.update_task_diff_stats(
                    task_id,
                    diff.files.len() as i64,
                    diff.total_additions,
                    diff.total_deletions,
                );
            }
        }

        let loc = i18n::normalize_locale(&settings.language);
        let tool_mins = (tool_elapsed_ms / 60_000).max(1);
        let tool_desc = if title.trim().is_empty() {
            tool_name.to_string()
        } else {
            truncate_hint(title.trim(), 120)
        };

        let step_text = "已完成，待验收（已自动收口阻塞后台命令）";
        let status_updated = self
            .db
            .update_task_status_if(
                task_id,
                &[TaskStatus::Running.as_str(), TaskStatus::WaitingInput.as_str()],
                TaskStatus::Done.as_str(),
                Some(step_text),
                Some(&preserved_summary),
                None,
                None,
            )
            .map_err(|e| format!("更新任务状态失败: {}", e))?;
        if !status_updated {
            return Ok(false);
        }

        let event_content = match loc {
            i18n::Locale::ZhCn => format!(
                "已自动安全收口卡死的后台命令（`{}`，已运行 {} 分钟），已保留完整输出结论并将任务标记为完成。",
                tool_desc, tool_mins
            ),
            i18n::Locale::EnUs => format!(
                "Automatically settled stalled background command (`{}`, running for {}m) while preserving the flushed summary and marking the task done.",
                tool_desc, tool_mins
            ),
        };
        if let Ok(ev) = self.db.append_task_event(
            task_id,
            "auto_settle",
            None,
            Some("watchdog_auto_settle"),
            &event_content,
        ) {
            emit_serialized(self.host.as_ref(), "task-event", &ev);
        }

        let _ = self.db.record_audit_log(
            Some(task_id),
            "watchdog_auto_settle",
            &tool_desc,
            "auto_settled",
            &format!(
                "tool={} elapsed_ms={} summary_len={}",
                tool_name,
                tool_elapsed_ms,
                preserved_summary.len()
            ),
        );

        let elapsed_str = tool_elapsed_ms.to_string();
        logging::info_fields(
            "watchdog",
            "stalled_tool_auto_settled",
            &[
                ("task_id", task_id),
                ("tool", tool_name),
                ("elapsed_ms", &elapsed_str),
            ],
        );
        self.task_service.record_task_stall(task_id, true);

        self.task_service.emit_tasks_changed();
        let updated_task = self.db.get_task(task_id).ok().flatten();
        let promoted_downstream = self.task_service.on_task_terminal_state(
            updated_task.as_ref().or(Some(&task)),
            task_id,
            TaskStatus::Done.as_str(),
            None,
            true,
        );

        if let Some(tid) = updated_task.as_ref().and_then(|t| t.team_id.as_deref()) {
            self.team_service.emit_teams_changed();
            self.team_service.check_pending_team_mentions_on_idle(task_id);
            self.team_service
                .reconcile_team_lifecycle(tid, delivery_runtime);
        } else if let Some(t) = updated_task {
            let notif = i18n::notification_text_with_detail(
                TaskStatus::Done.as_str(),
                &t.project_name,
                &t.title,
                Some(&event_content),
                loc,
            );
            send_native_notification_if_enabled(
                &self.db,
                self.host.as_ref(),
                &notif.title,
                &notif.body,
            );
            let summary_preview: String = preserved_summary.chars().take(1800).collect();
            let base_detail = format!(
                "状态: done（自动收口阻塞后台命令: {}）\n子 Agent 输出摘要:\n{}",
                tool_desc, summary_preview
            );
            self.continuation_service
                .spawn_post_task_governance_and_notify(
                    delivery_runtime,
                    t,
                    base_detail,
                    promoted_downstream,
                );
        }

        Ok(true)
    }

    pub(crate) async fn run_stall_watchdog(
        self: Arc<Self>,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
    ) {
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
                        .filter(|t| t.has_status(TaskStatus::Running))
                        .map(|t| t.id.clone())
                        .collect();
                    notified.retain(|id| active_ids.contains(id));

                    for t in tasks {
                        if t.has_status(TaskStatus::Running) && !notified.contains(&t.id) {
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
                    if self
                        .try_auto_settle_stalled_tool(&t.id, &finding, Arc::clone(&delivery_runtime))
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    self.task_service.record_task_stall(&t.id, false);
                    let stall_kind = match &finding.reason {
                        StallReason::SilentInactivity { .. } => "silent_inactivity",
                        StallReason::StalledBackgroundTool { .. } => "stalled_background_tool",
                    };
                    let thresh_str = finding.effective_threshold_ms.to_string();
                    logging::warn_fields(
                        "watchdog",
                        "task_stalled",
                        &[
                            ("task_id", &t.id),
                            ("project_id", &t.project_id),
                            ("kind", stall_kind),
                            ("threshold_ms", &thresh_str),
                        ],
                    );
                    let (detail, drawer_alert, stall_detail) =
                        format_stall_messages(&finding, &t.latest_step_text, loc);
                    if let Ok(ev) = self.db.append_task_event(
                        &t.id,
                        "stall_warning",
                        None,
                        Some("stall_warning"),
                        &drawer_alert,
                    ) {
                        emit_serialized(self.host.as_ref(), "task-event", &ev);
                    }
                    let notif = i18n::notification_text_with_detail(
                        "stalled",
                        &t.project_name,
                        &t.title,
                        Some(&stall_detail),
                        loc,
                    );
                    send_native_notification_if_enabled(
                        &self.db,
                        self.host.as_ref(),
                        &notif.title,
                        &notif.body,
                    );
                    let _ = self.system_callback_tx.send(CallbackSignal::Event(
                        SystemCallbackEvent::new(
                            t.id,
                            t.project_name,
                            t.title,
                            "stalled",
                            detail,
                        )
                        .with_project_id(t.project_id)
                        .with_workflow(t.workflow_run_id, t.workflow_step_id),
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

    #[tokio::test]
    async fn test_try_auto_settle_stalled_tool_settles_when_prose_flushed_and_guards_otherwise() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::{DeliveryPolicy, Project, Task};
        use crate::orchestrator::Orchestrator;
        use tokio::sync::oneshot;
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!("baton-watchdog-settle-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-wd".into(),
            name: "wd-demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let mk_running_task = |id: &str| Task {
            id: id.into(),
            project_id: "proj-wd".into(),
            project_name: "wd-demo".into(),
            title: "Long grep task".into(),
            prompt: "audit repo".into(),
            status: "running".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "正在等待后台命令结束".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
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

        // Case 1: prose_flushed_after_tool == false -> warning-only, NOT settled
        db.insert_task(&mk_running_task("wd-task-no-prose")).unwrap();
        let finding_no_prose = StallFinding {
            reason: StallReason::StalledBackgroundTool {
                tool_name: "run_command".into(),
                title: "grep -rn foo .".into(),
                tool_elapsed_ms: 8 * MIN_MS,
                silent_ms: 2 * MIN_MS,
                prose_flushed_after_tool: false,
            },
            effective_threshold_ms: 8 * MIN_MS,
        };
        assert!(!orch
            .try_auto_settle_stalled_tool("wd-task-no-prose", &finding_no_prose)
            .unwrap());
        assert_eq!(
            db.get_task("wd-task-no-prose").unwrap().unwrap().status,
            "running"
        );

        // Case 2: SilentInactivity -> warning-only, NOT settled
        let finding_silent = StallFinding {
            reason: StallReason::SilentInactivity {
                silent_ms: 9 * MIN_MS,
            },
            effective_threshold_ms: 8 * MIN_MS,
        };
        assert!(!orch
            .try_auto_settle_stalled_tool("wd-task-no-prose", &finding_silent)
            .unwrap());
        assert_eq!(
            db.get_task("wd-task-no-prose").unwrap().unwrap().status,
            "running"
        );

        // Case 3: prose_flushed_after_tool == true BUT auto_settle_stalled_tools == false -> NOT settled
        let mut settings = db.load_settings().unwrap();
        settings.auto_settle_stalled_tools = false;
        db.save_settings(&settings).unwrap();

        let finding_with_prose = StallFinding {
            reason: StallReason::StalledBackgroundTool {
                tool_name: "run_command".into(),
                title: "grep -rn \"task-stream\" crates/".into(),
                tool_elapsed_ms: 8 * MIN_MS,
                silent_ms: 4 * MIN_MS,
                prose_flushed_after_tool: true,
            },
            effective_threshold_ms: 8 * MIN_MS,
        };
        assert!(!orch
            .try_auto_settle_stalled_tool("wd-task-no-prose", &finding_with_prose)
            .unwrap());
        assert_eq!(
            db.get_task("wd-task-no-prose").unwrap().unwrap().status,
            "running"
        );

        // Case 4: prose_flushed_after_tool == true AND auto_settle_stalled_tools == true -> safely settles!
        settings.auto_settle_stalled_tools = true;
        db.save_settings(&settings).unwrap();

        db.insert_task(&mk_running_task("wd-task-settle")).unwrap();
        db.append_task_event(
            "wd-task-settle",
            "step",
            Some(1),
            Some("agent_response"),
            "完整排查结论：根因已定位在事件循环背压。",
        )
        .unwrap();
        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        let _run_id = orch
            .workers
            .start_new_run("wd-task-settle".to_string(), cancel_tx);

        assert!(orch
            .try_auto_settle_stalled_tool("wd-task-settle", &finding_with_prose)
            .unwrap());

        // Worker cancel signal was fired and run was detached
        assert!(cancel_rx.try_recv().is_ok());
        assert!(orch.workers.runtime_activity("wd-task-settle").is_none());

        // Task transitioned to `done` while preserving the flushed prose summary
        let settled = db.get_task("wd-task-settle").unwrap().unwrap();
        assert_eq!(settled.status, "done");
        assert_eq!(
            settled.final_summary.as_deref(),
            Some("完整排查结论：根因已定位在事件循环背压。")
        );

        // Clean `auto_settle` domain event recorded (zero XML tags)
        let events = db.list_task_events("wd-task-settle", 20).unwrap();
        let settle_ev = events
            .iter()
            .find(|e| e.event_type == "auto_settle")
            .expect("auto_settle task_event should be persisted");
        assert!(!settle_ev.content.contains("<TEAM_"));
        assert!(!settle_ev.content.contains("<LIVE_"));

        // Verify telemetry recorded the stall and auto-settlement accurately
        let summary = orch.get_telemetry_summary(None).unwrap();
        assert_eq!(summary.worker.total_runs, 1);
        assert_eq!(summary.worker.total_stalls, 1);
        assert_eq!(summary.worker.stalled_runs, 1);
        assert_eq!(summary.worker.auto_settled_runs, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
