//! Orthogonal task closure & safe-archiving preflight guard (`AGENTS.md §1.2`).
//!
//! Keeps `TaskStatus::Done` purely meaning "current worker turn converged cleanly", while
//! evaluating orthogonal business-closure state (`TaskClosureStage`) and archive protection
//! (`TaskArchivePreflight`, `archive_task_safe`, `archive_completed_tasks`).

use super::TaskService;
use crate::git;
use crate::models::{
    ArchiveRiskLevel, ArchiveTaskOutcome, BatchArchiveReport, PendingContinuation,
    SkippedArchiveTaskItem, Task, TaskArchivePreflight, TaskArchiveRiskReason, TaskClosureStage,
    TaskStatus, WorkflowRun, ISOLATION_DIRECT, ISOLATION_SHARED, ISOLATION_WORKTREE_CLEANED,
};
use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::path::Path;

/// Snapshot of orchestration & approval context used to evaluate task archive safety.
pub struct TaskArchiveEvalContext<'a> {
    pub active_workflows: &'a [WorkflowRun],
    pub pending_continuations: &'a [PendingContinuation],
    pub pending_approval_task_ids: &'a HashSet<String>,
    pub check_git_worktree: bool,
}

/// Pure single-source-of-truth evaluator for orthogonal task closure stage and archive safety.
pub fn evaluate_task_archive_preflight(
    task: &Task,
    ctx: &TaskArchiveEvalContext<'_>,
) -> TaskArchivePreflight {
    if task.has_status(TaskStatus::Archived) {
        return TaskArchivePreflight {
            task_id: task.id.clone(),
            task_title: task.title.clone(),
            status: task.status.clone(),
            closure_stage: TaskClosureStage::Archived,
            risk_level: ArchiveRiskLevel::Safe,
            safe_for_batch_archive: false,
            requires_confirmation: false,
            reasons: Vec::new(),
            active_workflow_ids: Vec::new(),
            pending_continuation_ids: Vec::new(),
            detail: "任务已归档".to_string(),
        };
    }

    let mut reasons: Vec<TaskArchiveRiskReason> = Vec::new();
    let mut active_workflow_ids: Vec<String> = Vec::new();
    let mut pending_continuation_ids: Vec<String> = Vec::new();

    // 1. Active long-horizon workflow bindings (via task.workflow_run_id or step.linked_task_id / linked_team_id).
    for run in ctx.active_workflows {
        if run.status.is_terminal() {
            continue;
        }
        let linked_directly = task.workflow_run_id.as_deref() == Some(run.id.as_str())
            || run
                .steps
                .iter()
                .any(|s| s.linked_task_id.as_deref() == Some(task.id.as_str()));
        let linked_via_team = task.team_id.as_deref().is_some_and(|tid| {
            run.steps
                .iter()
                .any(|s| s.linked_team_id.as_deref() == Some(tid))
        });
        if (linked_directly || linked_via_team) && !active_workflow_ids.contains(&run.id) {
            active_workflow_ids.push(run.id.clone());
        }
    }
    if !active_workflow_ids.is_empty() {
        reasons.push(TaskArchiveRiskReason::ActiveWorkflow);
    }

    // 2. Unconsumed continuation goals (`continuation_goal`) targeting this task or its team.
    let team_trigger_key = task.team_id.as_deref().map(|tid| format!("team:{}", tid));
    for cont in ctx.pending_continuations {
        let matches_task = cont.trigger_ids.iter().any(|tr| tr == &task.id);
        let matches_team = team_trigger_key
            .as_deref()
            .is_some_and(|tk| cont.trigger_ids.iter().any(|tr| tr == tk));
        if (matches_task || matches_team) && !pending_continuation_ids.contains(&cont.id) {
            pending_continuation_ids.push(cont.id.clone());
        }
    }
    if !pending_continuation_ids.is_empty() {
        reasons.push(TaskArchiveRiskReason::PendingContinuation);
    }

    // 3. Execution-turn protection states (`running | queued | waiting_input | standby`).
    match task.status_enum() {
        Some(TaskStatus::Running) | Some(TaskStatus::Queued) => {
            reasons.push(TaskArchiveRiskReason::RunningOrQueued);
        }
        Some(TaskStatus::WaitingInput) => {
            reasons.push(TaskArchiveRiskReason::WaitingInput);
        }
        Some(TaskStatus::Standby) => {
            reasons.push(TaskArchiveRiskReason::Standby);
        }
        _ => {}
    }
    if ctx.pending_approval_task_ids.contains(&task.id)
        && !reasons.contains(&TaskArchiveRiskReason::WaitingInput)
    {
        reasons.push(TaskArchiveRiskReason::WaitingInput);
    }

    // 4. Delivery / acceptance state (unmerged worktree, open PR, or unreviewed direct code changes).
    let has_tracked_diff = task.tracks_code_diff()
        && (task.diff_files_count > 0 || task.diff_additions > 0 || task.diff_deletions > 0);
    let has_open_pr = task
        .pr_url
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
        && task.isolation_type != ISOLATION_WORKTREE_CLEANED;

    let is_worktree_like = task.owns_feature_branch_workspace()
        || (task.team_id.is_none() && task.isolation_type == ISOLATION_SHARED);
    if is_worktree_like {
        let git_unmerged = !has_tracked_diff
            && ctx.check_git_worktree
            && !task.workdir.trim().is_empty()
            && Path::new(&task.workdir).exists()
            && !git::is_workspace_safe_to_clean_local(
                &task.isolation_type,
                &task.workdir,
                task.branch_name.as_deref(),
                task.base_branch.as_deref(),
                task.merged_pr_head_sha.as_deref(),
            );
        if has_tracked_diff || git_unmerged {
            reasons.push(TaskArchiveRiskReason::UnmergedWorktree);
        }
    }
    if has_open_pr {
        reasons.push(TaskArchiveRiskReason::OpenPr);
    }
    if task.isolation_type == ISOLATION_DIRECT && has_tracked_diff {
        reasons.push(TaskArchiveRiskReason::UnreviewedChanges);
    }

    let has_hard_protection = reasons.iter().any(|r| r.is_hard_protected());
    let has_delivery_pending = reasons.iter().any(|r| r.is_delivery_pending());

    let closure_stage = if !active_workflow_ids.is_empty() || !pending_continuation_ids.is_empty() {
        TaskClosureStage::OrchestrationActive
    } else if task.is_non_terminal() || ctx.pending_approval_task_ids.contains(&task.id) {
        TaskClosureStage::InProgress
    } else if task.has_status(TaskStatus::Done) {
        if has_delivery_pending {
            TaskClosureStage::PendingAcceptance
        } else {
            TaskClosureStage::Closed
        }
    } else {
        TaskClosureStage::NeedsAttention
    };

    let risk_level = if has_hard_protection {
        ArchiveRiskLevel::Protected
    } else if has_delivery_pending {
        ArchiveRiskLevel::HighRisk
    } else {
        ArchiveRiskLevel::Safe
    };

    let safe_for_batch_archive =
        task.has_status(TaskStatus::Done) && risk_level == ArchiveRiskLevel::Safe;
    let requires_confirmation = risk_level != ArchiveRiskLevel::Safe;
    let detail = format_task_risk_detail(&reasons, task.has_status(TaskStatus::Done));

    TaskArchivePreflight {
        task_id: task.id.clone(),
        task_title: task.title.clone(),
        status: task.status.clone(),
        closure_stage,
        risk_level,
        safe_for_batch_archive,
        requires_confirmation,
        reasons,
        active_workflow_ids,
        pending_continuation_ids,
        detail,
    }
}

pub fn format_task_risk_reason_label(reason: TaskArchiveRiskReason) -> &'static str {
    match reason {
        TaskArchiveRiskReason::ActiveWorkflow => "仍承载活跃长程工作流",
        TaskArchiveRiskReason::PendingContinuation => "仍绑定待衔接后续目标",
        TaskArchiveRiskReason::WaitingInput => "正在等待审批或用户输入",
        TaskArchiveRiskReason::Standby => "处于待命状态",
        TaskArchiveRiskReason::RunningOrQueued => "仍在运行或排队中",
        TaskArchiveRiskReason::UnmergedWorktree => "存在未合入的独立 Worktree 分支改动",
        TaskArchiveRiskReason::OpenPr => "关联 PR 尚未合并清理",
        TaskArchiveRiskReason::UnreviewedChanges => "存在待验收的代码改动",
    }
}

fn format_task_risk_detail(reasons: &[TaskArchiveRiskReason], is_done: bool) -> String {
    if reasons.is_empty() {
        return if is_done {
            "本轮执行与业务事项均已完结，可安全归档".to_string()
        } else {
            "无活跃规划或未合入代码改动，可安全归档".to_string()
        };
    }
    let labels: Vec<&'static str> = reasons
        .iter()
        .map(|r| format_task_risk_reason_label(*r))
        .collect();
    format!("高风险归档：{}", labels.join("；"))
}

fn matches_project_filter(task: &Task, filter: &str) -> bool {
    let needle = filter.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    task.project_id.to_ascii_lowercase() == needle
        || task.project_name.to_ascii_lowercase() == needle
}

impl TaskService {
    /// Collects current orchestration & approval context for archive preflight evaluation.
    pub(crate) fn collect_archive_eval_snapshot(
        &self,
    ) -> (Vec<WorkflowRun>, Vec<PendingContinuation>, HashSet<String>) {
        let active_workflows: Vec<WorkflowRun> = self
            .db
            .list_workflow_runs(None)
            .unwrap_or_default()
            .into_iter()
            .filter(|run| !run.status.is_terminal())
            .collect();

        // Merge in-memory continuation engine snapshot with persisted DB rows so nothing is missed.
        let mut continuations = self.continuation.peek_all_pending_continuations();
        let mut seen_cont_ids: HashSet<String> =
            continuations.iter().map(|c| c.id.clone()).collect();
        if let Ok(db_rows) = self.db.list_pending_continuations(None) {
            for row in db_rows {
                if seen_cont_ids.insert(row.id.clone()) {
                    continuations.push(row);
                }
            }
        }

        let pending_approval_task_ids: HashSet<String> = self
            .approvals
            .list_pending()
            .into_iter()
            .map(|a| a.task_id)
            .collect();

        (active_workflows, continuations, pending_approval_task_ids)
    }

    /// Runs a read-only archive safety preflight check for a single task.
    pub fn preflight_archive_task(&self, task_id: &str) -> Result<TaskArchivePreflight> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let (active_workflows, pending_continuations, pending_approval_task_ids) =
            self.collect_archive_eval_snapshot();
        let ctx = TaskArchiveEvalContext {
            active_workflows: &active_workflows,
            pending_continuations: &pending_continuations,
            pending_approval_task_ids: &pending_approval_task_ids,
            check_git_worktree: true,
        };
        Ok(evaluate_task_archive_preflight(&task, &ctx))
    }

    /// Runs a read-only batch archive safety preflight check using a single orchestration snapshot.
    ///
    /// - When `task_ids` is `Some(&[])`, returns an empty vector immediately without DB/git work.
    /// - When `task_ids` is `Some(ids)`, evaluates each existing requested task (deduplicated,
    ///   preserving request order, skipping concurrently deleted IDs without failing the batch).
    /// - When `task_ids` is `None`, evaluates all unarchived `Done` tasks.
    pub fn preflight_archive_tasks(
        &self,
        task_ids: Option<&[String]>,
    ) -> Result<Vec<TaskArchivePreflight>> {
        if let Some(ids) = task_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
        }

        let (active_workflows, pending_continuations, pending_approval_task_ids) =
            self.collect_archive_eval_snapshot();
        let ctx = TaskArchiveEvalContext {
            active_workflows: &active_workflows,
            pending_continuations: &pending_continuations,
            pending_approval_task_ids: &pending_approval_task_ids,
            check_git_worktree: true,
        };

        let mut results = Vec::new();
        if let Some(ids) = task_ids {
            let mut seen = HashSet::new();
            let unique_ids: Vec<&str> = ids
                .iter()
                .map(String::as_str)
                .filter(|id| seen.insert(*id))
                .collect();

            if unique_ids.len() <= 8 {
                for id in unique_ids {
                    if let Some(task) = self.db.get_task(id)? {
                        results.push(evaluate_task_archive_preflight(&task, &ctx));
                    }
                }
            } else {
                let tasks_by_id: std::collections::HashMap<String, Task> = self
                    .db
                    .list_tasks(true)?
                    .into_iter()
                    .map(|t| (t.id.clone(), t))
                    .collect();
                for id in unique_ids {
                    if let Some(task) = tasks_by_id.get(id) {
                        results.push(evaluate_task_archive_preflight(task, &ctx));
                    }
                }
            }
        } else {
            for task in self.db.list_tasks(false)? {
                if task.has_status(TaskStatus::Done) {
                    results.push(evaluate_task_archive_preflight(&task, &ctx));
                }
            }
        }

        Ok(results)
    }

    /// Archives a task after preflight approval. When preflight confirms `ArchiveRiskLevel::Safe`
    /// (zero unmerged changes, no open PR, no active workflows/continuations/live states),
    /// attempts to reuse `GitService`'s worktree cleanup path to automatically remove any empty,
    /// unshared `worktree` and mark `isolation_type = worktree_cleaned`. Falls back cleanly to
    /// standard `archive_task` whenever the task is not an isolated worktree, is shared by
    /// unarchived peers, mutated concurrently, or cleanup fails safely.
    fn archive_task_with_empty_worktree_cleanup(
        &self,
        task_id: &str,
        preflight: &TaskArchivePreflight,
    ) -> Result<()> {
        if preflight.risk_level == ArchiveRiskLevel::Safe {
            let cleaned = self
                .git_service
                .try_cleanup_empty_worktree_for_archive(task_id, |promoted_id| {
                    self.launch_promoted_task(promoted_id);
                })?;
            if cleaned {
                self.clear_task_run_metrics(task_id);
                self.remove_queued_launch(task_id);
                self.clear_queued_task_followups(task_id);
                self.stall_alerts.clear(task_id);
                self.clear_worktree_tracking(task_id);
                self.notify_callback_batches_changed();
                return Ok(());
            }
        }
        self.archive_task(task_id)
    }

    /// Archives a single task with preflight protection:
    /// - When `force == false` and the task is `Protected` or `HighRisk`, blocks silent archival
    ///   and returns `ArchiveTaskOutcome { archived: false, preflight, .. }`.
    /// - When `force == true` or preflight is `Safe`, performs archival cleanly.
    /// - When preflight is `Safe` and the task owns an empty, unshared `worktree`, automatically
    ///   cleans up the worktree directory/branch and updates `isolation_type` to `worktree_cleaned`.
    pub fn archive_task_safe(&self, task_id: &str, force: bool) -> Result<ArchiveTaskOutcome> {
        let preflight = self.preflight_archive_task(task_id)?;
        if preflight.closure_stage == TaskClosureStage::Archived {
            return Ok(ArchiveTaskOutcome {
                archived: true,
                forced: false,
                preflight,
            });
        }
        if !force && preflight.requires_confirmation {
            return Ok(ArchiveTaskOutcome {
                archived: false,
                forced: false,
                preflight,
            });
        }
        self.archive_task_with_empty_worktree_cleanup(task_id, &preflight)?;
        Ok(ArchiveTaskOutcome {
            archived: true,
            forced: force && preflight.requires_confirmation,
            preflight,
        })
    }

    /// Safely batch-archives completed standalone tasks:
    /// - Always skips tasks carrying active workflows, pending `continuation_goal`,
    ///   `waiting_input`, `standby`, or `running`/`queued` status (`Protected`).
    /// - When `include_unmerged == false` (safe default), also skips `Done` tasks with
    ///   unmerged worktrees, open PRs, or unreviewed direct code changes (`HighRisk`).
    /// - For `Safe` completed tasks owning an empty, unshared `worktree`, automatically cleans up
    ///   the empty worktree directory/branch and marks `isolation_type = worktree_cleaned`.
    pub fn archive_completed_tasks(
        &self,
        task_ids: Option<&[String]>,
        project_filter: Option<&str>,
        include_unmerged: bool,
    ) -> Result<BatchArchiveReport> {
        let tasks = self.db.list_tasks(false)?;
        let (active_workflows, pending_continuations, pending_approval_task_ids) =
            self.collect_archive_eval_snapshot();
        let ctx = TaskArchiveEvalContext {
            active_workflows: &active_workflows,
            pending_continuations: &pending_continuations,
            pending_approval_task_ids: &pending_approval_task_ids,
            check_git_worktree: true,
        };

        let target_id_set: Option<HashSet<&str>> = task_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| ids.iter().map(String::as_str).collect());

        let mut eligible_to_archive: Vec<(Task, TaskArchivePreflight)> = Vec::new();
        let mut archived_ids = Vec::new();
        let mut skipped = Vec::new();
        let mut protected_skipped_count = 0usize;
        let mut unmerged_skipped_count = 0usize;

        for task in tasks {
            if task.team_id.is_some() {
                continue;
            }
            if let Some(pf) = project_filter {
                if !matches_project_filter(&task, pf) {
                    continue;
                }
            }
            let explicitly_requested = target_id_set
                .as_ref()
                .map(|set| set.contains(task.id.as_str()));
            if explicitly_requested == Some(false) {
                continue;
            }
            // When no explicit ID list is given, evaluate completed tasks as well as
            // waiting_input/standby tasks only if explicitly targeted (so normal batch scan
            // only reports relevant done candidates rather than noise from running tasks).
            if explicitly_requested.is_none() && !task.has_status(TaskStatus::Done) {
                continue;
            }

            let preflight = evaluate_task_archive_preflight(&task, &ctx);
            let hard_protected = preflight.risk_level == ArchiveRiskLevel::Protected
                || !task.has_status(TaskStatus::Done);
            let delivery_blocked =
                !include_unmerged && preflight.risk_level == ArchiveRiskLevel::HighRisk;

            if hard_protected || delivery_blocked {
                if hard_protected {
                    protected_skipped_count += 1;
                } else {
                    unmerged_skipped_count += 1;
                }
                skipped.push(SkippedArchiveTaskItem {
                    task_id: task.id,
                    project: task.project_name,
                    title: task.title,
                    status: task.status,
                    closure_stage: preflight.closure_stage,
                    risk_level: preflight.risk_level,
                    reasons: preflight.reasons,
                    detail: preflight.detail,
                });
                continue;
            }

            eligible_to_archive.push((task, preflight));
        }

        // Archive `shared` / non-owner tasks before feature-branch workspace owners so co-archived
        // DAG child tasks sharing an empty workspace do not block its automatic cleanup.
        eligible_to_archive.sort_by_key(|(t, _)| t.owns_feature_branch_workspace());

        for (task, preflight) in eligible_to_archive {
            if self
                .archive_task_with_empty_worktree_cleanup(&task.id, &preflight)
                .is_ok()
            {
                archived_ids.push(task.id);
            }
        }

        Ok(BatchArchiveReport {
            archived_count: archived_ids.len(),
            skipped_count: skipped.len(),
            protected_skipped_count,
            unmerged_skipped_count,
            archived_ids,
            skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::NoopHostBridge;
    use crate::mcp::master_tools::{execute_tool, execute_tool_structured};
    use crate::mcp::result::ToolIntent;
    use crate::models::{
        AutonomyLevel, DeliveryPolicy, Project, WorkflowFailurePolicy, WorkflowRunStatus,
        WorkflowStep, WorkflowStepKind, WorkflowStepStatus, ISOLATION_WORKTREE,
    };
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use serde_json::{json, Value};
    use std::process::Command;
    use std::sync::Arc;
    use uuid::Uuid;

    fn make_task(id: &str, project_id: &str, status: TaskStatus) -> Task {
        let now = Utc::now().timestamp_millis();
        Task {
            id: id.to_string(),
            project_id: project_id.to_string(),
            project_name: "demo".to_string(),
            title: format!("Task {}", id),
            prompt: "test prompt".to_string(),
            status: status.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: ISOLATION_DIRECT.to_string(),
            workdir: "/tmp".to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: "step".to_string(),
            final_summary: Some("done".to_string()),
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
        }
    }

    fn make_workflow_run(
        id: &str,
        project_id: &str,
        status: WorkflowRunStatus,
        linked_task_id: Option<&str>,
    ) -> WorkflowRun {
        let now = Utc::now().timestamp_millis();
        WorkflowRun {
            id: id.to_string(),
            project_id: project_id.to_string(),
            session_id: None,
            goal: "long horizon plan".to_string(),
            autonomy_level: AutonomyLevel::Milestone,
            status,
            current_step_index: 0,
            max_hops: 5,
            hops_used: 0,
            checkpoint_policy: "milestone".to_string(),
            runbook_id: None,
            created_at: now,
            updated_at: now,
            steps: vec![WorkflowStep {
                id: format!("{}-step-0", id),
                workflow_run_id: id.to_string(),
                step_index: 0,
                name: "Implement".to_string(),
                kind: WorkflowStepKind::Implement,
                status: WorkflowStepStatus::Running,
                linked_task_id: linked_task_id.map(str::to_string),
                linked_team_id: None,
                verification_receipt_id: None,
                on_failure: WorkflowFailurePolicy::Pause,
                retries_used: 0,
                max_retries: 2,
                command: None,
                irreversible: false,
                summary: None,
                created_at: now,
                updated_at: now,
            }],
        }
    }

    fn setup_test_orch(prefix: &str) -> (std::path::PathBuf, Arc<Database>, Arc<Orchestrator>, String) {
        let root = std::env::temp_dir().join(format!("baton-arch-{}-{}", prefix, Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let proj_id = "proj-1".to_string();
        db.upsert_project(&Project {
            id: proj_id.clone(),
            name: "demo".to_string(),
            path: root.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: Utc::now().timestamp_millis(),
        })
        .unwrap();
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        (root, db, orch, proj_id)
    }

    #[test]
    fn test_orthogonal_closure_stages_preserve_done_execution_semantics() {
        let empty_approvals = HashSet::new();
        let active_wf = make_workflow_run(
            "wf-active",
            "proj-1",
            WorkflowRunStatus::Running,
            Some("t-wf-step"),
        );
        let done_wf = make_workflow_run(
            "wf-done",
            "proj-1",
            WorkflowRunStatus::Completed,
            Some("t-wf-finished"),
        );
        let cont = PendingContinuation {
            id: "cont-1".to_string(),
            session_id: "__global__".to_string(),
            trigger_ids: vec!["t-cont".to_string()],
            goal: "merge and build release".to_string(),
            backlog_item_id: None,
            created_at: 1,
            updated_at: 1,
        };
        let workflows = vec![active_wf, done_wf];
        let continuations = vec![cont];
        let ctx = TaskArchiveEvalContext {
            active_workflows: &workflows,
            pending_continuations: &continuations,
            pending_approval_task_ids: &empty_approvals,
            check_git_worktree: false,
        };

        // 1. Clean Done task -> Closed & Safe
        let clean = make_task("t-clean", "proj-1", TaskStatus::Done);
        let clean_pf = evaluate_task_archive_preflight(&clean, &ctx);
        assert_eq!(clean_pf.status, TaskStatus::Done.as_str());
        assert_eq!(clean_pf.closure_stage, TaskClosureStage::Closed);
        assert_eq!(clean_pf.risk_level, ArchiveRiskLevel::Safe);
        assert!(clean_pf.safe_for_batch_archive);
        assert!(!clean_pf.requires_confirmation);

        // 2. Done task carrying active workflow via step.linked_task_id -> OrchestrationActive & Protected
        let wf_task = make_task("t-wf-step", "proj-1", TaskStatus::Done);
        let wf_pf = evaluate_task_archive_preflight(&wf_task, &ctx);
        assert_eq!(wf_pf.closure_stage, TaskClosureStage::OrchestrationActive);
        assert_eq!(wf_pf.risk_level, ArchiveRiskLevel::Protected);
        assert!(!wf_pf.safe_for_batch_archive);
        assert!(wf_pf.reasons.contains(&TaskArchiveRiskReason::ActiveWorkflow));

        // 3. Done task linked only to a terminal Completed workflow -> Closed & Safe
        let mut wf_finished = make_task("t-wf-finished", "proj-1", TaskStatus::Done);
        wf_finished.workflow_run_id = Some("wf-done".to_string());
        let wf_done_pf = evaluate_task_archive_preflight(&wf_finished, &ctx);
        assert_eq!(wf_done_pf.closure_stage, TaskClosureStage::Closed);
        assert_eq!(wf_done_pf.risk_level, ArchiveRiskLevel::Safe);

        // 4. Done task bound to continuation_goal -> OrchestrationActive & Protected
        let cont_task = make_task("t-cont", "proj-1", TaskStatus::Done);
        let cont_pf = evaluate_task_archive_preflight(&cont_task, &ctx);
        assert_eq!(cont_pf.closure_stage, TaskClosureStage::OrchestrationActive);
        assert_eq!(cont_pf.risk_level, ArchiveRiskLevel::Protected);
        assert!(cont_pf
            .reasons
            .contains(&TaskArchiveRiskReason::PendingContinuation));

        // 5. Done worktree task with unmerged diff -> PendingAcceptance & HighRisk
        let mut unmerged = make_task("t-wt", "proj-1", TaskStatus::Done);
        unmerged.isolation_type = ISOLATION_WORKTREE.to_string();
        unmerged.diff_files_count = 3;
        let wt_pf = evaluate_task_archive_preflight(&unmerged, &ctx);
        assert_eq!(wt_pf.closure_stage, TaskClosureStage::PendingAcceptance);
        assert_eq!(wt_pf.risk_level, ArchiveRiskLevel::HighRisk);
        assert!(!wt_pf.safe_for_batch_archive);
        assert!(wt_pf.requires_confirmation);
        assert!(wt_pf
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));

        // 6. Cleaned worktree with historical PR URL -> Closed & Safe
        let mut cleaned = make_task("t-cleaned", "proj-1", TaskStatus::Done);
        cleaned.isolation_type = ISOLATION_WORKTREE_CLEANED.to_string();
        cleaned.pr_url = Some("https://github.com/org/repo/pull/1".to_string());
        let cleaned_pf = evaluate_task_archive_preflight(&cleaned, &ctx);
        assert_eq!(cleaned_pf.closure_stage, TaskClosureStage::Closed);
        assert_eq!(cleaned_pf.risk_level, ArchiveRiskLevel::Safe);

        // 7. Standalone DAG inherited-worktree task (`team_id: None`, `isolation_type: "shared"`)
        //    with unmerged changes -> PendingAcceptance & HighRisk (UnmergedWorktree)
        let mut dag_shared = make_task("t-dag-shared", "proj-1", TaskStatus::Done);
        dag_shared.isolation_type = ISOLATION_SHARED.to_string();
        dag_shared.diff_files_count = 2;
        let dag_pf = evaluate_task_archive_preflight(&dag_shared, &ctx);
        assert_eq!(dag_pf.closure_stage, TaskClosureStage::PendingAcceptance);
        assert_eq!(dag_pf.risk_level, ArchiveRiskLevel::HighRisk);
        assert!(!dag_pf.safe_for_batch_archive);
        assert!(dag_pf
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));

        // 8. Team shared reviewer (`team_id: Some`, `isolation_type: "shared"`) does NOT
        //    duplicate UnmergedWorktree on the reviewer member itself
        let mut team_reviewer = make_task("t-team-rev", "proj-1", TaskStatus::Done);
        team_reviewer.team_id = Some("team-1".to_string());
        team_reviewer.isolation_type = ISOLATION_SHARED.to_string();
        team_reviewer.diff_files_count = 2;
        let rev_pf = evaluate_task_archive_preflight(&team_reviewer, &ctx);
        assert!(!rev_pf
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));

        // 9. User-facing risk reason labels must use pure natural language (no internal field/enum leakage)
        for reason in [
            TaskArchiveRiskReason::ActiveWorkflow,
            TaskArchiveRiskReason::PendingContinuation,
            TaskArchiveRiskReason::WaitingInput,
            TaskArchiveRiskReason::Standby,
            TaskArchiveRiskReason::RunningOrQueued,
            TaskArchiveRiskReason::UnmergedWorktree,
            TaskArchiveRiskReason::OpenPr,
            TaskArchiveRiskReason::UnreviewedChanges,
        ] {
            let label = format_task_risk_reason_label(reason);
            assert!(!label.contains("continuation_goal"));
            assert!(!label.contains("waiting_input"));
            assert!(!label.contains("standby"));
        }
    }

    #[tokio::test]
    async fn test_batch_and_single_archive_protect_workflow_continuation_waiting_standby_and_unmerged() {
        let (root, db, orch, proj_id) = setup_test_orch("guard");

        // Prepare a real git repo + unmerged worktree to verify live disk check even when diff_files_count == 0
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let run_git = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "test@baton.dev"]);
        run_git(&repo_dir, &["config", "user.name", "Baton Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&repo_dir, &["add", "."]);
        run_git(&repo_dir, &["commit", "-m", "init"]);

        let wt_dir = root.join("wt-unmerged");
        run_git(&repo_dir, &["worktree", "add", "-b", "feat/unmerged", wt_dir.to_str().unwrap()]);
        std::fs::write(wt_dir.join("feature.txt"), "unmerged change\n").unwrap();

        let t_clean = make_task("t-clean", &proj_id, TaskStatus::Done);
        let mut t_wf = make_task("t-wf", &proj_id, TaskStatus::Done);
        t_wf.workflow_run_id = Some("wf-live".to_string());
        let t_cont = make_task("t-cont", &proj_id, TaskStatus::Done);
        let t_wait = make_task("t-wait", &proj_id, TaskStatus::WaitingInput);
        let t_standby = make_task("t-standby", &proj_id, TaskStatus::Standby);
        let mut t_wt = make_task("t-wt", &proj_id, TaskStatus::Done);
        t_wt.isolation_type = ISOLATION_WORKTREE.to_string();
        t_wt.workdir = wt_dir.to_string_lossy().to_string();
        t_wt.branch_name = Some("feat/unmerged".to_string());
        t_wt.base_branch = Some("main".to_string());
        // Intentionally leave diff_files_count = 0 to test live git unmerged detection!
        t_wt.diff_files_count = 0;

        for t in [&t_clean, &t_wf, &t_cont, &t_wait, &t_standby, &t_wt] {
            db.insert_task(t).unwrap();
        }

        db.create_workflow_run(&make_workflow_run(
            "wf-live",
            &proj_id,
            WorkflowRunStatus::AwaitingGate,
            Some("t-wf"),
        ))
        .unwrap();
        orch.continuation.register_continuation_intent(
            "__global__",
            vec!["t-cont".to_string()],
            "跑回归验证后发布".to_string(),
        );
        let _ = orch.approvals.register(
            "t-wait".to_string(),
            "demo".to_string(),
            t_wait.title.clone(),
            "agy".to_string(),
            "auto".to_string(),
            "shell".to_string(),
            "command".to_string(),
            "Shell".to_string(),
            "ls".to_string(),
        );

        // Batch archive explicitly passed all 6 IDs -> ONLY t-clean archived; all others skipped!
        let all_ids: Vec<String> = ["t-clean", "t-wf", "t-cont", "t-wait", "t-standby", "t-wt"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let report = orch
            .archive_completed_tasks(Some(&all_ids), None, false)
            .unwrap();
        assert_eq!(report.archived_ids, vec!["t-clean".to_string()]);
        assert_eq!(report.skipped_count, 5);
        assert_eq!(report.protected_skipped_count, 4);
        assert_eq!(report.unmerged_skipped_count, 1);

        // Verify skipped items remain unarchived in DB
        assert!(db.get_task("t-clean").unwrap().unwrap().has_status(TaskStatus::Archived));
        for protected_id in ["t-wf", "t-cont", "t-wait", "t-standby", "t-wt"] {
            assert!(
                !db.get_task(protected_id)
                    .unwrap()
                    .unwrap()
                    .has_status(TaskStatus::Archived),
                "task {} must not be silently archived",
                protected_id
            );
        }

        // Single archive without force blocks protected & unmerged tasks
        let blocked_wf = orch.archive_task_safe("t-wf", false).unwrap();
        assert!(!blocked_wf.archived);
        assert_eq!(blocked_wf.preflight.risk_level, ArchiveRiskLevel::Protected);

        let blocked_wt = orch.archive_task_safe("t-wt", false).unwrap();
        assert!(!blocked_wt.archived);
        assert_eq!(blocked_wt.preflight.risk_level, ArchiveRiskLevel::HighRisk);
        assert!(blocked_wt
            .preflight
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));

        // Master MCP archive_task without force also blocks, and force: true succeeds
        let mcp_blocked_raw =
            execute_tool(&orch, "archive_task", &json!({ "task_id": "t-cont" })).unwrap();
        let mcp_blocked: Value = serde_json::from_str(&mcp_blocked_raw).unwrap();
        assert_eq!(mcp_blocked["archived"], json!(false));
        assert_eq!(mcp_blocked["blocked"], json!(true));

        let mcp_forced_raw = execute_tool(
            &orch,
            "archive_task",
            &json!({ "task_id": "t-cont", "force": true }),
        )
        .unwrap();
        let mcp_forced: Value = serde_json::from_str(&mcp_forced_raw).unwrap();
        assert_eq!(mcp_forced["archived"], json!(true));
        assert_eq!(mcp_forced["forced"], json!(true));
        assert!(db.get_task("t-cont").unwrap().unwrap().has_status(TaskStatus::Archived));

        // Master MCP archive_completed_tasks returns Query intent when 0 tasks are archived (all protected/skipped)
        let mcp_batch_noop =
            execute_tool_structured(&orch, "archive_completed_tasks", &json!({})).unwrap();
        assert_eq!(mcp_batch_noop.intent, ToolIntent::Query);
        let noop_json: Value = serde_json::from_str(&mcp_batch_noop.text).unwrap();
        assert_eq!(noop_json["archived_count"], json!(0));
        assert!(noop_json["skipped_count"].as_u64().unwrap() >= 2);

        // Once a clean Done task exists, archive_completed_tasks returns Mutation intent
        let t_clean2 = make_task("t-clean-2", &proj_id, TaskStatus::Done);
        db.insert_task(&t_clean2).unwrap();
        let mcp_batch_mut =
            execute_tool_structured(&orch, "archive_completed_tasks", &json!({})).unwrap();
        assert_eq!(mcp_batch_mut.intent, ToolIntent::Mutation);
        let mut_json: Value = serde_json::from_str(&mcp_batch_mut.text).unwrap();
        assert_eq!(mut_json["archived_count"], json!(1));

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn test_preflight_archive_tasks_batches_live_worktree_checks_and_deduplicates() {
        let (root, db, orch, proj_id) = setup_test_orch("batch-preflight");

        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let run_git = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "test@baton.dev"]);
        run_git(&repo_dir, &["config", "user.name", "Baton Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&repo_dir, &["add", "."]);
        run_git(&repo_dir, &["commit", "-m", "init"]);

        let wt_clean = root.join("wt-clean");
        run_git(
            &repo_dir,
            &["worktree", "add", "-b", "feat/clean", wt_clean.to_str().unwrap()],
        );

        let wt_dirty = root.join("wt-dirty");
        run_git(
            &repo_dir,
            &["worktree", "add", "-b", "feat/dirty", wt_dirty.to_str().unwrap()],
        );
        std::fs::write(wt_dirty.join("untracked.txt"), "pending work\n").unwrap();

        let mut t_clean = make_task("t-wt-clean", &proj_id, TaskStatus::Done);
        t_clean.isolation_type = ISOLATION_WORKTREE.to_string();
        t_clean.workdir = wt_clean.to_string_lossy().to_string();
        t_clean.branch_name = Some("feat/clean".to_string());
        t_clean.base_branch = Some("main".to_string());
        t_clean.diff_files_count = 0;

        let mut t_dirty = make_task("t-wt-dirty", &proj_id, TaskStatus::Done);
        t_dirty.isolation_type = ISOLATION_WORKTREE.to_string();
        t_dirty.workdir = wt_dirty.to_string_lossy().to_string();
        t_dirty.branch_name = Some("feat/dirty".to_string());
        t_dirty.base_branch = Some("main".to_string());
        // Intentionally zero in DB to prove batch preflight runs live git check on disk
        t_dirty.diff_files_count = 0;

        let t_running = make_task("t-running", &proj_id, TaskStatus::Running);
        let t_archived = make_task("t-archived", &proj_id, TaskStatus::Archived);

        for t in [&t_clean, &t_dirty, &t_running, &t_archived] {
            db.insert_task(t).unwrap();
        }

        // Empty slice -> immediate empty response
        assert!(orch.preflight_archive_tasks(Some(&[])).unwrap().is_empty());

        // Explicit list deduplicates IDs, skips missing IDs, preserves order, and runs live git checks
        let requested = vec![
            "t-wt-dirty".to_string(),
            "t-missing".to_string(),
            "t-wt-clean".to_string(),
            "t-wt-dirty".to_string(),
        ];
        let explicit = orch.preflight_archive_tasks(Some(&requested)).unwrap();
        assert_eq!(explicit.len(), 2);
        assert_eq!(explicit[0].task_id, "t-wt-dirty");
        assert_eq!(explicit[0].closure_stage, TaskClosureStage::PendingAcceptance);
        assert_eq!(explicit[0].risk_level, ArchiveRiskLevel::HighRisk);
        assert!(!explicit[0].safe_for_batch_archive);
        assert!(explicit[0]
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));

        assert_eq!(explicit[1].task_id, "t-wt-clean");
        assert_eq!(explicit[1].closure_stage, TaskClosureStage::Closed);
        assert_eq!(explicit[1].risk_level, ArchiveRiskLevel::Safe);
        assert!(explicit[1].safe_for_batch_archive);
        assert!(explicit[1].reasons.is_empty());

        // None -> evaluates all unarchived Done tasks (excludes running & archived)
        let all_done = orch.preflight_archive_tasks(None).unwrap();
        let mut done_ids: Vec<&str> = all_done.iter().map(|p| p.task_id.as_str()).collect();
        done_ids.sort();
        assert_eq!(done_ids, vec!["t-wt-clean", "t-wt-dirty"]);

        let _ = std::fs::remove_dir_all(root);
    }

    fn init_git_repo_for_project(
        root: &std::path::Path,
        db: &Database,
        proj_id: &str,
    ) -> std::path::PathBuf {
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let run_git = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new("git")
                .current_dir(dir)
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
        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "test@baton.dev"]);
        run_git(&repo_dir, &["config", "user.name", "Baton Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&repo_dir, &["add", "."]);
        run_git(&repo_dir, &["commit", "-m", "init"]);

        db.upsert_project(&Project {
            id: proj_id.to_string(),
            name: "demo".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: Utc::now().timestamp_millis(),
        })
        .unwrap();
        repo_dir
    }

    #[tokio::test]
    async fn test_archive_task_safe_auto_cleans_empty_worktree_and_preserves_unmerged() {
        let (root, db, orch, proj_id) = setup_test_orch("auto-clean-single");
        let repo_dir = init_git_repo_for_project(&root, &db, &proj_id);
        let repo_str = repo_dir.to_string_lossy().to_string();

        // 1. Empty worktree task -> archive_task_safe(false) cleans directory & branch, marks worktree_cleaned
        let wt_empty = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "1111aaaa-empty",
            "empty analysis task",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let empty_branch = wt_empty.branch_name.clone().unwrap();
        assert!(Path::new(&wt_empty.workdir).exists());
        assert!(git::branch_exists(&repo_str, &empty_branch));

        let mut t_empty = make_task("t-empty", &proj_id, TaskStatus::Done);
        t_empty.isolation_type = ISOLATION_WORKTREE.to_string();
        t_empty.workdir = wt_empty.workdir.clone();
        t_empty.branch_name = wt_empty.branch_name.clone();
        t_empty.base_branch = wt_empty.base_branch.clone();
        t_empty.agy_conversation_id = Some("sess-old".to_string());
        db.insert_task(&t_empty).unwrap();

        let res = orch.archive_task_safe("t-empty", false).unwrap();
        assert!(res.archived);
        assert!(!res.forced);
        assert!(
            !Path::new(&wt_empty.workdir).exists(),
            "empty worktree directory must be removed on safe archive"
        );
        assert!(
            !git::branch_exists(&repo_str, &empty_branch),
            "empty temporary feature branch must be deleted on safe archive"
        );
        let archived = db.get_task("t-empty").unwrap().unwrap();
        assert!(archived.has_status(TaskStatus::Archived));
        assert_eq!(archived.isolation_type, ISOLATION_WORKTREE_CLEANED);
        assert_eq!(archived.workdir, repo_str);
        assert_eq!(archived.agy_conversation_id, None);
        let events = db.list_task_events("t-empty", 20).unwrap();
        assert!(events.iter().any(|e| e.event_type == "cleanup"));

        // Unarchive + ensure_worktree_for_cleaned_task allocates a clean feature branch workspace
        orch.unarchive_task("t-empty").unwrap();
        let unarchived = db.get_task("t-empty").unwrap().unwrap();
        assert!(unarchived.has_status(TaskStatus::Done));
        let recreated = orch
            .task_service
            .ensure_worktree_for_cleaned_task(&unarchived)
            .unwrap();
        assert_eq!(recreated.isolation_type, crate::models::ISOLATION_MAIN_BRANCH);
        assert!(Path::new(&recreated.workdir).exists());
        let _ = git::cleanup_main_branch_workspace(
            &repo_str,
            recreated.branch_name.as_deref(),
            recreated.base_branch.as_deref(),
            true,
        );

        // 2. Uncommitted dirty worktree -> blocked when force=false; preserved even when force=true
        let wt_dirty = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "2222bbbb-dirty",
            "dirty feature task",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let dirty_file = Path::new(&wt_dirty.workdir).join("uncommitted.txt");
        std::fs::write(&dirty_file, "unsaved work\n").unwrap();
        let mut t_dirty = make_task("t-dirty", &proj_id, TaskStatus::Done);
        t_dirty.isolation_type = ISOLATION_WORKTREE.to_string();
        t_dirty.workdir = wt_dirty.workdir.clone();
        t_dirty.branch_name = wt_dirty.branch_name.clone();
        t_dirty.base_branch = wt_dirty.base_branch.clone();
        t_dirty.diff_files_count = 0; // stale cache, rely on live git check
        db.insert_task(&t_dirty).unwrap();

        let blocked_dirty = orch.archive_task_safe("t-dirty", false).unwrap();
        assert!(!blocked_dirty.archived);
        assert!(blocked_dirty
            .preflight
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));
        assert!(dirty_file.exists());

        let forced_dirty = orch.archive_task_safe("t-dirty", true).unwrap();
        assert!(forced_dirty.archived);
        assert!(forced_dirty.forced);
        assert!(
            dirty_file.exists(),
            "forced archive MUST NOT delete unmerged worktree files"
        );
        let dirty_after = db.get_task("t-dirty").unwrap().unwrap();
        assert_eq!(dirty_after.isolation_type, ISOLATION_WORKTREE);
        assert!(git::branch_exists(
            &repo_str,
            wt_dirty.branch_name.as_deref().unwrap()
        ));

        // 3. Committed unmerged worktree -> blocked when force=false; preserved even when force=true
        let wt_commit = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "3333cccc-commit",
            "committed feature task",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        std::fs::write(Path::new(&wt_commit.workdir).join("committed.txt"), "v1\n").unwrap();
        assert!(Command::new("git")
            .current_dir(&wt_commit.workdir)
            .args(["add", "."])
            .output()
            .unwrap()
            .status
            .success());
        assert!(Command::new("git")
            .current_dir(&wt_commit.workdir)
            .args(["commit", "-m", "unmerged commit"])
            .output()
            .unwrap()
            .status
            .success());
        let mut t_commit = make_task("t-commit", &proj_id, TaskStatus::Done);
        t_commit.isolation_type = ISOLATION_WORKTREE.to_string();
        t_commit.workdir = wt_commit.workdir.clone();
        t_commit.branch_name = wt_commit.branch_name.clone();
        t_commit.base_branch = wt_commit.base_branch.clone();
        t_commit.diff_files_count = 0;
        db.insert_task(&t_commit).unwrap();

        let blocked_commit = orch.archive_task_safe("t-commit", false).unwrap();
        assert!(!blocked_commit.archived);
        assert!(blocked_commit
            .preflight
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));
        let forced_commit = orch.archive_task_safe("t-commit", true).unwrap();
        assert!(forced_commit.archived);
        assert!(Path::new(&wt_commit.workdir).join("committed.txt").exists());
        assert_eq!(
            db.get_task("t-commit").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE
        );

        let _ = git::cleanup_worktree(&repo_str, &wt_dirty.workdir, wt_dirty.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(&repo_str, &wt_commit.workdir, wt_commit.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn test_archive_task_safe_handles_missing_dir_and_shared_worktree_edge_cases() {
        let (root, db, orch, proj_id) = setup_test_orch("auto-clean-edges");
        let repo_dir = init_git_repo_for_project(&root, &db, &proj_id);
        let repo_str = repo_dir.to_string_lossy().to_string();

        // Edge A: Worktree directory already missing on disk + empty branch -> prunes & deletes empty branch
        let wt_missing_empty = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "aaaa1111-missing",
            "missing empty wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_missing_empty = wt_missing_empty.branch_name.clone().unwrap();
        std::fs::remove_dir_all(&wt_missing_empty.workdir).unwrap();
        assert!(!Path::new(&wt_missing_empty.workdir).exists());

        let mut t_missing_empty = make_task("t-missing-empty", &proj_id, TaskStatus::Done);
        t_missing_empty.isolation_type = ISOLATION_WORKTREE.to_string();
        t_missing_empty.workdir = wt_missing_empty.workdir.clone();
        t_missing_empty.branch_name = wt_missing_empty.branch_name.clone();
        t_missing_empty.base_branch = wt_missing_empty.base_branch.clone();
        db.insert_task(&t_missing_empty).unwrap();

        let res_a = orch.archive_task_safe("t-missing-empty", false).unwrap();
        assert!(res_a.archived);
        let after_a = db.get_task("t-missing-empty").unwrap().unwrap();
        assert_eq!(after_a.isolation_type, ISOLATION_WORKTREE_CLEANED);
        assert_eq!(after_a.workdir, repo_str);
        assert!(
            !git::branch_exists(&repo_str, &br_missing_empty),
            "empty branch of missing worktree dir should be pruned"
        );

        // Edge B: Worktree dir missing on disk, BUT branch ref still has an unmerged commit ->
        // Fail-Closed: falls back to plain archive while preserving `ISOLATION_WORKTREE`,
        // original `branch_name`, AND the unmerged branch ref so recovery/unarchive never loses it!
        let wt_missing_unmerged = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "bbbb2222-missing-commit",
            "missing committed wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_missing_unmerged = wt_missing_unmerged.branch_name.clone().unwrap();
        std::fs::write(Path::new(&wt_missing_unmerged.workdir).join("keep.txt"), "keep\n").unwrap();
        assert!(Command::new("git")
            .current_dir(&wt_missing_unmerged.workdir)
            .args(["add", "."])
            .output()
            .unwrap()
            .status
            .success());
        assert!(Command::new("git")
            .current_dir(&wt_missing_unmerged.workdir)
            .args(["commit", "-m", "keep branch ref"])
            .output()
            .unwrap()
            .status
            .success());
        std::fs::remove_dir_all(&wt_missing_unmerged.workdir).unwrap();

        let mut t_missing_unmerged = make_task("t-missing-unmerged", &proj_id, TaskStatus::Done);
        t_missing_unmerged.isolation_type = ISOLATION_WORKTREE.to_string();
        t_missing_unmerged.workdir = wt_missing_unmerged.workdir.clone();
        t_missing_unmerged.branch_name = wt_missing_unmerged.branch_name.clone();
        t_missing_unmerged.base_branch = wt_missing_unmerged.base_branch.clone();
        db.insert_task(&t_missing_unmerged).unwrap();

        let res_b = orch.archive_task_safe("t-missing-unmerged", false).unwrap();
        assert!(res_b.archived);
        let after_b = db.get_task("t-missing-unmerged").unwrap().unwrap();
        assert!(after_b.has_status(TaskStatus::Archived));
        assert_eq!(
            after_b.isolation_type, ISOLATION_WORKTREE,
            "task with missing dir but unmerged branch ref MUST retain ISOLATION_WORKTREE"
        );
        assert_eq!(
            after_b.branch_name.as_deref(),
            Some(br_missing_unmerged.as_str()),
            "task with missing dir but unmerged branch ref MUST preserve original branch_name"
        );
        assert!(
            git::branch_exists(&repo_str, &br_missing_unmerged),
            "unmerged branch ref MUST be preserved when worktree dir was already missing"
        );

        // Edge C: Empty worktree shared by a standby team member -> archive preserves shared worktree
        let wt_team = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "cccc3333-team-wt",
            "team shared wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_team = wt_team.branch_name.clone().unwrap();
        let mut t_coder = make_task("t-team-coder", &proj_id, TaskStatus::Done);
        t_coder.team_id = Some("team-shared".to_string());
        t_coder.member_name = "coder".to_string();
        t_coder.isolation_type = ISOLATION_WORKTREE.to_string();
        t_coder.workdir = wt_team.workdir.clone();
        t_coder.branch_name = wt_team.branch_name.clone();
        t_coder.base_branch = wt_team.base_branch.clone();

        let mut t_reviewer = make_task("t-team-reviewer", &proj_id, TaskStatus::Standby);
        t_reviewer.team_id = Some("team-shared".to_string());
        t_reviewer.member_name = "reviewer".to_string();
        t_reviewer.isolation_type = ISOLATION_SHARED.to_string();
        t_reviewer.workdir = wt_team.workdir.clone();
        t_reviewer.branch_name = wt_team.branch_name.clone();
        t_reviewer.base_branch = wt_team.base_branch.clone();
        db.insert_task(&t_coder).unwrap();
        db.insert_task(&t_reviewer).unwrap();

        let res_c = orch.archive_task_safe("t-team-coder", false).unwrap();
        assert!(res_c.archived);
        assert!(
            Path::new(&wt_team.workdir).exists(),
            "shared team worktree MUST NOT be removed while standby teammate exists"
        );
        assert!(git::branch_exists(&repo_str, &br_team));
        assert_eq!(
            db.get_task("t-team-coder").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE
        );

        // Edge D: Empty worktree referenced by unarchived downstream DAG child via inherit_workdir_from
        let wt_dag = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "dddd4444-dag-wt",
            "dag parent wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let mut t_parent = make_task("t-dag-parent", &proj_id, TaskStatus::Done);
        t_parent.isolation_type = ISOLATION_WORKTREE.to_string();
        t_parent.workdir = wt_dag.workdir.clone();
        t_parent.branch_name = wt_dag.branch_name.clone();
        t_parent.base_branch = wt_dag.base_branch.clone();

        let mut t_child = make_task("t-dag-child", &proj_id, TaskStatus::Queued);
        t_child.isolation_type = ISOLATION_SHARED.to_string();
        t_child.workdir = repo_str.clone(); // not yet switched to parent's worktree
        t_child.inherit_workdir_from = Some("t-dag-parent".to_string());
        db.insert_task(&t_parent).unwrap();
        db.insert_task(&t_child).unwrap();

        let res_d = orch.archive_task_safe("t-dag-parent", false).unwrap();
        assert!(res_d.archived);
        assert!(
            Path::new(&wt_dag.workdir).exists(),
            "worktree referenced by unarchived inherit_workdir_from child MUST be preserved"
        );
        assert_eq!(
            db.get_task("t-dag-parent").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE
        );

        let _ = git::cleanup_worktree(&repo_str, &wt_team.workdir, wt_team.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(&repo_str, &wt_dag.workdir, wt_dag.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn test_archive_task_safe_blocks_detached_head_empty_commit_and_transitive_inherit() {
        let (root, db, orch, proj_id) = setup_test_orch("auto-clean-branch-guards");
        let repo_dir = init_git_repo_for_project(&root, &db, &proj_id);
        let repo_str = repo_dir.to_string_lossy().to_string();

        // 1. Worktree checked out on detached HEAD at `main` (clean, 0 diff) while
        //    `task.branch_name` holds an unmerged commit -> Fail-Closed refuses auto-cleanup!
        let wt_detached = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "b2b22222-detached",
            "detached head wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_detached = wt_detached.branch_name.clone().unwrap();
        std::fs::write(Path::new(&wt_detached.workdir).join("secret.txt"), "keep\n").unwrap();
        assert!(Command::new("git")
            .current_dir(&wt_detached.workdir)
            .args(["add", "."])
            .output()
            .unwrap()
            .status
            .success());
        assert!(Command::new("git")
            .current_dir(&wt_detached.workdir)
            .args(["commit", "-m", "unmerged commit on feature branch"])
            .output()
            .unwrap()
            .status
            .success());
        assert!(Command::new("git")
            .current_dir(&wt_detached.workdir)
            .args(["checkout", "--detach", "main"])
            .output()
            .unwrap()
            .status
            .success());
        let mut t_detached = make_task("t-detached-head", &proj_id, TaskStatus::Done);
        t_detached.isolation_type = ISOLATION_WORKTREE.to_string();
        t_detached.workdir = wt_detached.workdir.clone();
        t_detached.branch_name = wt_detached.branch_name.clone();
        t_detached.base_branch = wt_detached.base_branch.clone();
        db.insert_task(&t_detached).unwrap();

        let res_detached = orch.archive_task_safe("t-detached-head", false).unwrap();
        assert!(res_detached.archived);
        let after_detached = db.get_task("t-detached-head").unwrap().unwrap();
        assert_eq!(after_detached.isolation_type, ISOLATION_WORKTREE);
        assert_eq!(
            after_detached.branch_name.as_deref(),
            Some(br_detached.as_str())
        );
        assert!(Path::new(&wt_detached.workdir).exists());
        assert!(
            git::branch_exists(&repo_str, &br_detached),
            "feature branch with unmerged commit MUST NOT be deleted when worktree is detached at main"
        );

        // 2. Worktree on `task.branch_name` with net-zero-diff unmerged commit (`--allow-empty`)
        //    -> Fail-Closed refuses auto-cleanup because branch is not an ancestor of `base_branch`!
        let wt_empty_commit = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "b3b33333-empty-commit",
            "empty commit wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_empty_commit = wt_empty_commit.branch_name.clone().unwrap();
        assert!(Command::new("git")
            .current_dir(&wt_empty_commit.workdir)
            .args(["commit", "--allow-empty", "-m", "unmerged empty commit"])
            .output()
            .unwrap()
            .status
            .success());
        let mut t_empty_commit = make_task("t-empty-commit", &proj_id, TaskStatus::Done);
        t_empty_commit.isolation_type = ISOLATION_WORKTREE.to_string();
        t_empty_commit.workdir = wt_empty_commit.workdir.clone();
        t_empty_commit.branch_name = wt_empty_commit.branch_name.clone();
        t_empty_commit.base_branch = wt_empty_commit.base_branch.clone();
        db.insert_task(&t_empty_commit).unwrap();

        // With the 2ms `is-ancestor` formula, an unmerged `--allow-empty` commit is already
        // caught as `UnmergedWorktree` at preflight (blocking silent archive), and even after
        // explicit force-archival the worktree & branch MUST remain preserved on disk.
        let res_blocked = orch.archive_task_safe("t-empty-commit", false).unwrap();
        assert!(!res_blocked.archived);
        assert!(res_blocked
            .preflight
            .reasons
            .contains(&TaskArchiveRiskReason::UnmergedWorktree));
        let res_empty_commit = orch.archive_task_safe("t-empty-commit", true).unwrap();
        assert!(res_empty_commit.archived);
        let after_empty_commit = db.get_task("t-empty-commit").unwrap().unwrap();
        assert_eq!(after_empty_commit.isolation_type, ISOLATION_WORKTREE);
        assert!(Path::new(&wt_empty_commit.workdir).exists());
        assert!(
            git::branch_exists(&repo_str, &br_empty_commit),
            "branch with unmerged net-zero-diff commit MUST NOT be force-deleted"
        );

        // 3. Multi-hop transitive `inherit_workdir_from` chain:
        //    A(worktree, Done) -> B(shared, Archived, workdir=wt) -> C(shared, Queued, inherit=B)
        //    Archiving A MUST preserve the worktree because C still transitively depends on it!
        let wt_chain = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "c4c44444-chain-wt",
            "transitive chain wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let mut t_a = make_task("t-chain-a", &proj_id, TaskStatus::Done);
        t_a.isolation_type = ISOLATION_WORKTREE.to_string();
        t_a.workdir = wt_chain.workdir.clone();
        t_a.branch_name = wt_chain.branch_name.clone();
        t_a.base_branch = wt_chain.base_branch.clone();

        let mut t_b = make_task("t-chain-b", &proj_id, TaskStatus::Archived);
        t_b.isolation_type = ISOLATION_SHARED.to_string();
        t_b.workdir = wt_chain.workdir.clone();
        t_b.inherit_workdir_from = Some("t-chain-a".to_string());

        let mut t_c = make_task("t-chain-c", &proj_id, TaskStatus::Queued);
        t_c.isolation_type = ISOLATION_SHARED.to_string();
        t_c.workdir = repo_str.clone();
        t_c.inherit_workdir_from = Some("t-chain-b".to_string());

        for t in [&t_a, &t_b, &t_c] {
            db.insert_task(t).unwrap();
        }

        let res_chain = orch.archive_task_safe("t-chain-a", false).unwrap();
        assert!(res_chain.archived);
        assert!(
            Path::new(&wt_chain.workdir).exists(),
            "worktree transitively referenced by queued grandchild C MUST be preserved"
        );
        assert_eq!(
            db.get_task("t-chain-a").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE
        );

        let _ = git::cleanup_worktree(
            &repo_str,
            &wt_detached.workdir,
            wt_detached.branch_name.as_deref(),
            true,
        );
        let _ = git::cleanup_worktree(
            &repo_str,
            &wt_empty_commit.workdir,
            wt_empty_commit.branch_name.as_deref(),
            true,
        );
        let _ = git::cleanup_worktree(
            &repo_str,
            &wt_chain.workdir,
            wt_chain.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn test_archive_completed_tasks_auto_cleans_empty_and_coarchived_worktrees_while_blocking_unmerged()
    {
        let (root, db, orch, proj_id) = setup_test_orch("auto-clean-batch");
        let repo_dir = init_git_repo_for_project(&root, &db, &proj_id);
        let repo_str = repo_dir.to_string_lossy().to_string();

        // 1. Standalone empty worktree task -> auto-cleaned & archived
        let wt_empty = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "5555eeee-batch-empty",
            "batch empty wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_empty = wt_empty.branch_name.clone().unwrap();
        let mut t_empty = make_task("t-batch-empty", &proj_id, TaskStatus::Done);
        t_empty.isolation_type = ISOLATION_WORKTREE.to_string();
        t_empty.workdir = wt_empty.workdir.clone();
        t_empty.branch_name = wt_empty.branch_name.clone();
        t_empty.base_branch = wt_empty.base_branch.clone();

        // 2. Standalone unmerged worktree task -> skipped when include_unmerged=false
        let wt_unmerged = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "6666ffff-batch-dirty",
            "batch dirty wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let dirty_file = Path::new(&wt_unmerged.workdir).join("wip.txt");
        std::fs::write(&dirty_file, "unmerged wip\n").unwrap();
        let mut t_unmerged = make_task("t-batch-unmerged", &proj_id, TaskStatus::Done);
        t_unmerged.isolation_type = ISOLATION_WORKTREE.to_string();
        t_unmerged.workdir = wt_unmerged.workdir.clone();
        t_unmerged.branch_name = wt_unmerged.branch_name.clone();
        t_unmerged.base_branch = wt_unmerged.base_branch.clone();

        // 3. Co-archived DAG parent (worktree) + child (shared) sharing an empty worktree ->
        //    both archived AND empty worktree cleaned!
        let wt_co = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "7777aaaa-batch-co",
            "batch coarchived wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let br_co = wt_co.branch_name.clone().unwrap();
        let mut t_co_parent = make_task("t-co-parent", &proj_id, TaskStatus::Done);
        t_co_parent.isolation_type = ISOLATION_WORKTREE.to_string();
        t_co_parent.workdir = wt_co.workdir.clone();
        t_co_parent.branch_name = wt_co.branch_name.clone();
        t_co_parent.base_branch = wt_co.base_branch.clone();

        let mut t_co_child = make_task("t-co-child", &proj_id, TaskStatus::Done);
        t_co_child.isolation_type = ISOLATION_SHARED.to_string();
        t_co_child.workdir = wt_co.workdir.clone();
        t_co_child.branch_name = wt_co.branch_name.clone();
        t_co_child.base_branch = wt_co.base_branch.clone();
        t_co_child.inherit_workdir_from = Some("t-co-parent".to_string());

        // 4. Parent (Done) + active child (Running) sharing an empty worktree ->
        //    parent archived, child skipped, shared worktree PRESERVED!
        let wt_live_shared = git::prepare_workdir_in_root(
            &repo_str,
            "demo",
            "8888bbbb-batch-live",
            "batch live shared wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let mut t_live_parent = make_task("t-live-parent", &proj_id, TaskStatus::Done);
        t_live_parent.isolation_type = ISOLATION_WORKTREE.to_string();
        t_live_parent.workdir = wt_live_shared.workdir.clone();
        t_live_parent.branch_name = wt_live_shared.branch_name.clone();
        t_live_parent.base_branch = wt_live_shared.base_branch.clone();

        let mut t_live_child = make_task("t-live-child", &proj_id, TaskStatus::Running);
        t_live_child.isolation_type = ISOLATION_SHARED.to_string();
        t_live_child.workdir = wt_live_shared.workdir.clone();
        t_live_child.branch_name = wt_live_shared.branch_name.clone();
        t_live_child.base_branch = wt_live_shared.base_branch.clone();
        t_live_child.inherit_workdir_from = Some("t-live-parent".to_string());

        for t in [
            &t_empty,
            &t_unmerged,
            &t_co_parent,
            &t_co_child,
            &t_live_parent,
            &t_live_child,
        ] {
            db.insert_task(t).unwrap();
        }

        let report = orch.archive_completed_tasks(None, None, false).unwrap();
        assert_eq!(report.archived_count, 4);
        assert_eq!(report.unmerged_skipped_count, 1);
        assert!(report.archived_ids.contains(&"t-batch-empty".to_string()));
        assert!(report.archived_ids.contains(&"t-co-parent".to_string()));
        assert!(report.archived_ids.contains(&"t-co-child".to_string()));
        assert!(report.archived_ids.contains(&"t-live-parent".to_string()));

        // Verify standalone empty worktree was cleaned
        assert!(!Path::new(&wt_empty.workdir).exists());
        assert!(!git::branch_exists(&repo_str, &br_empty));
        assert_eq!(
            db.get_task("t-batch-empty").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE_CLEANED
        );

        // Verify co-archived parent+child empty worktree was cleaned
        assert!(!Path::new(&wt_co.workdir).exists());
        assert!(!git::branch_exists(&repo_str, &br_co));
        assert_eq!(
            db.get_task("t-co-parent").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE_CLEANED
        );
        let co_child_after = db.get_task("t-co-child").unwrap().unwrap();
        assert!(co_child_after.has_status(TaskStatus::Archived));
        assert_eq!(co_child_after.isolation_type, ISOLATION_DIRECT);
        assert_eq!(co_child_after.workdir, repo_str);

        // Verify live-shared worktree was preserved
        assert!(Path::new(&wt_live_shared.workdir).exists());
        assert_eq!(
            db.get_task("t-live-parent").unwrap().unwrap().isolation_type,
            ISOLATION_WORKTREE
        );

        // Verify unmerged worktree was skipped and preserved
        assert!(dirty_file.exists());
        assert!(!db
            .get_task("t-batch-unmerged")
            .unwrap()
            .unwrap()
            .has_status(TaskStatus::Archived));

        // Even with include_unmerged=true, archiving unmerged worktree MUST preserve files & branch!
        let force_batch = orch
            .archive_completed_tasks(Some(&["t-batch-unmerged".to_string()]), None, true)
            .unwrap();
        assert_eq!(force_batch.archived_count, 1);
        assert!(dirty_file.exists());
        let unmerged_after = db.get_task("t-batch-unmerged").unwrap().unwrap();
        assert!(unmerged_after.has_status(TaskStatus::Archived));
        assert_eq!(unmerged_after.isolation_type, ISOLATION_WORKTREE);

        let _ = git::cleanup_worktree(
            &repo_str,
            &wt_unmerged.workdir,
            wt_unmerged.branch_name.as_deref(),
            true,
        );
        let _ = git::cleanup_worktree(
            &repo_str,
            &wt_live_shared.workdir,
            wt_live_shared.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
