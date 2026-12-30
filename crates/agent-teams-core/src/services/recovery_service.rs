//! Dedicated startup crash-recovery & consistency verification service (`AGENTS.md §1.2, §1.8`).
//!
//! Coordinates the full restart recovery pipeline with explicit dependency injection:
//! 1. Reconciles interrupted tasks (`running | queued | waiting_input` -> `stopped`) and stale
//!    `active` teams (`completed` / `paused`) via `recovery::reconcile_interrupted_tasks`.
//! 2. Validates and safely repairs interrupted tasks' Git worktrees / workdirs (never deleting
//!    non-empty directories and never touching `done` or `archived` tasks).
//! 3. Scans and reconciles interrupted `WorkflowRun`s (`Running | Verifying | Delivering` ->
//!    `Paused` / `AwaitingGate` / `Completed`), cleans dangling `Running` steps on `Paused` runs,
//!    and idempotently re-hydrates lost in-memory `workflow_gate` approval cards for `AwaitingGate`
//!    runs after restart.
//! 4. Exposes live-filtered `StartupRecoveryState` so one-click or automatic resume is strictly
//!    idempotent and never re-dispatches completed, archived, or worktree-blocked tasks.

use crate::db::Database;
use crate::git::{self, WorktreeRepairOutcome};
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::models::{
    Task, TaskStatus, TeamDetail, TeamStatus, WorkflowRun, WorkflowRunStatus, WorkflowStepStatus,
};
use crate::recovery::{RecoveryReport, RECOVERY_EVENT_TYPE};
use crate::services::workflow_service::{
    register_workflow_gate_card, step_requires_irreversible_gate,
};
use crate::worker::approval::ApprovalBroker;
use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Interrupted tasks, teams & workflows detected at application startup that can be resumed in
/// one click (or automatically when `AppSettings::auto_resume_interrupted` is enabled).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupRecoveryState {
    pub standalone_task_ids: Vec<String>,
    pub team_ids: Vec<String>,
    #[serde(default)]
    pub workflow_run_ids: Vec<String>,
    #[serde(default)]
    pub awaiting_gate_workflow_ids: Vec<String>,
    #[serde(default)]
    pub repaired_worktree_task_ids: Vec<String>,
    #[serde(default)]
    pub blocked_worktree_task_ids: Vec<String>,
}

/// Summary returned after resuming interrupted tasks, teams & workflows from startup recovery.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeInterruptedResult {
    pub resumed_tasks: usize,
    pub resumed_teams: usize,
    #[serde(default)]
    pub resumed_workflows: usize,
    pub failed: usize,
}

/// Outcome of checking / repairing an interrupted task's worktree or workdir consistency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeConsistencyOutcome {
    Healthy,
    Repaired { detail: String },
    Blocked { reason: String },
}

/// Structured audit report returned by `StartupRecoveryService::run_startup_recovery`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupRecoveryReport {
    pub task_report: RecoveryReport,
    pub recovered_workflow_ids: Vec<String>,
    pub awaiting_gate_workflow_ids: Vec<String>,
    pub converged_completed_workflow_ids: Vec<String>,
    pub repaired_worktree_task_ids: Vec<String>,
    pub blocked_worktree_task_ids: Vec<String>,
}

struct WorkflowRecoveryDetails {
    recovered_runs: Vec<WorkflowRun>,
    resumable_paused_ids: Vec<String>,
    awaiting_gate_ids: Vec<String>,
    converged_completed_ids: Vec<String>,
}

/// Standalone crash-recovery service wired into `Orchestrator` at startup.
pub struct StartupRecoveryService {
    db: Arc<Database>,
    approvals: Arc<ApprovalBroker>,
    host: Arc<dyn HostBridge>,
    worktrees_root: PathBuf,
    pending_state: Mutex<Option<StartupRecoveryState>>,
    last_report: Mutex<Option<StartupRecoveryReport>>,
}

impl StartupRecoveryService {
    pub fn new(
        db: Arc<Database>,
        approvals: Arc<ApprovalBroker>,
        host: Arc<dyn HostBridge>,
        worktrees_root: PathBuf,
    ) -> Self {
        Self {
            db,
            approvals,
            host,
            worktrees_root,
            pending_state: Mutex::new(None),
            last_report: Mutex::new(None),
        }
    }

    /// Executes the full idempotent startup crash-recovery pipeline:
    /// 1. Reconciles interrupted tasks & teams not present in `active_task_ids`.
    /// 2. Validates & safely repairs worktrees for newly recovered interrupted tasks.
    /// 3. Recovers interrupted workflows & re-hydrates missing `AwaitingGate` approval cards.
    /// 4. Updates pending `StartupRecoveryState` & diagnostic `StartupRecoveryReport`.
    pub fn run_startup_recovery(
        &self,
        active_task_ids: &HashSet<String>,
    ) -> Result<StartupRecoveryReport> {
        // Phase A: Reconcile interrupted tasks & stale active teams
        let task_report = self.db.reconcile_interrupted_tasks(active_task_ids)?;
        logging::info("recovery", &task_report.summary);

        // Phase B: Worktree consistency check & safe repair for recovered interrupted tasks
        let (repaired_worktree_task_ids, blocked_worktree_task_ids) =
            self.validate_and_repair_interrupted_worktrees(&task_report.recovered_task_ids);
        let blocked_set: HashSet<&str> = blocked_worktree_task_ids
            .iter()
            .map(String::as_str)
            .collect();

        // Phase C: Reconcile interrupted workflows & re-hydrate AwaitingGate cards
        let wf_details = self
            .recover_interrupted_workflows_internal(&blocked_set)
            .map_err(|e| anyhow::anyhow!(e))?;

        let recovered_workflow_ids: Vec<String> = wf_details
            .recovered_runs
            .iter()
            .map(|r| r.id.clone())
            .collect();

        // Phase D: Build resumable StartupRecoveryState (excluding worktree-blocked items)
        let standalone_task_ids: Vec<String> = task_report
            .recovered_standalone_task_ids
            .iter()
            .filter(|id| !blocked_set.contains(id.as_str()))
            .cloned()
            .collect();

        let team_ids: Vec<String> = task_report
            .recovered_paused_team_ids
            .iter()
            .filter(|tid| self.team_has_resumable_unblocked_member(tid, &blocked_set))
            .cloned()
            .collect();

        let workflow_run_ids = wf_details.resumable_paused_ids;
        let awaiting_gate_workflow_ids = wf_details.awaiting_gate_ids;

        if !standalone_task_ids.is_empty()
            || !team_ids.is_empty()
            || !workflow_run_ids.is_empty()
        {
            let mut guard = self
                .pending_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = guard.get_or_insert_with(StartupRecoveryState::default);
            extend_unique(&mut entry.standalone_task_ids, &standalone_task_ids);
            extend_unique(&mut entry.team_ids, &team_ids);
            extend_unique(&mut entry.workflow_run_ids, &workflow_run_ids);
            extend_unique(
                &mut entry.awaiting_gate_workflow_ids,
                &awaiting_gate_workflow_ids,
            );
            extend_unique(
                &mut entry.repaired_worktree_task_ids,
                &repaired_worktree_task_ids,
            );
            extend_unique(
                &mut entry.blocked_worktree_task_ids,
                &blocked_worktree_task_ids,
            );
        }

        let report = StartupRecoveryReport {
            task_report,
            recovered_workflow_ids,
            awaiting_gate_workflow_ids,
            converged_completed_workflow_ids: wf_details.converged_completed_ids,
            repaired_worktree_task_ids,
            blocked_worktree_task_ids,
        };

        if let Ok(mut guard) = self.last_report.lock() {
            *guard = Some(report.clone());
        }

        Ok(report)
    }

    /// Scans persisted SQLite `WorkflowRun`s and safely recovers interrupted pipelines:
    /// - `Completed | Cancelled`: strictly untouched (never re-dispatched).
    /// - `Running | Verifying | Delivering`: reconciles dangling steps and safely converges to
    ///   `Paused`, `AwaitingGate` (for irreversible checkpoints, registering a gate card), or
    ///   `Completed` (when `current_step_index` already passed all `Passed | Skipped` steps).
    /// - `AwaitingGate`: idempotently re-hydrates its in-memory `workflow_gate` approval card if
    ///   missing from `ApprovalBroker` after a restart.
    /// - `Paused`: reconciles any inconsistent dangling `Running` step to `Pending` without
    ///   re-queuing a user-paused workflow.
    pub fn recover_interrupted_workflows(&self) -> Result<Vec<WorkflowRun>, String> {
        let empty_blocked = HashSet::new();
        self.recover_interrupted_workflows_internal(&empty_blocked)
            .map(|d| d.recovered_runs)
    }

    fn recover_interrupted_workflows_internal(
        &self,
        blocked_worktree_task_ids: &HashSet<&str>,
    ) -> Result<WorkflowRecoveryDetails, String> {
        let all_runs = self
            .db
            .list_workflow_runs(None)
            .map_err(|e| format!("扫描中断工作流失败: {}", e))?;

        let now = Utc::now().timestamp_millis();
        let mut recovered_runs = Vec::new();
        let mut resumable_paused_ids = Vec::new();
        let mut awaiting_gate_ids = Vec::new();
        let mut converged_completed_ids = Vec::new();

        for mut run in all_runs {
            if run.status.is_terminal() {
                continue;
            }

            let idx = run.current_step_index.max(0) as usize;

            if run.status == WorkflowRunStatus::Paused {
                // Consistency hygiene: a Paused workflow must not keep dangling Running steps.
                let mut repaired_any = false;
                for step in &mut run.steps {
                    if step.status == WorkflowStepStatus::Running {
                        step.status = WorkflowStepStatus::Pending;
                        step.updated_at = now;
                        self.db
                            .update_workflow_step(step)
                            .map_err(|e| format!("清理暂停工作流残留运行步骤失败: {}", e))?;
                        repaired_any = true;
                    }
                }
                if repaired_any {
                    emit_serialized(
                        self.host.as_ref(),
                        "workflow-run-updated",
                        &json!({ "workflowRun": &run }),
                    );
                }
                continue;
            }

            if run.status == WorkflowRunStatus::AwaitingGate {
                // Clean up any stray Running step outside the active gate step.
                for (i, step) in run.steps.iter_mut().enumerate() {
                    if i != idx && step.status == WorkflowStepStatus::Running {
                        step.status = WorkflowStepStatus::Pending;
                        step.updated_at = now;
                        self.db
                            .update_workflow_step(step)
                            .map_err(|e| format!("清理闸门工作流残留步骤失败: {}", e))?;
                    }
                }

                if idx < run.steps.len() {
                    if run.steps[idx].status != WorkflowStepStatus::AwaitingGate {
                        run.steps[idx].status = WorkflowStepStatus::AwaitingGate;
                        run.steps[idx].updated_at = now;
                        self.db
                            .update_workflow_step(&run.steps[idx])
                            .map_err(|e| format!("修复工作流闸门步骤状态失败: {}", e))?;
                    }
                    let step = &run.steps[idx];
                    if !self.approvals.has_workflow_gate(&run.id, &step.id) {
                        let meta = json!({
                            "workflowRunId": run.id,
                            "workflowStepId": step.id,
                            "stepName": step.name,
                            "stepKind": step.kind,
                            "command": step.command,
                            "irreversible": true,
                            "recoveredAfterRestart": true,
                        });
                        register_workflow_gate_card(
                            &self.db,
                            &self.approvals,
                            self.host.as_ref(),
                            &run,
                            step,
                            "应用重启后已恢复等待确认的不可逆闸门，请确认后继续",
                            meta,
                        );
                        let _ = self.db.record_audit_log(
                            step.linked_task_id.as_deref(),
                            "workflow_gate_rehydrated",
                            &run.id,
                            run.status.as_str(),
                            &format!("rehydrated gate step_index={}", idx),
                        );
                        awaiting_gate_ids.push(run.id.clone());
                        recovered_runs.push(run);
                    }
                }
                continue;
            }

            // Active workflow interrupted by unexpected exit: Running | Verifying | Delivering
            if !run.status.is_active() {
                continue;
            }

            // Reconcile any stray Running steps outside current_step_index while preserving Passed/Skipped.
            for (i, step) in run.steps.iter_mut().enumerate() {
                if i != idx && step.status == WorkflowStepStatus::Running {
                    step.status = WorkflowStepStatus::Pending;
                    step.updated_at = now;
                    self.db
                        .update_workflow_step(step)
                        .map_err(|e| format!("清理中断工作流残留运行步骤失败: {}", e))?;
                }
            }

            let mut register_gate = false;
            let mut linked_task_blocked = false;
            let mut linked_task_note = String::new();

            if idx >= run.steps.len() {
                let all_settled_ok = !run.steps.is_empty()
                    && run.steps.iter().all(|s| {
                        matches!(
                            s.status,
                            WorkflowStepStatus::Passed | WorkflowStepStatus::Skipped
                        )
                    });
                if all_settled_ok {
                    run.status = WorkflowRunStatus::Completed;
                    converged_completed_ids.push(run.id.clone());
                } else {
                    run.status = WorkflowRunStatus::Paused;
                }
            } else {
                if let Some(ref tid) = run.steps[idx].linked_task_id {
                    if blocked_worktree_task_ids.contains(tid.as_str()) {
                        linked_task_blocked = true;
                        linked_task_note = format!(" linked_task_worktree_blocked={}", tid);
                    } else if let Ok(Some(task)) = self.db.get_task(tid) {
                        if let Some(st) = TaskStatus::from_str_opt(&task.status) {
                            if st.is_completed_or_archived() {
                                linked_task_note = format!(
                                    " linked_task_settled={}({})",
                                    tid,
                                    st.as_str()
                                );
                            }
                        }
                    }
                }

                if step_requires_irreversible_gate(&run.steps[idx]) {
                    run.steps[idx].status = WorkflowStepStatus::AwaitingGate;
                    run.status = WorkflowRunStatus::AwaitingGate;
                    register_gate = true;
                } else {
                    if run.steps[idx].status == WorkflowStepStatus::Running {
                        run.steps[idx].status = WorkflowStepStatus::Pending;
                    }
                    run.status = WorkflowRunStatus::Paused;
                }
                run.steps[idx].updated_at = now;
                self.db
                    .update_workflow_step(&run.steps[idx])
                    .map_err(|e| format!("恢复工作流步骤失败: {}", e))?;
            }

            run.updated_at = now;
            self.db
                .update_workflow_run(&run)
                .map_err(|e| format!("恢复工作流状态失败: {}", e))?;

            let _ = self.db.record_audit_log(
                run.steps.get(idx).and_then(|s| s.linked_task_id.as_deref()),
                "workflow_recovered",
                &run.id,
                run.status.as_str(),
                &format!(
                    "recovered at step_index={}{}",
                    run.current_step_index, linked_task_note
                ),
            );
            emit_serialized(
                self.host.as_ref(),
                "workflow-run-updated",
                &json!({ "workflowRun": &run }),
            );

            if register_gate && idx < run.steps.len() {
                let step = &run.steps[idx];
                if !self.approvals.has_workflow_gate(&run.id, &step.id) {
                    let meta = json!({
                        "workflowRunId": run.id,
                        "workflowStepId": step.id,
                        "stepName": step.name,
                        "stepKind": step.kind,
                        "command": step.command,
                        "irreversible": true,
                        "recoveredAfterRestart": true,
                    });
                    register_workflow_gate_card(
                        &self.db,
                        &self.approvals,
                        self.host.as_ref(),
                        &run,
                        step,
                        "应用重启后恢复到不可逆确认闸门，请确认后继续",
                        meta,
                    );
                }
                awaiting_gate_ids.push(run.id.clone());
            } else if run.status == WorkflowRunStatus::Paused && !linked_task_blocked {
                resumable_paused_ids.push(run.id.clone());
            }

            recovered_runs.push(run);
        }

        if !recovered_runs.is_empty() {
            logging::info(
                "workflow-recovery",
                &format!(
                    "启动恢复了 {} 个工作流（可续跑暂停 {}，待确认闸门 {}，已收敛完成 {}）",
                    recovered_runs.len(),
                    resumable_paused_ids.len(),
                    awaiting_gate_ids.len(),
                    converged_completed_ids.len()
                ),
            );
        }

        Ok(WorkflowRecoveryDetails {
            recovered_runs,
            resumable_paused_ids,
            awaiting_gate_ids,
            converged_completed_ids,
        })
    }

    /// Validates and safely repairs a single task's worktree or working directory.
    ///
    /// Guarantees:
    /// - Completed or archived tasks are never modified or repaired.
    /// - Non-empty corrupted directories are never deleted.
    pub fn validate_and_repair_task_worktree(&self, task: &Task) -> WorktreeConsistencyOutcome {
        if TaskStatus::from_str_opt(&task.status).is_some_and(TaskStatus::is_completed_or_archived) {
            return WorktreeConsistencyOutcome::Healthy;
        }

        let workdir = task.workdir.trim();
        if workdir.is_empty() {
            return WorktreeConsistencyOutcome::Blocked {
                reason: "任务工作目录为空，无法恢复执行".to_string(),
            };
        }

        let project = self.db.get_project(&task.project_id).ok().flatten();

        match task.isolation_type.as_str() {
            "worktree" => {
                let wt_path = Path::new(workdir);
                if wt_path.is_dir() && wt_path.join(".git").exists() && git::is_git_repo(workdir) {
                    return WorktreeConsistencyOutcome::Healthy;
                }
                let Some(proj) = project else {
                    return WorktreeConsistencyOutcome::Blocked {
                        reason: format!(
                            "任务所属项目 {} 不存在，无法校验或恢复 Worktree",
                            task.project_id
                        ),
                    };
                };
                match git::repair_missing_worktree(
                    &proj.path,
                    workdir,
                    task.branch_name.as_deref(),
                    &self.worktrees_root,
                ) {
                    Ok(WorktreeRepairOutcome::Healthy) => WorktreeConsistencyOutcome::Healthy,
                    Ok(WorktreeRepairOutcome::ReattachedExistingBranch { branch }) => {
                        let _ = git::prepare_worktree_shared_caches(
                            &proj.path,
                            workdir,
                            self.db.caches_root(),
                            None,
                        );
                        WorktreeConsistencyOutcome::Repaired {
                            detail: format!(
                                "检测到 Worktree 缺失，已按已有分支 {} 自动重挂恢复工作区: {}",
                                branch, workdir
                            ),
                        }
                    }
                    Ok(WorktreeRepairOutcome::CreatedFreshBranch { branch }) => {
                        let _ = git::prepare_worktree_shared_caches(
                            &proj.path,
                            workdir,
                            self.db.caches_root(),
                            None,
                        );
                        WorktreeConsistencyOutcome::Repaired {
                            detail: format!(
                                "检测到中断时 Worktree 未完成创建，已重建分支 {} 工作区: {}",
                                branch, workdir
                            ),
                        }
                    }
                    Err(err) => WorktreeConsistencyOutcome::Blocked {
                        reason: err.to_string(),
                    },
                }
            }
            "main_branch" => {
                if !Path::new(workdir).is_dir() || !git::is_git_repo(workdir) {
                    return WorktreeConsistencyOutcome::Blocked {
                        reason: format!("主目录工作空间不存在或不是有效的 Git 仓库: {}", workdir),
                    };
                }
                let Some(expected_branch) = task
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return WorktreeConsistencyOutcome::Blocked {
                        reason: "主目录特性分支任务缺少有效的目标分支名，已按安全底线阻断自动恢复。"
                            .to_string(),
                    };
                };
                let current = git::current_branch(workdir);
                if current.as_deref() == Some(expected_branch) {
                    return WorktreeConsistencyOutcome::Healthy;
                }
                if !git::branch_exists(workdir, expected_branch) {
                    return WorktreeConsistencyOutcome::Blocked {
                        reason: format!(
                            "主目录任务分支 {} 已不存在（当前位于 {}），已按安全底线阻断自动恢复。",
                            expected_branch,
                            current.as_deref().unwrap_or("HEAD")
                        ),
                    };
                }
                let occupied_by_other = self
                    .db
                    .list_tasks_for_project(&task.project_id)
                    .unwrap_or_default()
                    .into_iter()
                    .any(|other| {
                        other.id != task.id
                            && other.is_main_branch_workspace()
                            && !git::tasks_share_workspace(&other, task)
                    });
                if occupied_by_other {
                    return WorktreeConsistencyOutcome::Blocked {
                        reason: format!(
                            "主目录当前被其他特性分支任务占用（当前位于 {}），无法自动切回分支 {}。",
                            current.as_deref().unwrap_or("HEAD"),
                            expected_branch
                        ),
                    };
                }
                if git::is_dirty(workdir) {
                    return WorktreeConsistencyOutcome::Blocked {
                        reason: format!(
                            "主目录当前处于分支 {} 且存在未提交的本地改动，无法自动切回任务分支 {}；请先处理本地改动后手动恢复。",
                            current.as_deref().unwrap_or("HEAD"),
                            expected_branch
                        ),
                    };
                }
                match git::checkout_existing_branch(workdir, expected_branch) {
                    Ok(()) => WorktreeConsistencyOutcome::Repaired {
                        detail: format!(
                            "检测到主目录分支偏离（原为 {}），已安全切回任务分支 {}。",
                            current.as_deref().unwrap_or("HEAD"),
                            expected_branch
                        ),
                    },
                    Err(err) => WorktreeConsistencyOutcome::Blocked {
                        reason: format!(
                            "主目录当前处于分支 {}，自动切回任务分支 {} 失败: {}",
                            current.as_deref().unwrap_or("HEAD"),
                            expected_branch,
                            err
                        ),
                    },
                }
            }
            "shared" => {
                if Path::new(workdir).is_dir() {
                    return WorktreeConsistencyOutcome::Healthy;
                }
                if let Some(ref owner_id) = task.inherit_workdir_from {
                    if let Ok(Some(owner)) = self.db.get_task(owner_id) {
                        if Path::new(&owner.workdir).is_dir() {
                            let _ = self.db.update_task_workdir_and_isolation(
                                &task.id,
                                "shared",
                                &owner.workdir,
                                owner.branch_name.as_deref().or(task.base_branch.as_deref()),
                            );
                            return WorktreeConsistencyOutcome::Repaired {
                                detail: format!(
                                    "已重新对齐共享工作目录至上游任务 {} 的目录: {}",
                                    owner_id, owner.workdir
                                ),
                            };
                        }
                    }
                }
                WorktreeConsistencyOutcome::Blocked {
                    reason: format!("共享工作区目录不存在: {}", workdir),
                }
            }
            _ => {
                if Path::new(workdir).is_dir() {
                    return WorktreeConsistencyOutcome::Healthy;
                }
                if let Some(ref proj) = project {
                    if proj.is_builtin_workspace() {
                        let proj_root = Path::new(&proj.path);
                        if Path::new(workdir).starts_with(proj_root)
                            && std::fs::create_dir_all(workdir).is_ok()
                        {
                            return WorktreeConsistencyOutcome::Repaired {
                                detail: format!("已自动重建通用工作区子目录: {}", workdir),
                            };
                        }
                    }
                }
                WorktreeConsistencyOutcome::Blocked {
                    reason: format!("工作目录不存在: {}", workdir),
                }
            }
        }
    }

    fn validate_and_repair_interrupted_worktrees(
        &self,
        recovered_task_ids: &[String],
    ) -> (Vec<String>, Vec<String>) {
        if recovered_task_ids.is_empty() {
            return (Vec::new(), Vec::new());
        }

        let mut tasks: Vec<Task> = recovered_task_ids
            .iter()
            .filter_map(|id| self.db.get_task(id).ok().flatten())
            .collect();

        // Repair feature-branch workspace owners BEFORE shared-workdir dependents so dependents see repaired dirs.
        tasks.sort_by_key(|t| match t.isolation_type.as_str() {
            "worktree" | "main_branch" => 0u8,
            "direct" => 1u8,
            _ => 2u8,
        });

        let mut repaired = Vec::new();
        let mut blocked = Vec::new();

        for task in &tasks {
            match self.validate_and_repair_task_worktree(task) {
                WorktreeConsistencyOutcome::Healthy => {}
                WorktreeConsistencyOutcome::Repaired { detail } => {
                    logging::info(
                        "recovery",
                        &format!("任务 {} 工作区一致性修复完成: {}", task.id, detail),
                    );
                    let _ = self.db.append_task_event(
                        &task.id,
                        RECOVERY_EVENT_TYPE,
                        None,
                        Some("worktree_repair"),
                        &detail,
                    );
                    let _ = self.db.record_audit_log(
                        Some(&task.id),
                        "worktree_repaired",
                        &task.workdir,
                        "repaired",
                        &detail,
                    );
                    repaired.push(task.id.clone());
                }
                WorktreeConsistencyOutcome::Blocked { reason } => {
                    logging::warn(
                        "recovery",
                        &format!("任务 {} 工作区一致性校验未通过（已跳过自动续跑）: {}", task.id, reason),
                    );
                    let step_note = format!("启动恢复检测到工作区异常，请人工核查：{}", reason);
                    let _ = self.db.update_task_status_if(
                        &task.id,
                        &[TaskStatus::Stopped.as_str()],
                        TaskStatus::Stopped.as_str(),
                        Some(&step_note),
                        None,
                        None,
                        None,
                    );
                    let _ = self.db.append_task_event(
                        &task.id,
                        RECOVERY_EVENT_TYPE,
                        None,
                        Some("worktree_blocked"),
                        &step_note,
                    );
                    let _ = self.db.record_audit_log(
                        Some(&task.id),
                        "worktree_recovery_blocked",
                        &task.workdir,
                        "blocked",
                        &reason,
                    );
                    blocked.push(task.id.clone());
                }
            }
        }

        (repaired, blocked)
    }

    fn team_has_resumable_unblocked_member(
        &self,
        team_id: &str,
        blocked_set: &HashSet<&str>,
    ) -> bool {
        let Ok(members) = self.db.list_tasks_for_team(team_id) else {
            return false;
        };
        let has_stopped_unblocked = members.iter().any(|m| {
            matches!(
                TaskStatus::from_str_opt(&m.status),
                Some(TaskStatus::Stopped | TaskStatus::Error)
            ) && !blocked_set.contains(m.id.as_str())
        });
        if has_stopped_unblocked {
            return true;
        }
        let has_any_stopped = members.iter().any(|m| {
            matches!(
                TaskStatus::from_str_opt(&m.status),
                Some(TaskStatus::Stopped | TaskStatus::Error)
            )
        });
        // If no stopped/error members exist, fall back to whether a standby member is waiting.
        !has_any_stopped
            && members.iter().any(|m| {
                TaskStatus::from_str_opt(&m.status) == Some(TaskStatus::Standby)
                    && !blocked_set.contains(m.id.as_str())
            })
    }

    /// Returns any currently pending startup recovery items after re-verifying live DB status.
    /// Returns `None` once no resumable standalone tasks, teams, or workflows remain.
    pub fn get_pending_recovery(&self) -> Option<StartupRecoveryState> {
        let guard = self
            .pending_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let state = guard.as_ref()?;

        let standalone_task_ids: Vec<String> = state
            .standalone_task_ids
            .iter()
            .filter(|id| {
                self.db
                    .get_task(id)
                    .ok()
                    .flatten()
                    .and_then(|t| TaskStatus::from_str_opt(&t.status))
                    == Some(TaskStatus::Stopped)
            })
            .cloned()
            .collect();

        let team_ids: Vec<String> = state
            .team_ids
            .iter()
            .filter(|id| {
                self.db
                    .get_team(id)
                    .ok()
                    .flatten()
                    .and_then(|t| TeamStatus::from_str_opt(&t.status))
                    == Some(TeamStatus::Paused)
            })
            .cloned()
            .collect();

        let workflow_run_ids: Vec<String> = state
            .workflow_run_ids
            .iter()
            .filter(|id| {
                self.db
                    .get_workflow_run(id)
                    .ok()
                    .flatten()
                    .map(|r| r.status == WorkflowRunStatus::Paused)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();

        let awaiting_gate_workflow_ids: Vec<String> = state
            .awaiting_gate_workflow_ids
            .iter()
            .filter(|id| {
                self.db
                    .get_workflow_run(id)
                    .ok()
                    .flatten()
                    .map(|r| r.status == WorkflowRunStatus::AwaitingGate)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();

        let blocked_worktree_task_ids: Vec<String> = state
            .blocked_worktree_task_ids
            .iter()
            .filter(|id| {
                self.db
                    .get_task(id)
                    .ok()
                    .flatten()
                    .and_then(|t| TaskStatus::from_str_opt(&t.status))
                    == Some(TaskStatus::Stopped)
            })
            .cloned()
            .collect();

        if standalone_task_ids.is_empty()
            && team_ids.is_empty()
            && workflow_run_ids.is_empty()
        {
            None
        } else {
            Some(StartupRecoveryState {
                standalone_task_ids,
                team_ids,
                workflow_run_ids,
                awaiting_gate_workflow_ids,
                repaired_worktree_task_ids: state.repaired_worktree_task_ids.clone(),
                blocked_worktree_task_ids,
            })
        }
    }

    pub fn last_report(&self) -> Option<StartupRecoveryReport> {
        self.last_report
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Atomically takes and clears pending startup recovery state (ensures idempotent resume).
    pub fn take_pending_recovery(&self) -> Option<StartupRecoveryState> {
        let mut guard = self
            .pending_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.take()
    }

    pub fn dismiss(&self) {
        if let Ok(mut guard) = self.pending_state.lock() {
            *guard = None;
        }
        emit_serialized(
            self.host.as_ref(),
            "startup-recovery-changed",
            &Option::<StartupRecoveryState>::None,
        );
    }

    /// Resumes all startup-interrupted standalone tasks, paused teams & paused workflows
    /// atomically and idempotently via injected execution callbacks:
    /// - Completed (`done`), `archived`, or already-running tasks are never re-dispatched.
    /// - Completed or `disbanded` teams are never re-activated.
    /// - `Completed`, `Cancelled`, or `AwaitingGate` workflows are never bypassed or re-dispatched.
    /// - Tasks linked to a recovered workflow are deduplicated against standalone/team resumes.
    pub fn resume_interrupted_work<FTask, FTeam, FWorkflow>(
        &self,
        mut resume_task: FTask,
        mut resume_team: FTeam,
        mut resume_workflow: FWorkflow,
    ) -> Result<ResumeInterruptedResult>
    where
        FTask: FnMut(&str, &str) -> Result<()>,
        FTeam: FnMut(&str) -> Result<TeamDetail>,
        FWorkflow: FnMut(&str) -> std::result::Result<WorkflowRun, String>,
    {
        let Some(state) = self.take_pending_recovery() else {
            emit_serialized(
                self.host.as_ref(),
                "startup-recovery-changed",
                &Option::<StartupRecoveryState>::None,
            );
            return Ok(ResumeInterruptedResult::default());
        };

        let mut result = ResumeInterruptedResult::default();
        let mut resumed_task_ids: HashSet<String> = HashSet::new();
        let mut resumed_team_ids: HashSet<String> = HashSet::new();

        self.resume_standalone_tasks(
            &state.standalone_task_ids,
            &mut resume_task,
            &mut resumed_task_ids,
            &mut result,
        );
        self.resume_paused_teams(
            &state.team_ids,
            &mut resume_team,
            &mut resumed_task_ids,
            &mut resumed_team_ids,
            &mut result,
        );
        self.resume_paused_workflows(
            &state.workflow_run_ids,
            &mut resume_task,
            &mut resume_team,
            &mut resume_workflow,
            &mut resumed_task_ids,
            &mut resumed_team_ids,
            &mut result,
        );

        emit_serialized(
            self.host.as_ref(),
            "startup-recovery-changed",
            &Option::<StartupRecoveryState>::None,
        );
        Ok(result)
    }

    fn resume_standalone_tasks<FTask>(
        &self,
        task_ids: &[String],
        resume_task: &mut FTask,
        resumed_task_ids: &mut HashSet<String>,
        result: &mut ResumeInterruptedResult,
    ) where
        FTask: FnMut(&str, &str) -> Result<()>,
    {
        for task_id in task_ids {
            let Ok(Some(task)) = self.db.get_task(task_id) else {
                continue;
            };
            if TaskStatus::from_str_opt(&task.status) != Some(TaskStatus::Stopped) {
                continue;
            }
            if let WorktreeConsistencyOutcome::Blocked { reason } =
                self.validate_and_repair_task_worktree(&task)
            {
                logging::warn(
                    "recovery",
                    &format!("跳过工作区异常的中断任务 {}: {}", task_id, reason),
                );
                result.failed += 1;
                continue;
            }
            match resume_task(
                task_id,
                "上次运行因应用重启被中断，请从断点继续完成原任务。",
            ) {
                Ok(()) => {
                    result.resumed_tasks += 1;
                    resumed_task_ids.insert(task_id.clone());
                }
                Err(e) => {
                    logging::warn(
                        "recovery",
                        &format!("自动/批量恢复中断任务 {} 失败: {}", task_id, e),
                    );
                    result.failed += 1;
                }
            }
        }
    }

    fn resume_paused_teams<FTeam>(
        &self,
        team_ids: &[String],
        resume_team: &mut FTeam,
        resumed_task_ids: &mut HashSet<String>,
        resumed_team_ids: &mut HashSet<String>,
        result: &mut ResumeInterruptedResult,
    ) where
        FTeam: FnMut(&str) -> Result<TeamDetail>,
    {
        for team_id in team_ids {
            let still_paused = self
                .db
                .get_team(team_id)
                .ok()
                .flatten()
                .and_then(|t| TeamStatus::from_str_opt(&t.status))
                == Some(TeamStatus::Paused);
            if !still_paused {
                continue;
            }
            match resume_team(team_id) {
                Ok(detail) => {
                    result.resumed_teams += 1;
                    resumed_team_ids.insert(team_id.clone());
                    for member in detail.members {
                        if TaskStatus::from_str_opt(&member.status)
                            .is_some_and(TaskStatus::is_live)
                        {
                            resumed_task_ids.insert(member.id);
                        }
                    }
                }
                Err(e) => {
                    logging::warn(
                        "recovery",
                        &format!("自动/批量恢复中断小队 {} 失败: {}", team_id, e),
                    );
                    result.failed += 1;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resume_paused_workflows<FTask, FTeam, FWorkflow>(
        &self,
        workflow_ids: &[String],
        resume_task: &mut FTask,
        resume_team: &mut FTeam,
        resume_workflow: &mut FWorkflow,
        resumed_task_ids: &mut HashSet<String>,
        resumed_team_ids: &mut HashSet<String>,
        result: &mut ResumeInterruptedResult,
    ) where
        FTask: FnMut(&str, &str) -> Result<()>,
        FTeam: FnMut(&str) -> Result<TeamDetail>,
        FWorkflow: FnMut(&str) -> std::result::Result<WorkflowRun, String>,
    {
        for wf_id in workflow_ids {
            let Ok(Some(run)) = self.db.get_workflow_run(wf_id) else {
                continue;
            };
            if run.status != WorkflowRunStatus::Paused {
                continue;
            }
            let updated_run = match resume_workflow(wf_id) {
                Ok(r) => r,
                Err(e) => {
                    logging::warn(
                        "recovery",
                        &format!("自动/批量恢复中断工作流 {} 失败: {}", wf_id, e),
                    );
                    result.failed += 1;
                    continue;
                }
            };
            if !updated_run.status.is_active() {
                continue;
            }
            result.resumed_workflows += 1;

            let step_idx = updated_run.current_step_index.max(0) as usize;
            let Some(current_step) = updated_run.steps.get(step_idx) else {
                continue;
            };

            if let Some(ref linked_task_id) = current_step.linked_task_id {
                self.resume_workflow_linked_task(
                    wf_id,
                    linked_task_id,
                    resume_task,
                    resumed_task_ids,
                    result,
                );
            } else if let Some(ref linked_team_id) = current_step.linked_team_id {
                self.resume_workflow_linked_team(
                    wf_id,
                    linked_team_id,
                    resume_team,
                    resumed_team_ids,
                    result,
                );
            }
        }
    }

    fn resume_workflow_linked_task<FTask>(
        &self,
        wf_id: &str,
        linked_task_id: &str,
        resume_task: &mut FTask,
        resumed_task_ids: &mut HashSet<String>,
        result: &mut ResumeInterruptedResult,
    ) where
        FTask: FnMut(&str, &str) -> Result<()>,
    {
        if resumed_task_ids.contains(linked_task_id) {
            return;
        }
        let Ok(Some(task)) = self.db.get_task(linked_task_id) else {
            return;
        };
        if TaskStatus::from_str_opt(&task.status) != Some(TaskStatus::Stopped) {
            return;
        }
        if let WorktreeConsistencyOutcome::Blocked { reason } =
            self.validate_and_repair_task_worktree(&task)
        {
            logging::warn(
                "recovery",
                &format!(
                    "工作流 {} 关联任务 {} 工作区异常，跳过自动续跑: {}",
                    wf_id, linked_task_id, reason
                ),
            );
            result.failed += 1;
            return;
        }
        match resume_task(
            linked_task_id,
            "上次运行因应用重启被中断，工作流已恢复，请从断点继续完成当前步骤。",
        ) {
            Ok(()) => {
                result.resumed_tasks += 1;
                resumed_task_ids.insert(linked_task_id.to_string());
            }
            Err(e) => {
                logging::warn(
                    "recovery",
                    &format!("恢复工作流 {} 关联任务 {} 失败: {}", wf_id, linked_task_id, e),
                );
                result.failed += 1;
            }
        }
    }

    fn resume_workflow_linked_team<FTeam>(
        &self,
        wf_id: &str,
        linked_team_id: &str,
        resume_team: &mut FTeam,
        resumed_team_ids: &mut HashSet<String>,
        result: &mut ResumeInterruptedResult,
    ) where
        FTeam: FnMut(&str) -> Result<TeamDetail>,
    {
        if resumed_team_ids.contains(linked_team_id) {
            return;
        }
        let is_paused = self
            .db
            .get_team(linked_team_id)
            .ok()
            .flatten()
            .and_then(|t| TeamStatus::from_str_opt(&t.status))
            == Some(TeamStatus::Paused);
        if !is_paused {
            return;
        }
        match resume_team(linked_team_id) {
            Ok(_) => {
                result.resumed_teams += 1;
                resumed_team_ids.insert(linked_team_id.to_string());
            }
            Err(e) => {
                logging::warn(
                    "recovery",
                    &format!("恢复工作流 {} 关联小队 {} 失败: {}", wf_id, linked_team_id, e),
                );
                result.failed += 1;
            }
        }
    }

    /// Triggered once right after the embedded MCP server finishes binding:
    /// if `AppSettings::auto_resume_interrupted` is enabled, automatically resumes all
    /// interrupted standalone tasks, paused teams & paused workflows from the prior session;
    /// otherwise emits the pending recovery banner state to the UI.
    pub fn maybe_auto_resume_interrupted<FTask, FTeam, FWorkflow>(
        &self,
        resume_task: FTask,
        resume_team: FTeam,
        resume_workflow: FWorkflow,
    ) -> Option<ResumeInterruptedResult>
    where
        FTask: FnMut(&str, &str) -> Result<()>,
        FTeam: FnMut(&str) -> Result<TeamDetail>,
        FWorkflow: FnMut(&str) -> std::result::Result<WorkflowRun, String>,
    {
        let auto_resume = self
            .db
            .load_settings()
            .map(|s| s.auto_resume_interrupted)
            .unwrap_or(false);
        if !auto_resume {
            if let Some(pending) = self.get_pending_recovery() {
                emit_serialized(
                    self.host.as_ref(),
                    "startup-recovery-changed",
                    &Some(pending),
                );
            }
            return None;
        }
        self.get_pending_recovery()?;
        match self.resume_interrupted_work(resume_task, resume_team, resume_workflow) {
            Ok(res)
                if res.resumed_tasks > 0
                    || res.resumed_teams > 0
                    || res.resumed_workflows > 0 =>
            {
                logging::info(
                    "recovery",
                    &format!(
                        "启动自动恢复完成：续跑 {} 个独立任务、{} 个协作小队、{} 条工作流（失败 {}）",
                        res.resumed_tasks, res.resumed_teams, res.resumed_workflows, res.failed
                    ),
                );
                emit_serialized(self.host.as_ref(), "startup-recovery-auto-resumed", &res);
                Some(res)
            }
            Ok(res) => Some(res),
            Err(e) => {
                logging::warn("recovery", &format!("启动自动恢复中断任务失败: {}", e));
                None
            }
        }
    }
}

fn extend_unique(target: &mut Vec<String>, items: &[String]) {
    for item in items {
        if !target.iter().any(|existing| existing == item) {
            target.push(item.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoopHostBridge;
    use crate::models::{
        AutonomyLevel, DeliveryPolicy, Project, WorkflowFailurePolicy, WorkflowStep,
        WorkflowStepKind,
    };
    use uuid::Uuid;

    #[test]
    fn test_task_and_team_status_enum_helpers() {
        assert_eq!(TaskStatus::from_str_opt("running"), Some(TaskStatus::Running));
        assert_eq!(TaskStatus::from_str_opt("DONE"), Some(TaskStatus::Done));
        assert_eq!(TaskStatus::from_str_opt("unknown"), None);

        assert!(TaskStatus::Running.is_live());
        assert!(TaskStatus::Queued.is_live());
        assert!(TaskStatus::WaitingInput.is_live());
        assert!(!TaskStatus::Stopped.is_live());
        assert!(!TaskStatus::Done.is_live());
        assert!(!TaskStatus::Archived.is_live());

        assert!(TaskStatus::Done.is_completed_or_archived());
        assert!(TaskStatus::Archived.is_completed_or_archived());
        assert!(!TaskStatus::Stopped.is_completed_or_archived());

        assert_eq!(TeamStatus::from_str_opt("paused"), Some(TeamStatus::Paused));
        assert!(TeamStatus::Completed.is_terminal());
        assert!(TeamStatus::Disbanded.is_terminal());
        assert!(!TeamStatus::Paused.is_terminal());
        assert!(!TeamStatus::Active.is_terminal());
    }

    #[test]
    fn test_paused_workflow_cleans_dangling_running_step_without_queueing_for_resume() {
        let dir = std::env::temp_dir().join(format!("baton-rec-unit-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let approvals = Arc::new(ApprovalBroker::new());
        let host: Arc<dyn HostBridge> = Arc::new(NoopHostBridge);
        let now = Utc::now().timestamp_millis();

        db.upsert_project(&Project {
            id: "p1".into(),
            name: "P1".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // User-paused workflow with an inconsistent dangling Running step
        db.create_workflow_run(&WorkflowRun {
            id: "wf-user-paused".into(),
            project_id: "p1".into(),
            session_id: None,
            goal: "Paused by user".into(),
            autonomy_level: AutonomyLevel::Milestone,
            status: WorkflowRunStatus::Paused,
            current_step_index: 1,
            max_hops: 5,
            hops_used: 0,
            checkpoint_policy: "milestone".into(),
            runbook_id: None,
            created_at: now,
            updated_at: now,
            steps: vec![
                WorkflowStep {
                    id: "s0".into(),
                    workflow_run_id: "wf-user-paused".into(),
                    step_index: 0,
                    name: "Step 0".into(),
                    kind: WorkflowStepKind::Research,
                    status: WorkflowStepStatus::Passed,
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: None,
                    on_failure: WorkflowFailurePolicy::Pause,
                    retries_used: 0,
                    max_retries: 0,
                    command: None,
                    irreversible: false,
                    summary: None,
                    created_at: now,
                    updated_at: now,
                },
                WorkflowStep {
                    id: "s1".into(),
                    workflow_run_id: "wf-user-paused".into(),
                    step_index: 1,
                    name: "Step 1".into(),
                    kind: WorkflowStepKind::Implement,
                    status: WorkflowStepStatus::Running,
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: None,
                    on_failure: WorkflowFailurePolicy::Pause,
                    retries_used: 0,
                    max_retries: 0,
                    command: None,
                    irreversible: false,
                    summary: None,
                    created_at: now,
                    updated_at: now,
                },
            ],
        })
        .unwrap();

        let svc = StartupRecoveryService::new(
            Arc::clone(&db),
            approvals,
            host,
            db.worktrees_root().to_path_buf(),
        );
        let report = svc.run_startup_recovery(&HashSet::new()).unwrap();
        assert!(report.recovered_workflow_ids.is_empty());
        assert!(svc.get_pending_recovery().is_none());

        let reloaded = db.get_workflow_run("wf-user-paused").unwrap().unwrap();
        assert_eq!(reloaded.status, WorkflowRunStatus::Paused);
        assert_eq!(reloaded.steps[0].status, WorkflowStepStatus::Passed);
        assert_eq!(reloaded.steps[1].status, WorkflowStepStatus::Pending);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_startup_recovery_main_branch_checks_branch_match_and_fail_closes_when_dirty() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-recovery-main-branch-{}",
            uuid::Uuid::new_v4()
        ));
        let repo_dir = dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo_dir)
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
        run_git(&["config", "user.name", "Test"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::write(repo_dir.join("README.md"), "# base\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let br = "feat/recover-main-1234";
        git::checkout_main_branch_workspace(&repo_str, br).unwrap();

        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let approvals = Arc::new(ApprovalBroker::new());
        let host: Arc<dyn HostBridge> = Arc::new(NoopHostBridge);
        let now = chrono::Utc::now().timestamp_millis();

        let project = Project {
            id: "p-rec".into(),
            name: "rec-repo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&project).unwrap();

        let task = Task {
            id: "t-rec-main".into(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: "Main branch recovery task".into(),
            prompt: "recover me".into(),
            status: TaskStatus::Running.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: crate::models::ISOLATION_MAIN_BRANCH.into(),
            workdir: repo_str.clone(),
            branch_name: Some(br.into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "running".into(),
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
        db.insert_task(&task).unwrap();

        let svc = StartupRecoveryService::new(
            Arc::clone(&db),
            approvals,
            host,
            db.worktrees_root().to_path_buf(),
        );

        // 1. Healthy when main dir is already on task's feature branch
        assert!(matches!(
            svc.validate_and_repair_task_worktree(&task),
            WorktreeConsistencyOutcome::Healthy
        ));

        // 2. Switched back to `main` WITH dirty changes -> Fail-Closed Blocked!
        run_git(&["checkout", "main"]);
        std::fs::write(repo_dir.join("dirty_on_main.txt"), "wip\n").unwrap();
        let blocked = svc.validate_and_repair_task_worktree(&task);
        assert!(
            matches!(blocked, WorktreeConsistencyOutcome::Blocked { .. }),
            "dirty main repo on wrong branch must fail closed, got {:?}",
            blocked
        );
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some("main"));
        assert!(repo_dir.join("dirty_on_main.txt").exists());

        // 3. Clean main dir on `main` and unoccupied -> safely repairs back to `br`
        std::fs::remove_file(repo_dir.join("dirty_on_main.txt")).unwrap();
        let repaired = svc.validate_and_repair_task_worktree(&task);
        assert!(
            matches!(repaired, WorktreeConsistencyOutcome::Repaired { .. }),
            "clean unoccupied main repo should safely switch back to task branch, got {:?}",
            repaired
        );
        assert_eq!(git::current_branch(&repo_str).as_deref(), Some(br));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
