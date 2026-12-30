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
use crate::worker::{ActiveToolCall, WorkerPool, WorkerRuntimeActivity};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Minimum silent duration before a long-running in-flight tool triggers a stall warning
/// at `effective_threshold` (avoids false alarms when the worker is actively progressing
/// on other steps or streaming output).
pub(crate) const STALL_TOOL_QUIET_GRACE_MS: i64 = 60_000;

/// Watchdog polling interval.
pub(crate) const WATCHDOG_TICK_INTERVAL_SECS: u64 = 30;
pub(crate) const WATCHDOG_TICK_INTERVAL_MS: i64 = (WATCHDOG_TICK_INTERVAL_SECS as i64) * 1000;

/// Wall-clock delta between consecutive 30s ticks larger than this indicates OS sleep,
/// App Nap, or host suspension rather than genuine task inactivity.
pub(crate) const WATCHDOG_SLEEP_GAP_THRESHOLD_MS: i64 = 90_000;

/// Minimum recovery grace period after a detected OS sleep/wake jump before flagging
/// pre-sleep tasks as stalled, giving network connections and CLI workers time to resume.
pub(crate) const WAKE_RECOVERY_GRACE_MS: i64 = 120_000;

/// Maximum age and entry count retained for recorded sleep intervals.
const SLEEP_HISTORY_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
const SLEEP_HISTORY_MAX_ENTRIES: usize = 16;

/// Minimum cooldown between repeated alerts for the same unchanged stall incident (5m),
/// preventing 30s callback/notification spam even with aggressive stall timeouts.
pub(crate) const STALL_ALERT_MIN_COOLDOWN_MS: i64 = 5 * 60_000;
/// Maximum exponential-backoff cooldown cap (60m).
pub(crate) const STALL_ALERT_MAX_COOLDOWN_MS: i64 = 60 * 60_000;
/// Maximum alerts emitted for a single unchanged stall incident before muting until recovery.
pub(crate) const STALL_ALERT_MAX_REPEATS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StallReason {
    SilentInactivity {
        silent_ms: i64,
        last_activity_at: i64,
    },
    StalledBackgroundTool {
        call_id: String,
        tool_name: String,
        title: String,
        started_at_ms: i64,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StallFingerprint {
    SilentInactivity {
        last_activity_at: i64,
    },
    BackgroundTool {
        call_id: String,
        started_at_ms: i64,
    },
}

impl StallFinding {
    pub fn fingerprint(&self) -> StallFingerprint {
        match &self.reason {
            StallReason::SilentInactivity {
                last_activity_at, ..
            } => StallFingerprint::SilentInactivity {
                last_activity_at: *last_activity_at,
            },
            StallReason::StalledBackgroundTool {
                call_id,
                started_at_ms,
                ..
            } => StallFingerprint::BackgroundTool {
                call_id: call_id.clone(),
                started_at_ms: *started_at_ms,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StallAlertRecord {
    pub fingerprint: StallFingerprint,
    pub first_alerted_at_ms: i64,
    pub last_alerted_at_ms: i64,
    pub alert_count: u32,
}

/// First-class per-task stall alert deduplication, exponential backoff cooldown,
/// and recovery reset tracker.
#[derive(Debug, Default)]
pub struct StallAlertTracker {
    records: Mutex<HashMap<String, StallAlertRecord>>,
}

impl StallAlertTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Computes exponential backoff cooldown before emitting alert `alert_count + 1`
    /// (`alert_count >= 1`): `min(max(effective_threshold_ms, 5m) * 2^(alert_count - 1), 60m)`.
    pub fn cooldown_ms(effective_threshold_ms: i64, alert_count: u32) -> i64 {
        let base = effective_threshold_ms.max(STALL_ALERT_MIN_COOLDOWN_MS);
        let shift = alert_count.saturating_sub(1).min(10);
        let factor = 1_i64 << shift;
        base.saturating_mul(factor).min(STALL_ALERT_MAX_COOLDOWN_MS)
    }

    /// Returns `true` and records the alert if `finding` should notify at `now_ms`,
    /// or `false` if deduplicated / still within cooldown / repeat cap reached.
    pub fn record_if_should_notify(
        &self,
        task_id: &str,
        finding: &StallFinding,
        now_ms: i64,
    ) -> bool {
        let fp = finding.fingerprint();
        let mut map = self.records.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get_mut(task_id) {
            if existing.fingerprint == fp {
                if existing.alert_count >= STALL_ALERT_MAX_REPEATS {
                    return false;
                }
                let required_cooldown =
                    Self::cooldown_ms(finding.effective_threshold_ms, existing.alert_count);
                if now_ms.saturating_sub(existing.last_alerted_at_ms) < required_cooldown {
                    return false;
                }
                existing.last_alerted_at_ms = now_ms;
                existing.alert_count = existing.alert_count.saturating_add(1);
                return true;
            }
            // Even if fingerprint changed without an intervening recovery, enforce at least
            // one base cooldown so oscillating states can never spam every 30 seconds.
            let min_gap = Self::cooldown_ms(finding.effective_threshold_ms, 1);
            if now_ms.saturating_sub(existing.last_alerted_at_ms) < min_gap {
                return false;
            }
        }

        map.insert(
            task_id.to_string(),
            StallAlertRecord {
                fingerprint: fp,
                first_alerted_at_ms: now_ms,
                last_alerted_at_ms: now_ms,
                alert_count: 1,
            },
        );
        true
    }

    /// Resets a task's stall alert state once genuine progress or recovery is observed:
    /// - For `SilentInactivity { last_activity_at }`: resets immediately when `activity_at_ms > last_activity_at`.
    /// - For `BackgroundTool { call_id, .. }`: resets immediately once `call_id` is no longer in `active_tools`.
    pub fn on_progress(
        &self,
        task_id: &str,
        activity_at_ms: i64,
        active_tools: Option<&[ActiveToolCall]>,
    ) -> bool {
        let mut map = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let should_clear = match map.get(task_id) {
            None => false,
            Some(rec) => match &rec.fingerprint {
                StallFingerprint::SilentInactivity { last_activity_at } => {
                    activity_at_ms > *last_activity_at
                }
                StallFingerprint::BackgroundTool {
                    call_id,
                    started_at_ms,
                } => match active_tools {
                    Some(tools) => !tools
                        .iter()
                        .any(|t| t.call_id == *call_id && t.started_at_ms == *started_at_ms),
                    None => true,
                },
            },
        };
        if should_clear {
            map.remove(task_id);
        }
        should_clear
    }

    /// Unconditionally clears a task's stall alert state (on terminal state, restart,
    /// stop, approval pause, auto-settlement, or explicit cleanup).
    pub fn clear(&self, task_id: &str) {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
    }

    pub fn retain_active(&self, active_ids: &HashSet<String>) {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id, _| active_ids.contains(id));
    }

    pub fn is_tracked(&self, task_id: &str) -> bool {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(task_id)
    }

    pub fn get_record(&self, task_id: &str) -> Option<StallAlertRecord> {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task_id)
            .cloned()
    }
}

/// Tracks watchdog wall-clock discontinuities caused by OS sleep / lid close / App Nap
/// so pre-sleep tasks are neither instantaneously flagged on wake nor charged for
/// time spent suspended.
#[derive(Debug, Clone, Default)]
pub struct WatchdogClockState {
    prev_tick_wall_ms: Option<i64>,
    pub last_wake_at_ms: Option<i64>,
    /// Recorded `(sleep_start_ms, sleep_end_ms)` intervals detected from wall-clock jumps.
    pub sleep_intervals: Vec<(i64, i64)>,
}

impl WatchdogClockState {
    /// Observes the current tick timestamp and returns `Some(sleep_gap_ms)` when a
    /// wall-clock suspension jump (`delta > WATCHDOG_SLEEP_GAP_THRESHOLD_MS`) occurred.
    pub fn observe_tick(&mut self, now_ms: i64) -> Option<i64> {
        let mut detected_gap = None;
        if let Some(prev) = self.prev_tick_wall_ms {
            let delta = now_ms - prev;
            if delta > WATCHDOG_SLEEP_GAP_THRESHOLD_MS {
                let sleep_start = prev.saturating_add(WATCHDOG_TICK_INTERVAL_MS).min(now_ms);
                let sleep_gap = (now_ms - sleep_start).max(0);
                if sleep_gap > 0 {
                    self.sleep_intervals.push((sleep_start, now_ms));
                    self.last_wake_at_ms = Some(now_ms);
                    detected_gap = Some(sleep_gap);
                }
            }
        }
        self.prev_tick_wall_ms = Some(now_ms);
        let cutoff = now_ms.saturating_sub(SLEEP_HISTORY_MAX_AGE_MS);
        self.sleep_intervals.retain(|&(_, end)| end >= cutoff);
        if self.sleep_intervals.len() > SLEEP_HISTORY_MAX_ENTRIES {
            let drain = self.sleep_intervals.len() - SLEEP_HISTORY_MAX_ENTRIES;
            self.sleep_intervals.drain(..drain);
        }
        detected_gap
    }

    /// Computes total milliseconds of recorded OS sleep overlapping `[since_ms, now_ms]`.
    pub fn sleep_overlap_ms(&self, since_ms: i64, now_ms: i64) -> i64 {
        if now_ms <= since_ms {
            return 0;
        }
        self.sleep_intervals.iter().fold(0_i64, |acc, &(s, e)| {
            let lo = s.max(since_ms);
            let hi = e.min(now_ms);
            acc.saturating_add((hi - lo).max(0))
        })
    }

    /// Returns `true` when a task whose latest activity happened before the most recent
    /// wake jump is still within the post-wake recovery grace window.
    pub fn is_in_wake_grace(
        &self,
        effective_last_activity_at: i64,
        effective_threshold_ms: i64,
        now_ms: i64,
    ) -> bool {
        let Some(wake_at) = self.last_wake_at_ms else {
            return false;
        };
        if effective_last_activity_at >= wake_at {
            return false;
        }
        let grace_ms = effective_threshold_ms.min(WAKE_RECOVERY_GRACE_MS);
        now_ms.saturating_sub(wake_at) < grace_ms
    }
}

/// Pure, deterministic stall evaluator for a single running task (without sleep history).
pub fn evaluate_task_stall(
    latest_step_text: &str,
    last_activity_at: i64,
    runtime_activity: Option<&WorkerRuntimeActivity>,
    threshold_ms: i64,
    now_ms: i64,
) -> Option<StallFinding> {
    evaluate_task_stall_with_clock(
        latest_step_text,
        last_activity_at,
        runtime_activity,
        threshold_ms,
        now_ms,
        None,
    )
}

/// Pure, deterministic stall evaluator for a single running task with optional OS sleep
/// jump awareness.
///
/// Checks both:
/// 1. In-flight active tool duration (`active_elapsed >= effective_threshold`) ONLY when
///    the task has actually gone quiet (`silent_ms >= STALL_TOOL_QUIET_GRACE_MS`) and is
///    not actively advancing through newer tool calls — preventing false positives while
///    the worker is producing new steps/output or right after an OS wake-up.
/// 2. Classic silent inactivity (`active_silent_ms >= effective_threshold`).
pub fn evaluate_task_stall_with_clock(
    latest_step_text: &str,
    last_activity_at: i64,
    runtime_activity: Option<&WorkerRuntimeActivity>,
    threshold_ms: i64,
    now_ms: i64,
    clock: Option<&WatchdogClockState>,
) -> Option<StallFinding> {
    let is_swarm_wait = latest_step_text.contains("等待团队")
        || latest_step_text.contains("Swarm")
        || latest_step_text.contains("swarm_wait");
    let effective_threshold = if is_swarm_wait {
        threshold_ms.saturating_mul(3)
    } else {
        threshold_ms
    };

    let effective_last_activity_at = runtime_activity
        .and_then(|a| a.last_activity_at_ms)
        .map(|ts| ts.max(last_activity_at))
        .unwrap_or(last_activity_at);

    if let Some(clk) = clock {
        if clk.is_in_wake_grace(effective_last_activity_at, effective_threshold, now_ms) {
            return None;
        }
    }

    let sleep_discount_activity = clock
        .map(|clk| clk.sleep_overlap_ms(effective_last_activity_at, now_ms))
        .unwrap_or(0);
    let silent_ms = (now_ms - effective_last_activity_at - sleep_discount_activity).max(0);

    if let Some(activity) = runtime_activity {
        if let Some(oldest_tool) = activity
            .active_tools
            .iter()
            .min_by_key(|t| t.started_at_ms)
        {
            let sleep_discount_tool = clock
                .map(|clk| clk.sleep_overlap_ms(oldest_tool.started_at_ms, now_ms))
                .unwrap_or(0);
            let tool_elapsed_ms =
                (now_ms - oldest_tool.started_at_ms - sleep_discount_tool).max(0);
            let prose_flushed_after_tool = activity
                .last_prose_flushed_at_ms
                .map(|ts| ts >= oldest_tool.started_at_ms)
                .unwrap_or(false);
            let had_newer_tool_activity = activity
                .last_tool_activity_at_ms
                .map(|ts| ts > oldest_tool.started_at_ms)
                .unwrap_or(false);

            let tool_exceeded = tool_elapsed_ms >= effective_threshold;
            let quiet_enough = silent_ms >= STALL_TOOL_QUIET_GRACE_MS;
            let not_masked_by_newer_tools = !had_newer_tool_activity
                || silent_ms >= effective_threshold
                || (prose_flushed_after_tool
                    && activity
                        .last_prose_flushed_at_ms
                        .zip(activity.last_tool_activity_at_ms)
                        .map(|(prose_ts, tool_ts)| prose_ts >= tool_ts)
                        .unwrap_or(true));

            if tool_exceeded && quiet_enough && not_masked_by_newer_tools {
                return Some(StallFinding {
                    reason: StallReason::StalledBackgroundTool {
                        call_id: oldest_tool.call_id.clone(),
                        tool_name: oldest_tool.tool_name.clone(),
                        title: oldest_tool.title.clone(),
                        started_at_ms: oldest_tool.started_at_ms,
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
            reason: StallReason::SilentInactivity {
                silent_ms,
                last_activity_at: effective_last_activity_at,
            },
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
            ..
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
        StallReason::SilentInactivity { silent_ms, .. } => {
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
    pub stall_alerts: Arc<StallAlertTracker>,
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
    stall_alerts: Arc<StallAlertTracker>,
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
            stall_alerts: deps.stall_alerts,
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
        self.stall_alerts.clear(task_id);
        self.task_service.remove_queued_launch(task_id);

        // Best-effort refresh of git diff stats for writable tasks (respecting launch baseline).
        if task.tracks_code_diff() {
            let baseline = self
                .db
                .get_task_workspace_baseline(task_id)
                .ok()
                .flatten();
            match crate::git::get_diff_since_baseline(
                &task.workdir,
                task.base_branch.as_deref(),
                &task.isolation_type,
                baseline.as_ref(),
            ) {
                Ok(outcome) => {
                    if outcome.changed_since_baseline != Some(false) {
                        let _ = self.db.mark_task_workspace_mutated(task_id, true);
                    }
                    let _ = self.db.update_task_diff_stats(
                        task_id,
                        outcome.diff.files.len() as i64,
                        outcome.diff.total_additions,
                        outcome.diff.total_deletions,
                    );
                }
                Err(_) => {
                    let _ = self.db.mark_task_workspace_mutated(task_id, true);
                }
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
        let mut interval =
            tokio::time::interval(std::time::Duration::from_secs(WATCHDOG_TICK_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut clock_state = WatchdogClockState::default();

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

            if let Some(gap_ms) = clock_state.observe_tick(now) {
                let gap_str = gap_ms.to_string();
                logging::info_fields(
                    "watchdog",
                    "clock_jump_detected",
                    &[("sleep_gap_ms", &gap_str)],
                );
            }

            if let Ok(tasks) = self.db.list_tasks(false) {
                let active_ids: HashSet<String> = tasks
                    .iter()
                    .filter(|t| t.has_status(TaskStatus::Running))
                    .map(|t| t.id.clone())
                    .collect();
                self.stall_alerts.retain_active(&active_ids);

                let mut to_process = Vec::new();
                for t in tasks {
                    if !t.has_status(TaskStatus::Running) {
                        continue;
                    }
                    let runtime_activity = self.workers.runtime_activity(&t.id);
                    if let Some(finding) = evaluate_task_stall_with_clock(
                        &t.latest_step_text,
                        t.last_activity_at,
                        runtime_activity.as_ref(),
                        threshold_ms,
                        now,
                        Some(&clock_state),
                    ) {
                        to_process.push((t, finding));
                    } else {
                        let effective_act = runtime_activity
                            .as_ref()
                            .and_then(|a| a.last_activity_at_ms)
                            .map(|ts| ts.max(t.last_activity_at))
                            .unwrap_or(t.last_activity_at);
                        let active_tools =
                            runtime_activity.as_ref().map(|a| a.active_tools.as_slice());
                        self.stall_alerts
                            .on_progress(&t.id, effective_act, active_tools);
                    }
                }

                for (t, finding) in to_process {
                    if self
                        .try_auto_settle_stalled_tool(&t.id, &finding, Arc::clone(&delivery_runtime))
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    if !self.stall_alerts.record_if_should_notify(&t.id, &finding, now) {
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
                scope: None,
                wave: 0,
            }],
            last_prose_flushed_at_ms: Some(prose_flushed_at),
            last_activity_at_ms: Some(prose_flushed_at),
            last_tool_activity_at_ms: Some(t0),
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
                call_id: "call_grep".to_string(),
                tool_name: "run_command".to_string(),
                title: "grep -rn \"task-stream\" crates/ src-tauri/".to_string(),
                started_at_ms: t0,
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
                scope: None,
                wave: 0,
            }],
            last_prose_flushed_at_ms: None,
            last_activity_at_ms: Some(recent_activity_at),
            last_tool_activity_at_ms: Some(t0),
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

        // Even past 2x threshold, a worker actively emitting output/steps within 60s MUST NOT
        // falsely trigger `stalled` (preventing false positives and 30s spam loops).
        let very_late = t0 + 16 * MIN_MS;
        let active_late = WorkerRuntimeActivity {
            last_activity_at_ms: Some(very_late - 10_000),
            ..activity.clone()
        };
        assert!(
            evaluate_task_stall(
                "读取文件: src/App.tsx",
                very_late - 10_000,
                Some(&active_late),
                8 * MIN_MS,
                very_late,
            )
            .is_none(),
            "actively progressing worker must not false-alarm even past 2x threshold"
        );

        // Once the worker genuinely goes quiet (>= 60s) with the stuck tool still active,
        // stall detection triggers cleanly.
        let quiet_late = very_late + STALL_TOOL_QUIET_GRACE_MS;
        let finding = evaluate_task_stall(
            "读取文件: src/App.tsx",
            very_late - 10_000,
            Some(&active_late),
            8 * MIN_MS,
            quiet_late,
        );
        assert!(matches!(
            finding.map(|f| f.reason),
            Some(StallReason::StalledBackgroundTool { .. })
        ));
    }

    #[test]
    fn test_old_command_superseded_by_new_tool_calls_never_false_alarms_stalled() {
        use tokio::sync::oneshot;

        let t0 = 1_700_000_000_000_i64;
        let pool = WorkerPool::new();
        let (tx, _rx) = oneshot::channel();
        let run_id = pool.start_new_run("t-superseded".to_string(), tx);

        // 1. Old background command starts at t=0 and NEVER receives an explicit terminal event.
        pool.record_tool_started(
            "t-superseded",
            run_id,
            "call_old_cmd",
            "run_command",
            "cargo check",
            t0,
        );

        // 2. Worker advances (thinking/prose) and invokes a new tool at t=1m, then finishes it.
        pool.mark_tool_wave_boundary("t-superseded", run_id, None);
        pool.record_tool_started(
            "t-superseded",
            run_id,
            "call_read_1",
            "read_file",
            "src/main.rs",
            t0 + MIN_MS,
        );
        let snap_mid = pool.runtime_activity("t-superseded").unwrap();
        assert_eq!(
            snap_mid.active_tools.len(),
            1,
            "old unclosed command must be retired once superseded by a new wave tool call"
        );
        assert_eq!(snap_mid.active_tools[0].call_id, "call_read_1");

        pool.record_tool_finished_at("t-superseded", run_id, "call_read_1", t0 + MIN_MS + 5_000);

        // 3. Worker keeps invoking new tools past 8m and 16m -> zero false stalled alerts!
        let t_nine_min = t0 + 9 * MIN_MS;
        pool.record_tool_started(
            "t-superseded",
            run_id,
            "call_edit_2",
            "edit_file",
            "src/lib.rs",
            t_nine_min - 90_000,
        );
        pool.record_tool_finished_at(
            "t-superseded",
            run_id,
            "call_edit_2",
            t_nine_min - 75_000,
        );
        let snap_after = pool.runtime_activity("t-superseded").unwrap();
        assert!(snap_after.active_tools.is_empty());

        // Even after a 75s pause at t=9m (when `call_old_cmd` would have been 9m old),
        // it must NOT false-alarm because `call_old_cmd` was cleaned up!
        assert!(
            evaluate_task_stall(
                "修改代码: src/lib.rs",
                t_nine_min - 75_000,
                Some(&snap_after),
                8 * MIN_MS,
                t_nine_min,
            )
            .is_none()
        );

        // 4. Even if a long-lived parent subagent tool remains open while child tools ran
        //    recently (last_tool_activity_at_ms > started_at_ms), a brief 70s pause must not
        //    falsely blame the parent tool.
        let subagent_activity = WorkerRuntimeActivity {
            active_tools: vec![ActiveToolCall {
                call_id: "tu_parent_agent".into(),
                tool_name: "Agent".into(),
                title: "Audit modules".into(),
                started_at_ms: t0,
                scope: None,
                wave: 0,
            }],
            last_prose_flushed_at_ms: None,
            last_activity_at_ms: Some(t_nine_min - 70_000),
            last_tool_activity_at_ms: Some(t_nine_min - 70_000),
        };
        assert!(
            evaluate_task_stall(
                "@subagent-1 · 读取文件: watchdog.rs",
                t_nine_min - 70_000,
                Some(&subagent_activity),
                8 * MIN_MS,
                t_nine_min,
            )
            .is_none()
        );

        // 5. Flushing prose only 5 seconds ago (`silent_ms < 60s`) must NOT trigger stall/auto-settle.
        let fresh_prose_activity = WorkerRuntimeActivity {
            active_tools: vec![ActiveToolCall {
                call_id: "call_bg".into(),
                tool_name: "run_command".into(),
                title: "grep -rn foo .".into(),
                started_at_ms: t0,
                scope: None,
                wave: 0,
            }],
            last_prose_flushed_at_ms: Some(t_nine_min - 5_000),
            last_activity_at_ms: Some(t_nine_min - 5_000),
            last_tool_activity_at_ms: Some(t0),
        };
        assert!(
            evaluate_task_stall(
                "阶段性汇报",
                t_nine_min - 5_000,
                Some(&fresh_prose_activity),
                8 * MIN_MS,
                t_nine_min,
            )
            .is_none()
        );
    }

    #[test]
    fn test_watchdog_clock_jump_sleep_recovery_prevents_instant_false_alarm() {
        let t0 = 1_700_000_000_000_i64;
        let mut clock = WatchdogClockState::default();

        // Normal 30s ticks before sleep
        assert_eq!(clock.observe_tick(t0), None);
        assert_eq!(clock.observe_tick(t0 + 30_000), None);
        assert_eq!(clock.observe_tick(t0 + 60_000), None);

        // Host sleeps for 15 minutes (t = 1m -> t = 16m)
        let wake_at = t0 + 16 * MIN_MS;
        let gap = clock
            .observe_tick(wake_at)
            .expect("15m jump must be detected as OS sleep");
        assert_eq!(gap, 14 * MIN_MS + 30_000);

        let bg_activity = WorkerRuntimeActivity {
            active_tools: vec![ActiveToolCall {
                call_id: "call_build".into(),
                tool_name: "run_command".into(),
                title: "cargo build".into(),
                started_at_ms: t0,
                scope: None,
                wave: 0,
            }],
            last_prose_flushed_at_ms: None,
            last_activity_at_ms: Some(t0 + 30_000),
            last_tool_activity_at_ms: Some(t0),
        };

        // Immediately upon wake (t=16m): suppressed by wake grace AND sleep discount!
        assert!(
            evaluate_task_stall_with_clock(
                "执行命令: cargo build",
                t0 + 30_000,
                Some(&bg_activity),
                8 * MIN_MS,
                wake_at,
                Some(&clock),
            )
            .is_none()
        );

        // 2 minutes after wake (t=18m): wake grace elapsed, active elapsed time is only ~3.5m (< 8m)
        assert!(
            evaluate_task_stall_with_clock(
                "执行命令: cargo build",
                t0 + 30_000,
                Some(&bg_activity),
                8 * MIN_MS,
                wake_at + 2 * MIN_MS,
                Some(&clock),
            )
            .is_none()
        );

        // If the task genuinely stays hung after wake until active awake time reaches 8m,
        // stall detection triggers accurately.
        let post_wake_hung = wake_at + 7 * MIN_MS;
        let finding = evaluate_task_stall_with_clock(
            "执行命令: cargo build",
            t0 + 30_000,
            Some(&bg_activity),
            8 * MIN_MS,
            post_wake_hung,
            Some(&clock),
        )
        .expect("genuinely hung task must still trigger after a full awake threshold");
        assert!(matches!(
            finding.reason,
            StallReason::StalledBackgroundTool { .. }
        ));

        // If the task emits fresh progress right after wake, sleep history before wake
        // does not distort subsequent post-wake measurements.
        let resumed_at = wake_at + 40_000;
        assert_eq!(clock.sleep_overlap_ms(resumed_at, resumed_at + 8 * MIN_MS), 0);
        assert!(
            evaluate_task_stall_with_clock(
                "继续执行",
                resumed_at,
                None,
                8 * MIN_MS,
                resumed_at + 8 * MIN_MS,
                Some(&clock),
            )
            .is_some()
        );
    }

    #[test]
    fn test_stall_alert_tracker_dedup_cooldown_backoff_and_recovery_reset() {
        let t0 = 1_700_000_000_000_i64;
        let tracker = StallAlertTracker::new();

        let silent_finding = StallFinding {
            reason: StallReason::SilentInactivity {
                silent_ms: 8 * MIN_MS,
                last_activity_at: t0,
            },
            effective_threshold_ms: 8 * MIN_MS,
        };

        // 1st alert fires immediately at t = 8m
        let t_alert1 = t0 + 8 * MIN_MS;
        assert!(tracker.record_if_should_notify("task-1", &silent_finding, t_alert1));
        assert_eq!(tracker.get_record("task-1").unwrap().alert_count, 1);

        // Repeated 30s watchdog ticks within the 8m cooldown MUST be suppressed (zero spam!)
        for tick in 1..16 {
            assert!(
                !tracker.record_if_should_notify(
                    "task-1",
                    &silent_finding,
                    t_alert1 + tick * 30_000
                ),
                "tick {} within 8m cooldown must be deduplicated",
                tick
            );
        }

        // After 1st cooldown (8m): 2nd reminder alert is permitted
        let t_alert2 = t_alert1 + 8 * MIN_MS;
        assert!(tracker.record_if_should_notify("task-1", &silent_finding, t_alert2));
        assert_eq!(tracker.get_record("task-1").unwrap().alert_count, 2);

        // Exponential backoff doubles next cooldown to 16m: 8m later is STILL suppressed
        assert!(!tracker.record_if_should_notify("task-1", &silent_finding, t_alert2 + 8 * MIN_MS));
        assert!(!tracker.record_if_should_notify("task-1", &silent_finding, t_alert2 + 15 * MIN_MS));

        // After 16m backoff: 3rd alert is permitted (reaches STALL_ALERT_MAX_REPEATS = 3)
        let t_alert3 = t_alert2 + 16 * MIN_MS;
        assert!(tracker.record_if_should_notify("task-1", &silent_finding, t_alert3));
        assert_eq!(tracker.get_record("task-1").unwrap().alert_count, 3);

        // Further unchanged alerts are muted even after 2 hours (repeat cap)
        assert!(!tracker.record_if_should_notify("task-1", &silent_finding, t_alert3 + 120 * MIN_MS));

        // Genuine progress (activity_at > last_activity_at) IMMEDIATELY resets alert state
        assert!(!tracker.on_progress("task-1", t0, None));
        assert!(tracker.on_progress("task-1", t_alert3 + 10_000, None));
        assert!(!tracker.is_tracked("task-1"));

        // A subsequent new stall after recovery fires immediately again
        let new_silent_finding = StallFinding {
            reason: StallReason::SilentInactivity {
                silent_ms: 8 * MIN_MS,
                last_activity_at: t_alert3 + 10_000,
            },
            effective_threshold_ms: 8 * MIN_MS,
        };
        assert!(tracker.record_if_should_notify(
            "task-1",
            &new_silent_finding,
            t_alert3 + 10_000 + 8 * MIN_MS
        ));

        // Short threshold (1m) still enforces STALL_ALERT_MIN_COOLDOWN_MS (5m)
        let short_finding = StallFinding {
            reason: StallReason::SilentInactivity {
                silent_ms: MIN_MS,
                last_activity_at: t0,
            },
            effective_threshold_ms: MIN_MS,
        };
        assert!(tracker.record_if_should_notify("task-short", &short_finding, t0 + MIN_MS));
        assert!(!tracker.record_if_should_notify("task-short", &short_finding, t0 + 4 * MIN_MS));
        assert!(tracker.record_if_should_notify("task-short", &short_finding, t0 + 6 * MIN_MS));

        // BackgroundTool stall: transient progress while the SAME tool is still active does NOT
        // wipe its cooldown, preventing 60s spam loops; once that tool finishes, reset is immediate!
        let bg_tool = ActiveToolCall {
            call_id: "call_stuck".into(),
            tool_name: "run_command".into(),
            title: "sleep 9999".into(),
            started_at_ms: t0,
            scope: None,
            wave: 0,
        };
        let bg_finding = StallFinding {
            reason: StallReason::StalledBackgroundTool {
                call_id: "call_stuck".into(),
                tool_name: "run_command".into(),
                title: "sleep 9999".into(),
                started_at_ms: t0,
                tool_elapsed_ms: 8 * MIN_MS,
                silent_ms: 2 * MIN_MS,
                prose_flushed_after_tool: false,
            },
            effective_threshold_ms: 8 * MIN_MS,
        };
        assert!(tracker.record_if_should_notify("task-bg", &bg_finding, t0 + 8 * MIN_MS));
        // Still active -> on_progress keeps cooldown intact
        assert!(!tracker.on_progress("task-bg", t0 + 8 * MIN_MS + 10_000, Some(&[bg_tool])));
        assert!(tracker.is_tracked("task-bg"));
        assert!(!tracker.record_if_should_notify("task-bg", &bg_finding, t0 + 9 * MIN_MS));
        // Tool finished/superseded -> on_progress resets immediately
        assert!(tracker.on_progress("task-bg", t0 + 9 * MIN_MS + 5_000, Some(&[])));
        assert!(!tracker.is_tracked("task-bg"));

        // Synthetic call_id reused by a brand-new invocation (newer started_at_ms) resets immediately
        assert!(tracker.record_if_should_notify("task-synth", &bg_finding, t0 + 8 * MIN_MS));
        let restarted_same_id = ActiveToolCall {
            call_id: "call_stuck".into(),
            tool_name: "run_command".into(),
            title: "sleep 9999".into(),
            started_at_ms: t0 + 9 * MIN_MS,
            scope: None,
            wave: 1,
        };
        assert!(tracker.on_progress(
            "task-synth",
            t0 + 9 * MIN_MS,
            Some(&[restarted_same_id])
        ));
        assert!(!tracker.is_tracked("task-synth"));
    }

    #[test]
    fn test_duplicate_tool_status_update_does_not_mask_stall_and_approval_wait_excluded() {
        use tokio::sync::oneshot;

        let t0 = 1_700_000_000_000_i64;
        let pool = WorkerPool::new();
        let (tx1, _rx1) = oneshot::channel();
        let run1 = pool.start_new_run("t-dup".to_string(), tx1);

        // 1. Same call_id gets `pending` at t=0, then `in_progress` at t=50ms,
        //    plus a brief thinking preview at t=2m -> MUST still detect stalled at t=8m!
        pool.record_tool_started("t-dup", run1, "call_hung", "run_command", "grep -rn x .", t0);
        pool.record_tool_started(
            "t-dup",
            run1,
            "call_hung",
            "run_command",
            "grep -rn x .",
            t0 + 50,
        );
        pool.record_activity("t-dup", run1, t0 + 2 * MIN_MS);
        let snap_dup = pool.runtime_activity("t-dup").unwrap();
        assert_eq!(snap_dup.last_tool_activity_at_ms, Some(t0));
        let finding = evaluate_task_stall(
            "正在分析...",
            t0 + 2 * MIN_MS,
            Some(&snap_dup),
            8 * MIN_MS,
            t0 + 8 * MIN_MS,
        )
        .expect("same-tool status update must not mask StalledBackgroundTool at 1x threshold");
        assert!(matches!(
            finding.reason,
            StallReason::StalledBackgroundTool { .. }
        ));

        // 2. Waiting 10m for user approval before allowing a command must NOT trigger an
        //    immediate false-positive stalled alert 65s after approval!
        let (tx2, _rx2) = oneshot::channel();
        let run2 = pool.start_new_run("t-appr".to_string(), tx2);
        pool.record_tool_started("t-appr", run2, "call_cmd", "run_command", "cargo test", t0);
        pool.mark_approval_paused("t-appr", run2, t0 + 1_000);
        let approved_at = t0 + 10 * MIN_MS + 1_000;
        pool.mark_approval_resumed("t-appr", run2, approved_at);

        let snap_appr = pool.runtime_activity("t-appr").unwrap();
        // 65s after approval: real execution time is only ~66s (< 8m) -> NOT stalled!
        assert!(
            evaluate_task_stall(
                "已批准权限，继续: cargo test",
                approved_at,
                Some(&snap_appr),
                8 * MIN_MS,
                approved_at + 65_000,
            )
            .is_none(),
            "approval wait time must not count toward tool elapsed runtime"
        );

        // Once post-approval execution genuinely runs silently for 8m -> stalled triggers cleanly!
        let post_approval_hung = approved_at + 8 * MIN_MS;
        let finding2 = evaluate_task_stall(
            "已批准权限，继续: cargo test",
            approved_at,
            Some(&snap_appr),
            8 * MIN_MS,
            post_approval_hung,
        )
        .expect("genuinely hung post-approval command must trigger at 8m of real runtime");
        assert!(matches!(
            finding2.reason,
            StallReason::StalledBackgroundTool { .. }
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
                silent_ms: 8 * MIN_MS,
                last_activity_at: t0,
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };

        // Case 1: prose_flushed_after_tool == false -> warning-only, NOT settled
        db.insert_task(&mk_running_task("wd-task-no-prose")).unwrap();
        let finding_no_prose = StallFinding {
            reason: StallReason::StalledBackgroundTool {
                call_id: "call_no_prose".into(),
                tool_name: "run_command".into(),
                title: "grep -rn foo .".into(),
                started_at_ms: now - 8 * MIN_MS,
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
                last_activity_at: now - 9 * MIN_MS,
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
                call_id: "call_with_prose".into(),
                tool_name: "run_command".into(),
                title: "grep -rn \"task-stream\" crates/".into(),
                started_at_ms: now - 8 * MIN_MS,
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
