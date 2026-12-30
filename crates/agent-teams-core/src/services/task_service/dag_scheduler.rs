//! Task DAG dependency resolution, upstream handoff collection, scheduler slot management,
//! terminal-state telemetry recording, and queued task promotion.

use super::{QueuedLaunchSpec, TaskService};
use crate::dag::{self, TaskDag, UpstreamTaskResult};
use crate::git;
use crate::logging;
use crate::migrations::{TelemetryRun, TelemetryRunKind};
use crate::models::{Task, TaskStatus};
use crate::scheduler::{ScheduleDecision, TaskPriority};
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::HashSet;
use std::path::Path;
use uuid::Uuid;

/// Collects real changed file paths and diff counts from an upstream task's workspace.
/// Tasks that do not own workspace code diffs (e.g. shared team reviewers) or match their
/// launch baseline (read-only tasks on a dirty repo) return empty file lists.
fn collect_task_changed_files(
    task: &Task,
    baseline: Option<&git::WorkspaceBaseline>,
) -> (Vec<String>, i64, i64, i64) {
    if !task.tracks_code_diff() {
        return (
            Vec::new(),
            task.diff_files_count,
            task.diff_additions,
            task.diff_deletions,
        );
    }
    let workdir = task.workdir.trim();
    if workdir.is_empty() || !Path::new(workdir).exists() {
        return (
            Vec::new(),
            task.diff_files_count,
            task.diff_additions,
            task.diff_deletions,
        );
    }
    match git::get_diff_since_baseline(
        workdir,
        task.base_branch.as_deref(),
        &task.isolation_type,
        baseline,
    ) {
        Ok(outcome) if outcome.changed_since_baseline == Some(false) => (Vec::new(), 0, 0, 0),
        Ok(outcome) if outcome.diff.is_git_repo => {
            let diff = outcome.diff;
            let changed_files: Vec<String> = diff.files.into_iter().map(|f| f.path).collect();
            let files_count = if !changed_files.is_empty() {
                changed_files.len() as i64
            } else {
                task.diff_files_count
            };
            let additions = if diff.total_additions > 0 || !changed_files.is_empty() {
                diff.total_additions
            } else {
                task.diff_additions
            };
            let deletions = if diff.total_deletions > 0 || !changed_files.is_empty() {
                diff.total_deletions
            } else {
                task.diff_deletions
            };
            (changed_files, files_count, additions, deletions)
        }
        _ => (
            Vec::new(),
            task.diff_files_count,
            task.diff_additions,
            task.diff_deletions,
        ),
    }
}

impl TaskService {
    pub(super) fn build_dag_from_db(&self) -> Result<TaskDag> {
        let mut dag = TaskDag::new();
        for (tid, dep_id) in self.db.get_all_task_dependencies()? {
            let _ = dag.add_dependency(tid, dep_id);
        }
        Ok(dag)
    }

    pub(super) fn build_upstream_results(&self, upstream_ids: &[String]) -> Vec<UpstreamTaskResult> {
        let mut results = Vec::new();
        for dep_id in upstream_ids {
            if let Ok(Some(t)) = self.db.get_task(dep_id) {
                let baseline = self
                    .db
                    .get_task_workspace_baseline(&t.id)
                    .ok()
                    .flatten();
                let (changed_files, diff_files_count, diff_additions, diff_deletions) =
                    collect_task_changed_files(&t, baseline.as_ref());
                results.push(UpstreamTaskResult {
                    task_id: t.id,
                    title: t.title,
                    status: t.status,
                    branch_name: t.branch_name,
                    diff_files_count,
                    diff_additions,
                    diff_deletions,
                    final_summary: t.final_summary,
                    changed_files,
                });
            }
        }
        results
    }

    pub(super) fn rollback_failed_worker_launch(
        &self,
        task: &Task,
        step_text: &str,
        err: &anyhow::Error,
    ) {
        let err_msg = err.to_string();
        logging::warn_fields(
            "scheduler",
            "worker_launch_rollback",
            &[
                ("task_id", &task.id),
                ("project_id", &task.project_id),
                ("provider", &task.provider),
                ("error", &err_msg),
            ],
        );
        self.detach_and_stop_task_worker(&task.id);
        let _ = self.db.update_task_status_if(
            &task.id,
            &[TaskStatus::Running.as_str(), TaskStatus::Queued.as_str()],
            TaskStatus::Error.as_str(),
            Some(step_text),
            None,
            Some(&err_msg),
            None,
        );
        let _ = self.db.append_task_event(
            &task.id,
            TaskStatus::Error.as_str(),
            None,
            None,
            &err_msg,
        );
        self.on_task_terminal_state(Some(task), &task.id, TaskStatus::Error.as_str(), None, true);
        self.emit_tasks_changed();
    }

    pub(crate) fn launch_promoted_task(&self, initial_task_id: &str) {
        let mut pending: std::collections::VecDeque<String> = std::collections::VecDeque::new();
        pending.push_back(initial_task_id.to_string());

        while let Some(task_id) = pending.pop_front() {
            let Some(task) = self.db.get_task(&task_id).ok().flatten() else {
                let cancel_res = self.scheduler.cancel(&task_id);
                for next in cancel_res.promoted {
                    pending.push_back(next.task_id);
                }
                continue;
            };

            let step = format!("已获得并发槽位，正在启动 {} 子 Agent...", task.provider);
            let transitioned = self
                .db
                .update_task_status_if(
                    &task_id,
                    &[TaskStatus::Queued.as_str()],
                    TaskStatus::Running.as_str(),
                    Some(&step),
                    None,
                    None,
                    None,
                )
                .unwrap_or(false);
            if !transitioned {
                let cancel_res = self.scheduler.cancel(&task_id);
                for next in cancel_res.promoted {
                    pending.push_back(next.task_id);
                }
                continue;
            }

            let spec = self
                .queued_launches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&task_id)
                .unwrap_or_else(|| {
                    let default_inst = self
                        .db
                        .get_project(&task.project_id)
                        .ok()
                        .flatten()
                        .map(|p| p.default_instructions)
                        .unwrap_or_default();
                    let prompt = if default_inst.trim().is_empty() {
                        task.prompt.clone()
                    } else {
                        format!(
                            "{}\n\n[项目默认规范与约束]\n{}",
                            task.prompt,
                            default_inst.trim()
                        )
                    };
                    QueuedLaunchSpec {
                        prompt,
                        force_skip_permissions: false,
                        attachment_paths: vec![],
                        native_team: false,
                    }
                });

            let _ = self
                .db
                .append_task_event(&task_id, "scheduled", None, Some("scheduler"), &step);

            let refreshed = self.db.get_task(&task_id).ok().flatten().unwrap_or(task);
            logging::info_fields(
                "scheduler",
                "promoted_task_launching",
                &[
                    ("task_id", &refreshed.id),
                    ("project_id", &refreshed.project_id),
                    ("provider", &refreshed.provider),
                ],
            );
            self.emit_tasks_changed();

            if let Err(e) = self.spawn_worker_run(
                &refreshed,
                spec.prompt,
                spec.force_skip_permissions,
                spec.attachment_paths,
                spec.native_team,
            ) {
                self.rollback_failed_worker_launch(&refreshed, "排队任务启动失败", &e);
            }
        }
    }

    pub(crate) fn on_task_terminal_state(
        &self,
        task_opt: Option<&Task>,
        task_id: &str,
        terminal_status: &str,
        total_tokens: Option<i64>,
        record_telemetry: bool,
    ) -> bool {
        let now = Utc::now().timestamp_millis();
        let run_metrics = self.take_task_run_metrics(task_id).unwrap_or_default();

        // 1. Record telemetry run
        if record_telemetry {
            if let Some(task) = task_opt {
                let duration_ms = run_metrics
                    .started_at
                    .map(|s| (now - s).max(0))
                    .unwrap_or_else(|| (now - task.created_at).max(0));
                let tok = total_tokens.unwrap_or(task.total_tokens);
                let run = TelemetryRun {
                    id: Uuid::new_v4().to_string(),
                    run_kind: TelemetryRunKind::Worker,
                    task_id: Some(task.id.clone()),
                    project_id: Some(task.project_id.clone()),
                    provider: task.provider.clone(),
                    model: task.model.clone(),
                    status: terminal_status.to_string(),
                    input_tokens: 0,
                    output_tokens: 0,
                    total_tokens: tok,
                    duration_ms,
                    stall_count: run_metrics.stall_count,
                    retry_count: run_metrics.retry_count,
                    auto_settled: run_metrics.auto_settled,
                    created_at: now,
                };
                let dur_str = duration_ms.to_string();
                let tok_str = tok.to_string();
                let stall_str = run_metrics.stall_count.to_string();
                let retry_str = run_metrics.retry_count.to_string();
                let settled_str = if run_metrics.auto_settled {
                    "true"
                } else {
                    "false"
                };
                let fields = [
                    ("task_id", task.id.as_str()),
                    ("project_id", task.project_id.as_str()),
                    ("provider", task.provider.as_str()),
                    ("status", terminal_status),
                    ("duration_ms", dur_str.as_str()),
                    ("tokens", tok_str.as_str()),
                    ("stalls", stall_str.as_str()),
                    ("retries", retry_str.as_str()),
                    ("auto_settled", settled_str),
                ];
                if TaskStatus::parse(terminal_status) == Some(TaskStatus::Error) {
                    logging::warn_fields("worker", "run_finished", &fields);
                } else {
                    logging::info_fields("worker", "run_finished", &fields);
                }
                if let Err(e) = self.db.record_telemetry_run(&run) {
                    logging::warn("telemetry", &format!("记录遥测运行失败: {}", e));
                }
            }
        }

        // 2. Check DAG downstream unblocking (when done) or failure notification
        let terminal_enum = TaskStatus::parse(terminal_status);
        let promoted_dag_downstream = if terminal_enum == Some(TaskStatus::Done) {
            self.promote_ready_dag_dependents(task_id) > 0
        } else {
            if terminal_enum.is_some_and(TaskStatus::is_stopped_or_error) {
                self.mark_blocked_dag_dependents();
            }
            false
        };

        // 3. Release concurrency slot & automatically promote queued tasks
        let promoted = self.scheduler.mark_finished(task_id);
        for next_task in promoted {
            self.launch_promoted_task(&next_task.task_id);
        }

        // 4. Notify report batch tracker in case a stashed sibling batch can now flush
        self.notify_callback_batches_changed();

        promoted_dag_downstream
    }

    fn promote_ready_dag_dependents(&self, completed_task_id: &str) -> usize {
        let Ok(dag) = self.build_dag_from_db() else {
            return 0;
        };
        let direct_dependents = dag.dependents_of(completed_task_id);
        if direct_dependents.is_empty() {
            return 0;
        }
        let Ok(status_map) = self.db.list_task_status_map() else {
            return 0;
        };
        let ready_set: HashSet<String> = dag.ready_tasks(&status_map).into_iter().collect();
        let mut promoted_count = 0usize;

        for downstream_id in direct_dependents {
            if !ready_set.contains(&downstream_id) {
                continue;
            }
            let Some(downstream_task) = self.db.get_task(&downstream_id).ok().flatten() else {
                continue;
            };
            if !downstream_task.has_status(TaskStatus::Queued) {
                continue;
            }

            let _ = self.sync_shared_workdir_from_owner(&downstream_id);

            let upstream_ids = dag.dependencies_of(&downstream_id);
            let upstreams = self.build_upstream_results(&upstream_ids);
            let handoff = dag::build_handoff_context(&upstreams);

            if !handoff.is_empty() {
                let mut launches = self
                    .queued_launches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let entry = launches
                    .entry(downstream_id.clone())
                    .or_insert_with(|| QueuedLaunchSpec {
                        prompt: downstream_task.prompt.clone(),
                        force_skip_permissions: false,
                        attachment_paths: vec![],
                        native_team: false,
                    });
                if !entry.prompt.contains("<UPSTREAM_HANDOFF>") {
                    entry.prompt = format!("{}\n\n{}", handoff, entry.prompt);
                }
                let _ = self.db.append_task_event(
                    &downstream_id,
                    "dag_handoff",
                    None,
                    Some("dag"),
                    &format!(
                        "前置依赖全部完成，已注入 {} 个上游任务交接上下文",
                        upstreams.len()
                    ),
                );
            }

            match self.scheduler.enqueue(
                &downstream_id,
                &downstream_task.project_id,
                TaskPriority::Normal,
            ) {
                ScheduleDecision::RunNow => {
                    logging::info_fields(
                        "scheduler",
                        "dag_dependent_promoted",
                        &[
                            ("upstream_task_id", completed_task_id),
                            ("downstream_task_id", &downstream_id),
                            ("decision", "run_now"),
                        ],
                    );
                    self.launch_promoted_task(&downstream_id);
                    promoted_count += 1;
                }
                ScheduleDecision::Queued { position } => {
                    let pos_str = position.to_string();
                    logging::info_fields(
                        "scheduler",
                        "dag_dependent_promoted",
                        &[
                            ("upstream_task_id", completed_task_id),
                            ("downstream_task_id", &downstream_id),
                            ("decision", "queued"),
                            ("position", &pos_str),
                        ],
                    );
                    let step = format!("前置依赖已完成，排队等待槽位（第 {} 位）...", position);
                    let _ = self.db.update_task_status_if(
                        &downstream_id,
                        &[TaskStatus::Queued.as_str()],
                        TaskStatus::Queued.as_str(),
                        Some(&step),
                        None,
                        None,
                        None,
                    );
                    self.emit_task_updated(&downstream_id);
                    promoted_count += 1;
                }
            }
        }
        promoted_count
    }

    fn mark_blocked_dag_dependents(&self) {
        let Ok(dag) = self.build_dag_from_db() else {
            return;
        };
        let Ok(status_map) = self.db.list_task_status_map() else {
            return;
        };
        let blocked = dag.blocked_downstream_tasks(&status_map);
        for (downstream_id, failed_ids) in blocked {
            let blockers = failed_ids
                .iter()
                .map(|id| id.chars().take(8).collect::<String>())
                .collect::<Vec<_>>()
                .join(", ");
            logging::warn_fields(
                "scheduler",
                "dag_dependent_blocked",
                &[
                    ("downstream_task_id", &downstream_id),
                    ("failed_upstreams", &blockers),
                ],
            );
            let note = format!(
                "前置依赖任务异常阻塞（{}），修复/重跑前置任务后可继续",
                blockers
            );
            let _ = self.db.update_task_status_if(
                &downstream_id,
                &[TaskStatus::Queued.as_str()],
                TaskStatus::Queued.as_str(),
                Some(&note),
                None,
                None,
                Some(&note),
            );
            self.emit_task_updated(&downstream_id);
        }
    }

    /// Routes a task execution turn (`send_to_task`, `wake_task_for_team_handoff`, `resume_task`)
    /// through `self.scheduler.enqueue` so global & per-project concurrency caps are never bypassed.
    pub(super) fn schedule_and_launch_task_run(
        &self,
        task_id: &str,
        running_step: &str,
        fail_step: &str,
        spec: QueuedLaunchSpec,
    ) -> Result<Task> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;

        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(task_id.to_string(), spec);

        match self
            .scheduler
            .enqueue(task_id, &task.project_id, TaskPriority::Normal)
        {
            ScheduleDecision::RunNow => {
                self.db.update_task_status(
                    task_id,
                    TaskStatus::Running.as_str(),
                    Some(running_step),
                    None,
                    None,
                    None,
                )?;
                let _ = self.sync_shared_workdir_from_owner(task_id);
                let refreshed = self
                    .db
                    .get_task(task_id)?
                    .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
                let launch = self
                    .queued_launches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(task_id);
                self.emit_tasks_changed();
                if let Some(s) = launch {
                    if let Err(e) = self.spawn_worker_run(
                        &refreshed,
                        s.prompt,
                        s.force_skip_permissions,
                        s.attachment_paths,
                        s.native_team,
                    ) {
                        self.rollback_failed_worker_launch(&refreshed, fail_step, &e);
                        return Err(e);
                    }
                }
                Ok(refreshed)
            }
            ScheduleDecision::Queued { position } => {
                let step = format!("并发槽位已满，排队等待中（第 {} 位）...", position);
                self.db.update_task_status(
                    task_id,
                    TaskStatus::Queued.as_str(),
                    Some(&step),
                    None,
                    None,
                    None,
                )?;
                let refreshed = self
                    .db
                    .get_task(task_id)?
                    .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
                self.emit_tasks_changed();
                Ok(refreshed)
            }
        }
    }
}
