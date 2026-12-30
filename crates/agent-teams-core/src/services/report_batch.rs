//! Coalesced background completion reporting (`ReportBatchTracker`) for parallel tasks
//! dispatched in the same Master orchestrator turn.

use crate::models::{TaskStatus, TeamStatus};
use std::collections::HashMap;

/// Structured summary of deterministic post-task governance actions (verification gate,
/// self-heal exhaustion, or policy-driven auto-delivery) carried into the Master callback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostTaskOutcomeSummary {
    pub verification_receipt_id: Option<String>,
    pub verification_passed: Option<bool>,
    pub auto_delivered: bool,
    pub delivery_summary: Option<String>,
    pub delivery_downgraded_reason: Option<String>,
    pub delivery_blocked_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SystemCallbackEvent {
    pub task_id: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub task_title: String,
    /// `done | delivered | delivery_blocked | verification_failed | error | waiting_input | stalled | team_completed | team_paused`
    pub kind: String,
    pub detail: String,
    pub team_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub workflow_step_id: Option<String>,
    pub has_auto_promoted_downstream: bool,
    pub post_task_outcome: Option<PostTaskOutcomeSummary>,
    /// Exact number of `MasterContinuationEngine::begin_settlement_in_flight` references
    /// owned by this callback event (0 for non-settlement events like `stalled`/`waiting_input`;
    /// accumulated when coalesced/deduplicated so refcounts are never mis-decremented or leaked).
    pub in_flight_settlement_refs: usize,
}

impl SystemCallbackEvent {
    pub fn new(
        task_id: impl Into<String>,
        project_name: impl Into<String>,
        task_title: impl Into<String>,
        kind: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            task_id: task_id.into(),
            project_id: None,
            project_name: project_name.into(),
            task_title: task_title.into(),
            kind: kind.into(),
            detail: detail.into(),
            team_id: None,
            workflow_run_id: None,
            workflow_step_id: None,
            has_auto_promoted_downstream: false,
            post_task_outcome: None,
            in_flight_settlement_refs: 0,
        }
    }

    pub fn with_project_id(mut self, project_id: impl Into<String>) -> Self {
        let pid = project_id.into();
        if !pid.trim().is_empty() {
            self.project_id = Some(pid);
        }
        self
    }

    pub fn with_team_id(mut self, team_id: impl Into<String>) -> Self {
        let tid = team_id.into();
        if !tid.trim().is_empty() {
            self.team_id = Some(tid);
        }
        self
    }

    pub fn with_workflow(
        mut self,
        run_id: Option<String>,
        step_id: Option<String>,
    ) -> Self {
        self.workflow_run_id = run_id.filter(|s| !s.trim().is_empty());
        self.workflow_step_id = step_id.filter(|s| !s.trim().is_empty());
        self
    }

    pub fn with_auto_promoted_downstream(mut self, promoted: bool) -> Self {
        self.has_auto_promoted_downstream = promoted;
        self
    }

    pub fn with_post_task_outcome(mut self, outcome: PostTaskOutcomeSummary) -> Self {
        self.post_task_outcome = Some(outcome);
        self
    }

    pub fn with_in_flight_settlement_refs(mut self, refs: usize) -> Self {
        self.in_flight_settlement_refs = refs;
        self
    }

    /// Replaces `self` with `newer` while preserving accumulated `in_flight_settlement_refs`.
    pub fn replace_accumulating_refs(&mut self, mut newer: SystemCallbackEvent) {
        newer.in_flight_settlement_refs = newer
            .in_flight_settlement_refs
            .saturating_add(self.in_flight_settlement_refs);
        *self = newer;
    }
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum CallbackSignal {
    Event(SystemCallbackEvent),
    CheckBatches,
}

#[derive(Debug, Clone)]
struct ReportBatch {
    id: u64,
    task_ids: Vec<String>,
    stashed: HashMap<String, SystemCallbackEvent>,
    sealed: bool,
}

/// Coalesces completion reports for tasks dispatched together in the same Master turn:
/// - While sibling tasks in the same batch are still running/queued/waiting, normal
///   `done` events are stashed (inline dispatch rows still update live in place).
/// - Once every task in the batch reaches a terminal state, all stashed events flush
///   together as ONE single consolidated Master summary.
/// - Urgent events (`error`, `stalled`) always flush immediately without waiting.
#[derive(Debug, Default)]
pub(crate) struct ReportBatchTracker {
    next_batch_id: u64,
    open_batch_id: Option<u64>,
    batches: HashMap<u64, ReportBatch>,
    task_to_batch: HashMap<String, u64>,
}

impl ReportBatchTracker {
    pub fn begin_turn_batch(&mut self) -> u64 {
        if let Some(prev_id) = self.open_batch_id.take() {
            if let Some(b) = self.batches.get_mut(&prev_id) {
                b.sealed = true;
            }
        }
        self.next_batch_id += 1;
        let id = self.next_batch_id;
        self.batches.insert(
            id,
            ReportBatch {
                id,
                task_ids: Vec::new(),
                stashed: HashMap::new(),
                sealed: false,
            },
        );
        self.open_batch_id = Some(id);
        id
    }

    pub fn record_dispatched_task(&mut self, task_id: &str) {
        if task_id.trim().is_empty() {
            return;
        }
        let Some(batch_id) = self.open_batch_id else {
            return;
        };
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            if !batch.task_ids.iter().any(|x| x == task_id) {
                batch.task_ids.push(task_id.to_string());
            }
            self.task_to_batch.insert(task_id.to_string(), batch_id);
        }
    }

    pub fn seal_turn_batch(&mut self) {
        if let Some(batch_id) = self.open_batch_id.take() {
            if let Some(batch) = self.batches.get_mut(&batch_id) {
                if batch.task_ids.is_empty() {
                    self.batches.remove(&batch_id);
                } else {
                    batch.sealed = true;
                }
            }
        }
    }

    fn is_task_still_active(status: Option<&str>) -> bool {
        status.is_some_and(|raw| {
            TaskStatus::parse(raw).is_some_and(TaskStatus::is_live)
                || TeamStatus::parse(raw).is_some_and(TeamStatus::is_active)
        })
    }

    fn is_batch_ready(batch: &ReportBatch, live_statuses: &HashMap<String, String>) -> bool {
        if !batch.sealed {
            return false;
        }
        batch.task_ids.iter().all(|tid| {
            batch.stashed.contains_key(tid)
                || !Self::is_task_still_active(live_statuses.get(tid).map(|s| s.as_str()))
        })
    }

    fn remove_and_drain_batch(&mut self, batch_id: u64) -> Vec<SystemCallbackEvent> {
        let Some(mut batch) = self.batches.remove(&batch_id) else {
            return Vec::new();
        };
        for tid in &batch.task_ids {
            if self.task_to_batch.get(tid) == Some(&batch_id) {
                self.task_to_batch.remove(tid);
            }
        }
        let mut out = Vec::new();
        for tid in &batch.task_ids {
            if let Some(ev) = batch.stashed.remove(tid) {
                out.push(ev);
            }
        }
        out.extend(batch.stashed.into_values());
        out
    }

    pub fn ingest(
        &mut self,
        event: SystemCallbackEvent,
        live_statuses: &HashMap<String, String>,
    ) -> Vec<SystemCallbackEvent> {
        let is_urgent = matches!(
            event.kind.as_str(),
            "error" | "stalled" | "verification_failed" | "ci_failed" | "delivery_blocked"
        );
        let batch_id_opt = self.task_to_batch.get(&event.task_id).copied();

        let Some(batch_id) = batch_id_opt else {
            return vec![event];
        };

        if is_urgent {
            if let Some(batch) = self.batches.get_mut(&batch_id) {
                let mut merged = event;
                if let Some(prev) = batch.stashed.remove(&merged.task_id) {
                    merged.in_flight_settlement_refs = merged
                        .in_flight_settlement_refs
                        .saturating_add(prev.in_flight_settlement_refs);
                }
                batch
                    .stashed
                    .insert(merged.task_id.clone(), merged.clone());
                if Self::is_batch_ready(batch, live_statuses) {
                    return self.remove_and_drain_batch(batch_id);
                }
                batch.stashed.remove(&merged.task_id);
                return vec![merged];
            }
            return vec![event];
        }

        if let Some(batch) = self.batches.get_mut(&batch_id) {
            if let Some(existing) = batch.stashed.get_mut(&event.task_id) {
                existing.replace_accumulating_refs(event);
            } else {
                batch.stashed.insert(event.task_id.clone(), event);
            }
            if Self::is_batch_ready(batch, live_statuses) {
                return self.remove_and_drain_batch(batch_id);
            }
            return Vec::new();
        }

        vec![event]
    }

    pub fn drain_ready_batches(
        &mut self,
        live_statuses: &HashMap<String, String>,
    ) -> Vec<Vec<SystemCallbackEvent>> {
        let mut ready_ids: Vec<u64> = self
            .batches
            .values()
            .filter(|b| Self::is_batch_ready(b, live_statuses))
            .map(|b| b.id)
            .collect();
        ready_ids.sort_unstable();

        let mut flushed = Vec::new();
        for id in ready_ids {
            let events = self.remove_and_drain_batch(id);
            if !events.is_empty() {
                flushed.push(events);
            }
        }
        flushed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_report_batch_tracker_coalesces_parallel_done_and_flushes_urgent_immediately() {
        let mut tracker = ReportBatchTracker::default();
        tracker.begin_turn_batch();
        tracker.record_dispatched_task("t1");
        tracker.record_dispatched_task("t2");
        tracker.seal_turn_batch();

        let mk_ev = |id: &str, kind: &str| {
            SystemCallbackEvent::new(id, "demo", format!("Task {}", id), kind, "ok")
        };

        let mut statuses = HashMap::new();
        statuses.insert("t1".to_string(), "done".to_string());
        statuses.insert("t2".to_string(), "running".to_string());
        assert!(tracker.ingest(mk_ev("t1", "done"), &statuses).is_empty());

        statuses.insert("t2".to_string(), "done".to_string());
        let flushed = tracker.ingest(mk_ev("t2", "done"), &statuses);
        assert_eq!(flushed.len(), 2);
        assert_eq!(flushed[0].task_id, "t1");
        assert_eq!(flushed[1].task_id, "t2");

        tracker.begin_turn_batch();
        tracker.record_dispatched_task("t3");
        tracker.record_dispatched_task("t4");
        tracker.record_dispatched_task("t5");
        tracker.seal_turn_batch();

        let mut st2 = HashMap::new();
        st2.insert("t3".to_string(), "done".to_string());
        st2.insert("t4".to_string(), "running".to_string());
        st2.insert("t5".to_string(), "running".to_string());
        assert!(tracker.ingest(mk_ev("t3", "done"), &st2).is_empty());

        st2.insert("t4".to_string(), "error".to_string());
        let urgent = tracker.ingest(mk_ev("t4", "error"), &st2);
        assert_eq!(urgent.len(), 1);
        assert_eq!(urgent[0].task_id, "t4");

        st2.insert("t5".to_string(), "stopped".to_string());
        let drained = tracker.drain_ready_batches(&st2);
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].len(), 1);
        assert_eq!(drained[0][0].task_id, "t3");
    }
}
