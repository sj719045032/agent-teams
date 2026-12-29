use crate::logging;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

pub const MIN_CONCURRENCY: usize = 1;
pub const MAX_CONCURRENCY: usize = 24;
pub const DEFAULT_MAX_GLOBAL_CONCURRENT: usize = 6;
pub const DEFAULT_MAX_PER_PROJECT_CONCURRENT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerConfig {
    pub max_global_concurrent: usize,
    pub max_per_project_concurrent: usize,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_global_concurrent: DEFAULT_MAX_GLOBAL_CONCURRENT,
            max_per_project_concurrent: DEFAULT_MAX_PER_PROJECT_CONCURRENT,
        }
    }
}

impl SchedulerConfig {
    pub fn new(max_global_concurrent: usize, max_per_project_concurrent: usize) -> Self {
        Self {
            max_global_concurrent,
            max_per_project_concurrent,
        }
        .clamped()
    }

    /// Clamps concurrency bounds to `1..=24` and ensures the per-project cap
    /// does not exceed the global cap.
    pub fn clamped(&self) -> Self {
        let max_global = self
            .max_global_concurrent
            .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
        let max_per_project = self
            .max_per_project_concurrent
            .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY)
            .min(max_global);
        Self {
            max_global_concurrent: max_global,
            max_per_project_concurrent: max_per_project,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub enum TaskPriority {
    Low = 0,
    #[default]
    Normal = 1,
    High = 2,
    Urgent = 3,
}


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedTask {
    pub task_id: String,
    pub project_id: String,
    pub priority: TaskPriority,
    pub enqueued_seq: u64,
    pub enqueued_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningTask {
    pub task_id: String,
    pub project_id: String,
    pub started_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduleDecision {
    /// A global and per-project slot was available and reserved immediately.
    RunNow,
    /// Task was placed in the wait queue at the 1-based `position`.
    Queued { position: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelResult {
    pub found: bool,
    pub was_running: bool,
    pub promoted: Vec<QueuedTask>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectConcurrencyStats {
    pub project_id: String,
    pub running_count: usize,
    pub queued_count: usize,
    /// `running_count / max_global_concurrent` (in `0.0..=1.0`).
    pub share_of_global_limit: f64,
    /// `running_count / total_running_count` (or `0.0` when nothing is running).
    pub share_of_running: f64,
    /// `running_count / max_per_project_concurrent`.
    pub per_project_utilization: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerSnapshot {
    pub config: SchedulerConfig,
    pub running_count: usize,
    pub queued_count: usize,
    pub running_tasks: Vec<RunningTask>,
    pub per_project_running: BTreeMap<String, usize>,
    pub per_project_stats: Vec<ProjectConcurrencyStats>,
    pub queue: Vec<QueuedTask>,
}

struct SchedulerState {
    config: SchedulerConfig,
    running: HashMap<String, RunningTask>,
    project_running_counts: HashMap<String, usize>,
    queue: Vec<QueuedTask>,
    next_seq: u64,
}

impl SchedulerState {
    fn new(config: SchedulerConfig) -> Self {
        Self {
            config: config.clamped(),
            running: HashMap::new(),
            project_running_counts: HashMap::new(),
            queue: Vec::new(),
            next_seq: 0,
        }
    }

    fn can_run_project(&self, project_id: &str) -> bool {
        if self.running.len() >= self.config.max_global_concurrent {
            return false;
        }
        // Built-in general workspace tasks run in isolated per-task subfolders, so they
        // do not contend with one another and only obey the global concurrency ceiling.
        if crate::models::is_builtin_workspace_id(project_id) {
            return true;
        }
        let proj_running = self
            .project_running_counts
            .get(project_id)
            .copied()
            .unwrap_or(0);
        proj_running < self.config.max_per_project_concurrent
    }

    fn insert_running(&mut self, task_id: String, project_id: String, now: i64) {
        if let Some(existing) = self.running.get(&task_id) {
            if existing.project_id == project_id {
                return;
            }
            let old_proj = existing.project_id.clone();
            self.decrement_project_running(&old_proj);
        }
        self.running.insert(
            task_id.clone(),
            RunningTask {
                task_id,
                project_id: project_id.clone(),
                started_at: now,
            },
        );
        *self.project_running_counts.entry(project_id).or_insert(0) += 1;
    }

    fn remove_running(&mut self, task_id: &str) -> bool {
        if let Some(removed) = self.running.remove(task_id) {
            self.decrement_project_running(&removed.project_id);
            true
        } else {
            false
        }
    }

    fn decrement_project_running(&mut self, project_id: &str) {
        if let Some(count) = self.project_running_counts.get_mut(project_id) {
            if *count <= 1 {
                self.project_running_counts.remove(project_id);
            } else {
                *count -= 1;
            }
        }
    }

    fn sort_queue(&mut self) {
        self.queue.sort_by(compare_queued_tasks);
    }

    fn promote_eligible(&mut self, now: i64) -> Vec<QueuedTask> {
        self.sort_queue();
        let mut promoted = Vec::new();
        let mut idx = 0usize;

        while idx < self.queue.len() && self.running.len() < self.config.max_global_concurrent {
            if self.can_run_project(&self.queue[idx].project_id) {
                let task = self.queue.remove(idx);
                self.insert_running(task.task_id.clone(), task.project_id.clone(), now);
                promoted.push(task);
            } else {
                idx += 1;
            }
        }

        promoted
    }
}

fn compare_queued_tasks(a: &QueuedTask, b: &QueuedTask) -> Ordering {
    // Higher priority first, then strictly FIFO by monotonic sequence number.
    b.priority
        .cmp(&a.priority)
        .then_with(|| a.enqueued_seq.cmp(&b.enqueued_seq))
}

/// Thread-safe concurrency limiter and priority+FIFO work-conserving task scheduler.
pub struct TaskScheduler {
    state: Mutex<SchedulerState>,
}

impl Default for TaskScheduler {
    fn default() -> Self {
        Self::new(SchedulerConfig::default())
    }
}

impl TaskScheduler {
    pub fn new(config: SchedulerConfig) -> Self {
        Self {
            state: Mutex::new(SchedulerState::new(config)),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, SchedulerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Evaluates global and per-project concurrency slots for `task_id`.
    ///
    /// - If a slot is available, atomically reserves it (marking the task running)
    ///   and returns `ScheduleDecision::RunNow`.
    /// - Otherwise, inserts the task into the priority+FIFO queue and returns
    ///   `ScheduleDecision::Queued { position }` (1-based).
    /// - Idempotent if `task_id` is already running or already queued.
    pub fn enqueue(
        &self,
        task_id: impl Into<String>,
        project_id: impl Into<String>,
        priority: TaskPriority,
    ) -> ScheduleDecision {
        let task_id = task_id.into();
        let project_id = project_id.into();
        let now = Utc::now().timestamp_millis();

        let (decision, running_count, queued_count, cfg) = {
            let mut state = self.lock_state();

            if state.running.contains_key(&task_id) {
                return ScheduleDecision::RunNow;
            }

            if let Some(pos) = state.queue.iter().position(|t| t.task_id == task_id) {
                return ScheduleDecision::Queued { position: pos + 1 };
            }

            if state.can_run_project(&project_id) {
                state.insert_running(task_id.clone(), project_id.clone(), now);
                (
                    ScheduleDecision::RunNow,
                    state.running.len(),
                    state.queue.len(),
                    state.config,
                )
            } else {
                state.next_seq += 1;
                let seq = state.next_seq;
                state.queue.push(QueuedTask {
                    task_id: task_id.clone(),
                    project_id: project_id.clone(),
                    priority,
                    enqueued_seq: seq,
                    enqueued_at: now,
                });
                state.sort_queue();

                let position = state
                    .queue
                    .iter()
                    .position(|t| t.task_id == task_id)
                    .map(|idx| idx + 1)
                    .unwrap_or(state.queue.len());

                (
                    ScheduleDecision::Queued { position },
                    state.running.len(),
                    state.queue.len(),
                    state.config,
                )
            }
        };

        let running_str = running_count.to_string();
        let queued_str = queued_count.to_string();
        let max_g_str = cfg.max_global_concurrent.to_string();
        let max_p_str = cfg.max_per_project_concurrent.to_string();
        let prio_str = format!("{:?}", priority);
        match decision {
            ScheduleDecision::RunNow => {
                logging::info_fields(
                    "scheduler",
                    "slot_acquired",
                    &[
                        ("task_id", &task_id),
                        ("project_id", &project_id),
                        ("priority", &prio_str),
                        ("running", &running_str),
                        ("queued", &queued_str),
                        ("max_global", &max_g_str),
                        ("max_per_project", &max_p_str),
                    ],
                );
            }
            ScheduleDecision::Queued { position } => {
                let pos_str = position.to_string();
                logging::info_fields(
                    "scheduler",
                    "task_queued",
                    &[
                        ("task_id", &task_id),
                        ("project_id", &project_id),
                        ("priority", &prio_str),
                        ("position", &pos_str),
                        ("running", &running_str),
                        ("queued", &queued_str),
                        ("max_global", &max_g_str),
                        ("max_per_project", &max_p_str),
                    ],
                );
            }
        }

        decision
    }

    /// Marks `task_id` as running for `project_id`.
    ///
    /// Idempotent when `task_id` was already reserved by `enqueue`, `mark_finished`,
    /// or `update_config`. Also removes `task_id` from the queue if it was waiting.
    pub fn mark_running(&self, task_id: impl Into<String>, project_id: impl Into<String>) {
        let task_id = task_id.into();
        let project_id = project_id.into();
        let now = Utc::now().timestamp_millis();
        let mut state = self.lock_state();

        state.queue.retain(|t| t.task_id != task_id);
        state.insert_running(task_id, project_id, now);
    }

    /// Releases the concurrency slot held by `task_id` and automatically promotes
    /// the next batch of eligible queued tasks (in priority + FIFO order) that
    /// satisfy both global and per-project concurrency limits.
    pub fn mark_finished(&self, task_id: &str) -> Vec<QueuedTask> {
        let now = Utc::now().timestamp_millis();
        let (removed, promoted, running_count, queued_count) = {
            let mut state = self.lock_state();
            let removed = state.remove_running(task_id);
            if !removed {
                // Also ensure a task that finished externally is not stuck in the queue.
                state.queue.retain(|t| t.task_id != task_id);
                return Vec::new();
            }
            let promoted = state.promote_eligible(now);
            (true, promoted, state.running.len(), state.queue.len())
        };
        if removed {
            let promoted_str = promoted.len().to_string();
            let running_str = running_count.to_string();
            let queued_str = queued_count.to_string();
            logging::info_fields(
                "scheduler",
                "slot_released",
                &[
                    ("task_id", task_id),
                    ("promoted", &promoted_str),
                    ("running", &running_str),
                    ("queued", &queued_str),
                ],
            );
        }
        promoted
    }

    /// Cancels a queued or running task. If the task was running, releases its
    /// slot and returns any newly promoted tasks in `CancelResult::promoted`.
    pub fn cancel(&self, task_id: &str) -> CancelResult {
        let now = Utc::now().timestamp_millis();
        let (result, running_count, queued_count) = {
            let mut state = self.lock_state();

            if let Some(pos) = state.queue.iter().position(|t| t.task_id == task_id) {
                state.queue.remove(pos);
                (
                    CancelResult {
                        found: true,
                        was_running: false,
                        promoted: Vec::new(),
                    },
                    state.running.len(),
                    state.queue.len(),
                )
            } else if state.remove_running(task_id) {
                let promoted = state.promote_eligible(now);
                (
                    CancelResult {
                        found: true,
                        was_running: true,
                        promoted,
                    },
                    state.running.len(),
                    state.queue.len(),
                )
            } else {
                (
                    CancelResult {
                        found: false,
                        was_running: false,
                        promoted: Vec::new(),
                    },
                    state.running.len(),
                    state.queue.len(),
                )
            }
        };

        if result.found {
            let was_running_str = if result.was_running { "true" } else { "false" };
            let promoted_str = result.promoted.len().to_string();
            let running_str = running_count.to_string();
            let queued_str = queued_count.to_string();
            logging::info_fields(
                "scheduler",
                "task_cancelled",
                &[
                    ("task_id", task_id),
                    ("was_running", was_running_str),
                    ("promoted", &promoted_str),
                    ("running", &running_str),
                    ("queued", &queued_str),
                ],
            );
        }

        result
    }

    /// Updates concurrency limits (clamped to `1..=24`). If limits increased,
    /// immediately promotes and returns any queued tasks that can now run.
    /// If limits decreased, already-running tasks are allowed to finish gracefully.
    pub fn update_config(&self, cfg: SchedulerConfig) -> Vec<QueuedTask> {
        let now = Utc::now().timestamp_millis();
        let (clamped, promoted, running_count, queued_count) = {
            let mut state = self.lock_state();
            let clamped = cfg.clamped();
            state.config = clamped;
            let promoted = state.promote_eligible(now);
            (clamped, promoted, state.running.len(), state.queue.len())
        };
        let max_g_str = clamped.max_global_concurrent.to_string();
        let max_p_str = clamped.max_per_project_concurrent.to_string();
        let promoted_str = promoted.len().to_string();
        let running_str = running_count.to_string();
        let queued_str = queued_count.to_string();
        logging::info_fields(
            "scheduler",
            "config_updated",
            &[
                ("max_global", &max_g_str),
                ("max_per_project", &max_p_str),
                ("promoted", &promoted_str),
                ("running", &running_str),
                ("queued", &queued_str),
            ],
        );
        promoted
    }

    /// Returns a consistent point-in-time snapshot of running tasks, queue order,
    /// and per-project concurrency utilization.
    pub fn snapshot(&self) -> SchedulerSnapshot {
        let state = self.lock_state();
        let running_count = state.running.len();
        let queued_count = state.queue.len();

        let mut running_tasks: Vec<RunningTask> = state.running.values().cloned().collect();
        running_tasks.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.task_id.cmp(&b.task_id))
        });

        let mut per_project_running: BTreeMap<String, usize> = BTreeMap::new();
        let mut per_project_queued: BTreeMap<String, usize> = BTreeMap::new();

        for (proj, count) in &state.project_running_counts {
            if *count > 0 {
                per_project_running.insert(proj.clone(), *count);
            }
        }
        for q in &state.queue {
            *per_project_queued.entry(q.project_id.clone()).or_insert(0) += 1;
        }

        let mut all_projects: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for (proj, r) in &per_project_running {
            all_projects.entry(proj.clone()).or_insert((0, 0)).0 = *r;
        }
        for (proj, q) in &per_project_queued {
            all_projects.entry(proj.clone()).or_insert((0, 0)).1 = *q;
        }

        let global_cap = state.config.max_global_concurrent as f64;
        let per_proj_cap = state.config.max_per_project_concurrent as f64;

        let per_project_stats = all_projects
            .into_iter()
            .map(|(project_id, (r, q))| ProjectConcurrencyStats {
                project_id,
                running_count: r,
                queued_count: q,
                share_of_global_limit: r as f64 / global_cap,
                share_of_running: if running_count == 0 {
                    0.0
                } else {
                    r as f64 / running_count as f64
                },
                per_project_utilization: r as f64 / per_proj_cap,
            })
            .collect();

        SchedulerSnapshot {
            config: state.config,
            running_count,
            queued_count,
            running_tasks,
            per_project_running,
            per_project_stats,
            queue: state.queue.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::BUILTIN_WORKSPACE_PROJECT_ID;

    #[test]
    fn test_builtin_workspace_bypasses_per_project_limit_up_to_global_cap() {
        let sched = TaskScheduler::new(SchedulerConfig {
            max_global_concurrent: 3,
            max_per_project_concurrent: 1,
        });
        assert_eq!(
            sched.enqueue("ws-1", BUILTIN_WORKSPACE_PROJECT_ID, TaskPriority::Normal),
            ScheduleDecision::RunNow
        );
        assert_eq!(
            sched.enqueue("ws-2", BUILTIN_WORKSPACE_PROJECT_ID, TaskPriority::Normal),
            ScheduleDecision::RunNow
        );
        assert_eq!(
            sched.enqueue("ws-3", BUILTIN_WORKSPACE_PROJECT_ID, TaskPriority::Normal),
            ScheduleDecision::RunNow
        );
        // 4th hits global cap of 3
        assert!(matches!(
            sched.enqueue("ws-4", BUILTIN_WORKSPACE_PROJECT_ID, TaskPriority::Normal),
            ScheduleDecision::Queued { .. }
        ));
    }
}
