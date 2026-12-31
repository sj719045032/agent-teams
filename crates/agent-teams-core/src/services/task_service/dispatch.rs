//! Task dispatch pipeline: guardrail init_script validation, DAG dependency validation,
//! workspace/worktree planning & inheritance, effective prompt assembly, and workflow linking.

use super::worker_launch::resolve_effective_worker_model;
use super::worktree_prep::{
    create_worktree_from_upstream_branch, local_git_branch_exists, PendingWorktreeSpec,
};
use super::{QueuedLaunchSpec, TaskService};
use crate::attachments;
use crate::git;
use crate::guardrails::GuardrailDecision;
use crate::logging;
use crate::models::{
    normalize_provider_id, ContextSourceRef, DispatchTaskInput, Project, Task, TaskStatus,
    WorkspaceAccessMode, ISOLATION_MAIN_BRANCH,
};
use crate::scheduler::{ScheduleDecision, TaskPriority};
use crate::services::project_binding::{resolve_project_binding, ProjectBindingRequest};
use crate::services::task_context_service::{
    inject_transient_block_preserving_slash, MAX_CONTEXT_SOURCES,
};
use crate::services::team_service::build_team_member_preamble_for_db;
use crate::services::workflow_service::emit_workflow_run_updated_for_db;
use crate::worker::permission::PermissionPolicy;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::path::Path;
use uuid::Uuid;

/// Optional cross-stage orchestration metadata passed alongside `DispatchTaskInput`.
///
/// Kept as a companion struct so existing `dispatch_task` callers remain 100% source-compatible
/// while workflow pipelines can inherit upstream worktrees and link tasks to `WorkflowRun` steps.
#[derive(Debug, Clone, Default)]
pub struct TaskDispatchOptions {
    /// Upstream task ID whose worktree / branch this task should inherit seamlessly.
    pub inherit_workdir_from: Option<String>,
    /// Parent `WorkflowRun` ID if this task belongs to a persisted goal pipeline.
    pub workflow_run_id: Option<String>,
    /// Parent `WorkflowStep` ID inside `workflow_run_id`.
    pub workflow_step_id: Option<String>,
    /// Optional inherited project ID (e.g. from a linked `backlog_item_id`) so dispatching
    /// without repeating `project` binds to the concrete project rather than General.
    pub inherited_project_id: Option<String>,
    /// Human-readable source label for `inherited_project_id`.
    pub inherited_project_source: Option<String>,
    /// Transient handoff prompt prefix injected only at CLI invocation time (Events != Prompts).
    pub transient_handoff_prefix: Option<String>,
    /// Explicit workspace access mode (`ReadWrite` default | `ReadOnly` hard write lock).
    pub access_mode: WorkspaceAccessMode,
    /// Optional peer task IDs whose materialized worktrees should be mounted read-only.
    pub mounted_task_ids: Vec<String>,
    /// Optional upstream task IDs (or `"team:<team_id>"`) whose conclusions and full artifact
    /// paths are persisted as non-blocking context refs and injected on cold launch.
    pub context_from_task_ids: Vec<String>,
    /// Internal pre-validated context refs (e.g. team-level `depends_on` forwarded to standby
    /// members so they receive the upstream report once woken without prematurely triggering DAG).
    pub inherited_context_refs: Vec<ContextSourceRef>,
}

struct PlannedTaskWorkspace {
    isolation_type: String,
    workdir: String,
    branch_name: Option<String>,
    base_branch: Option<String>,
    pending_spec: Option<PendingWorktreeSpec>,
    shared_owner_id: Option<String>,
}

impl TaskService {
    pub fn dispatch_task(&self, input: DispatchTaskInput) -> Result<Task> {
        self.dispatch_task_with_options(input, TaskDispatchOptions::default())
    }

    /// Dispatches a task with optional cross-stage worktree inheritance and workflow step linking.
    pub fn dispatch_task_with_options(
        &self,
        input: DispatchTaskInput,
        options: TaskDispatchOptions,
    ) -> Result<Task> {
        self.dispatch_task_inner(input, options)
    }

    /// Links (or unlinks) an existing task to a persisted `WorkflowRun` & `WorkflowStep`.
    pub fn link_task_to_workflow(
        &self,
        task_id: &str,
        workflow_run_id: Option<&str>,
        workflow_step_id: Option<&str>,
    ) -> Result<Task> {
        let existing_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let wf_run = workflow_run_id.map(str::trim).filter(|s| !s.is_empty());
        let raw_wf_step = workflow_step_id.map(str::trim).filter(|s| !s.is_empty());

        let pre_run = wf_run.and_then(|run_id| self.db.get_workflow_run(run_id).ok().flatten());
        let resolved_step_id = match (&pre_run, raw_wf_step) {
            (Some(run), _) => run
                .resolve_step_id(raw_wf_step)
                .or_else(|| raw_wf_step.map(str::to_string)),
            (None, raw) => raw.map(str::to_string),
        };

        self.db
            .update_task_workflow_link(task_id, wf_run, resolved_step_id.as_deref())?;

        // Keep WorkflowStep.linked_task_id / linked_team_id bidirectionally synchronized and
        // mutually exclusive, reusing `pre_run` loaded before `update_task_workflow_link` so
        // read-time link hydration cannot shadow persistence or suppress `workflow-run-updated`.
        let mut updated_workflow_run_id: Option<String> = None;
        if let (Some(run_id), Some(step_id), Some(run)) =
            (wf_run, resolved_step_id.as_deref(), pre_run)
        {
            if let Some(mut step) = run.steps.into_iter().find(|s| s.id == step_id) {
                if let Some(tid) = existing_task
                    .team_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    step.bind_team(tid);
                } else {
                    step.bind_task(task_id);
                }
                step.updated_at = Utc::now().timestamp_millis();
                if self.db.update_workflow_step(&step).unwrap_or(false) {
                    updated_workflow_run_id = Some(run_id.to_string());
                }
            }
        }

        let updated = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_task_updated(task_id);
        if let Some(run_id) = updated_workflow_run_id {
            emit_workflow_run_updated_for_db(&self.db, self.host.as_ref(), &run_id);
        }
        Ok(updated)
    }

    fn dispatch_task_inner(
        &self,
        input: DispatchTaskInput,
        options: TaskDispatchOptions,
    ) -> Result<Task> {
        let transient_handoff_prefix = options.transient_handoff_prefix;
        let inherit_workdir_from = options
            .inherit_workdir_from
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let workflow_run_id = options
            .workflow_run_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_workflow_step_id = options
            .workflow_step_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let workflow_step_id = if let Some(ref wf_id) = workflow_run_id {
            if let Ok(Some(run)) = self.db.get_workflow_run(wf_id) {
                run.resolve_step_id(raw_workflow_step_id.as_deref())
                    .or(raw_workflow_step_id)
            } else {
                raw_workflow_step_id
            }
        } else {
            raw_workflow_step_id
        };

        // Derive any concrete inherited project binding from shared workdir, upstream workdir
        // inheritance, linked workflow run, or caller-supplied inherited project (e.g. backlog item).
        let (inherited_proj_id, inherited_source, enforce_inherited_match) = if let Some(share_tid) =
            input
                .share_workdir_from_task_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let owner = self
                .db
                .get_task(share_tid)?
                .ok_or_else(|| anyhow!("共享工作目录的目标任务不存在: {}", share_tid))?;
            (Some(owner.project_id), Some("share_workdir_from_task_id"), true)
        } else if let Some(ref inherit_tid) = inherit_workdir_from {
            let upstream = self
                .db
                .get_task(inherit_tid)?
                .ok_or_else(|| anyhow!("继承工作区的上游任务不存在: {}", inherit_tid))?;
            (Some(upstream.project_id), Some("inherit_workdir_from"), true)
        } else if let Some(ref wf_id) = workflow_run_id {
            let wf_proj = self
                .db
                .get_workflow_run(wf_id)?
                .map(|r| r.project_id);
            (wf_proj, Some("workflow_run_id"), false)
        } else if let Some(inh_id) = options
            .inherited_project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            (
                Some(inh_id.to_string()),
                options.inherited_project_source.as_deref(),
                false,
            )
        } else {
            (None, None, false)
        };

        let project = resolve_project_binding(
            &self.db,
            &ProjectBindingRequest {
                raw_project: &input.project_id,
                inherited_project_id: inherited_proj_id.as_deref(),
                inherited_source,
                enforce_inherited_match,
                requested_isolation: input.isolation.as_deref(),
                context_texts: vec![input.title.as_str(), input.prompt.as_str()],
                require_explicit_project: false,
            },
        )?;

        let settings = self.db.load_settings().unwrap_or_default();
        let task_id = Uuid::new_v4().to_string();
        let resolved_mode = PermissionPolicy::resolve_dispatch_mode(
            input.mode.as_deref(),
            &settings.default_worker_mode,
            input.allow_mode_escalation,
        );
        if resolved_mode.clamped {
            logging::warn(
                "permission",
                &format!(
                    "任务 '{}' 请求权限模式 '{}' 超出用户全局默认上限 '{}'，已自动钳制为 '{}'",
                    input.title,
                    resolved_mode
                        .requested
                        .map(|m| m.as_str())
                        .unwrap_or("unknown"),
                    settings.default_worker_mode,
                    resolved_mode.effective.as_str()
                ),
            );
        }
        let mode = resolved_mode.effective.as_str().to_string();
        let req_iso = input
            .isolation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");

        let resolved_attachments = self.db.get_attachments_by_ids(
            &input
                .attachment_ids
                .iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .cloned()
                .collect::<Vec<_>>(),
        )?;

        let provider = input
            .provider
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(normalize_provider_id)
            .unwrap_or_else(|| normalize_provider_id(&settings.default_worker_provider));

        let model = resolve_effective_worker_model(
            input.model.as_deref(),
            &provider,
            &settings.default_worker_provider,
            &settings.worker_model,
        );

        // 1. Validate project init_script via Guardrails + write audit log
        let (effective_init_script, guardrail_warning) =
            self.validate_project_init_script(&task_id, &project)?;

        // 2. Validate DAG dependencies (cycle detection & upstream existence) and explicit context refs
        let (depends_on, pending_deps_count) =
            self.validate_and_resolve_dag_deps(&task_id, &input.depends_on)?;
        let resolved_context_refs = self
            .task_context_service
            .resolve_and_validate_context_refs(&options.context_from_task_ids, Some(&task_id))?;

        let mut persisted_context_refs: Vec<ContextSourceRef> = Vec::new();
        let mut seen_ctx: std::collections::HashSet<ContextSourceRef> =
            std::collections::HashSet::new();
        let mut context_labels: Vec<String> = Vec::new();
        for item in resolved_context_refs {
            if seen_ctx.insert(item.reference.clone()) {
                let short: String = item.reference.id.chars().take(8).collect();
                context_labels.push(format!("《{}》({})", item.title, short));
                persisted_context_refs.push(item.reference);
            }
        }
        for inherited in options.inherited_context_refs {
            if seen_ctx.insert(inherited.clone()) {
                persisted_context_refs.push(inherited);
            }
        }
        if persisted_context_refs.len() > MAX_CONTEXT_SOURCES {
            return Err(anyhow!(
                "单次最多关联 {} 个前序上下文来源（当前 {} 个），请精简后重试",
                MAX_CONTEXT_SOURCES,
                persisted_context_refs.len()
            ));
        }

        let access_mode = options.access_mode;
        let mounted_task_ids: Vec<String> = options
            .mounted_task_ids
            .into_iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();

        // 3. Persist task in initial `queued`/`standby` state + dependencies + context refs BEFORE
        //    entering TaskScheduler to eliminate any enqueue/promotion race condition.
        let (mut task, needs_async_worktree, linked_workflow_run_id) =
            self.persist_dispatched_task_locked(
                &project,
                &task_id,
                &input,
                mode,
                model,
                &provider,
                req_iso,
                inherit_workdir_from,
                workflow_run_id,
                workflow_step_id,
                access_mode,
                mounted_task_ids,
                effective_init_script.as_deref(),
                &depends_on,
                &persisted_context_refs,
                pending_deps_count,
            )?;

        if let Some(ref wf_run_id) = linked_workflow_run_id {
            emit_workflow_run_updated_for_db(&self.db, self.host.as_ref(), wf_run_id);
        }

        let dep_note = if depends_on.is_empty() {
            String::new()
        } else {
            format!("\n前置依赖：{}", depends_on.join(", "))
        };
        let ctx_note = if context_labels.is_empty() {
            String::new()
        } else {
            format!("\n前序上下文：{}", context_labels.join("、"))
        };
        let _ = self.db.append_task_event_with_attachments(
            &task.id,
            "dispatch",
            None,
            Some("user_input"),
            &format!(
                "派发任务到 {} [{} | {}]{}{}\n指令：{}",
                task.workdir, task.isolation_type, task.mode, dep_note, ctx_note, task.prompt
            ),
            &resolved_attachments,
        );
        if let Some(warn_msg) = guardrail_warning {
            let _ = self.db.append_task_event(
                &task.id,
                TaskStatus::WaitingInput.as_str(),
                None,
                Some("guardrail"),
                &warn_msg,
            );
        }

        let effective_prompt = self.build_dispatch_effective_prompt(
            &project,
            &task,
            transient_handoff_prefix.as_deref(),
        );

        if !input.start_immediately {
            self.emit_tasks_changed();
            return Ok(task);
        }

        let att_paths: Vec<String> = resolved_attachments
            .iter()
            .map(|a| a.storage_path.clone())
            .collect();

        // Store launch spec BEFORE enqueuing so any concurrent promotion always sees
        // both the DB row and full attachment/handoff context.
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                task.id.clone(),
                QueuedLaunchSpec {
                    prompt: effective_prompt,
                    force_skip_permissions: false,
                    attachment_paths: att_paths,
                    native_team: input.native_team,
                },
            );

        // 4. Now enqueue into TaskScheduler if there are no pending DAG dependencies.
        self.enqueue_or_launch_dispatched_task(
            &mut task,
            &project.id,
            &provider,
            needs_async_worktree,
            pending_deps_count,
        )?;
        Ok(task)
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_dispatched_task_locked(
        &self,
        project: &Project,
        task_id: &str,
        input: &DispatchTaskInput,
        mode: String,
        model: String,
        provider: &str,
        req_iso: &str,
        inherit_workdir_from: Option<String>,
        workflow_run_id: Option<String>,
        workflow_step_id: Option<String>,
        access_mode: WorkspaceAccessMode,
        mounted_task_ids: Vec<String>,
        effective_init_script: Option<&str>,
        depends_on: &[String],
        context_refs: &[ContextSourceRef],
        pending_deps_count: usize,
    ) -> Result<(Task, bool, Option<String>)> {
        let initial_step_text = if !input.start_immediately {
            "休眠待命中（被 @提及时自动唤醒）".to_string()
        } else if pending_deps_count > 0 {
            format!("等待 {} 个前置依赖任务完成...", pending_deps_count)
        } else {
            format!("准备调度 {} 子 Agent...", provider)
        };

        let team_id = input
            .team_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let member_name = input
            .member_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_default();

        // Hold per-project git lock across running_count check + fast workdir planning + task insert
        // to eliminate TOCTOU race where two concurrent dispatches both land in `direct` mode,
        // WITHOUT blocking MCP responses on slow `git worktree add` or `init_script` execution.
        let git_lock = self.project_git_lock(&project.id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        let read_only_unbranched = access_mode.is_read_only()
            && input
                .share_workdir_from_task_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none();

        let _ = req_iso;
        let planned = self.plan_task_workspace_locked(
            project,
            task_id,
            &input.title,
            &input.prompt,
            read_only_unbranched,
            input.share_workdir_from_task_id.as_deref(),
            inherit_workdir_from.as_deref(),
            effective_init_script,
        )?;

        let checked_out_main_branch = planned.isolation_type == ISOLATION_MAIN_BRANCH;
        let main_branch_name = planned.branch_name.clone();
        let main_base_branch = planned.base_branch.clone();

        let now = Utc::now().timestamp_millis();
        let initial_status = if input.start_immediately {
            TaskStatus::Queued
        } else {
            TaskStatus::Standby
        };
        let task = Task {
            id: task_id.to_string(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: input.title.trim().to_string(),
            prompt: input.prompt.trim().to_string(),
            status: initial_status.as_str().to_string(),
            mode,
            model,
            provider: provider.to_string(),
            isolation_type: planned.isolation_type,
            workdir: planned.workdir,
            branch_name: planned.branch_name,
            base_branch: planned.base_branch,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: initial_step_text,
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id,
            member_name,
            verify_retries_used: 0,
            inherit_workdir_from,
            workflow_run_id: workflow_run_id.clone(),
            workflow_step_id: workflow_step_id.clone(),
            access_mode,
            mounted_task_ids,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };

        if let Err(e) = self.db.insert_task(&task) {
            if checked_out_main_branch {
                let _ = git::cleanup_main_branch_workspace(
                    &project.path,
                    main_branch_name.as_deref(),
                    main_base_branch.as_deref(),
                    true,
                );
            }
            return Err(e);
        }

        let has_pending_wt = planned.pending_spec.is_some();
        if let Some(spec) = planned.pending_spec {
            self.worktree_prep.register_planned_worktree(&task.id, spec);
        }
        if let Some(owner_id) = planned.shared_owner_id {
            self.worktree_prep
                .register_shared_owner(&task.id, &owner_id);
        }

        if !depends_on.is_empty() {
            if let Err(e) = self.db.add_task_dependencies(&task.id, depends_on) {
                logging::warn("dag", &format!("持久化任务依赖关系失败: {}", e));
            }
        }
        if !context_refs.is_empty() {
            if let Err(e) = self.db.add_task_context_refs(&task.id, context_refs) {
                logging::warn("context", &format!("持久化前序上下文关联失败: {}", e));
            }
        }
        let mut linked_workflow_run_id: Option<String> = None;
        if task.team_id.is_none() {
            if let (Some(ref wf_run_id), Some(ref wf_step_id)) =
                (&workflow_run_id, &workflow_step_id)
            {
                if let Ok(Some(run)) = self.db.get_workflow_run(wf_run_id) {
                    if let Some(mut step) = run.steps.into_iter().find(|s| s.id == *wf_step_id) {
                        step.bind_task(task.id.clone());
                        step.updated_at = Utc::now().timestamp_millis();
                        if self.db.update_workflow_step(&step).unwrap_or(false) {
                            linked_workflow_run_id = Some(wf_run_id.clone());
                        }
                    }
                }
            }
        }
        Ok((task, has_pending_wt, linked_workflow_run_id))
    }

    fn validate_project_init_script(
        &self,
        task_id: &str,
        project: &Project,
    ) -> Result<(Option<String>, Option<String>)> {
        let mut effective_init_script = project
            .init_script
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut guardrail_warning: Option<String> = None;

        if let Some(ref script) = effective_init_script {
            let decision = self.diagnostics_service.evaluate_command_guardrail(
                Some(task_id),
                Some(&project.id),
                "init_script",
                script,
                Path::new(&project.path),
            );
            match decision {
                GuardrailDecision::Allow => {}
                GuardrailDecision::Block {
                    rule_id, reason, ..
                } => {
                    return Err(anyhow!(
                        "安全护栏已拦截危险的 init_script [{}]: {}",
                        rule_id,
                        reason
                    ));
                }
                GuardrailDecision::RequireApproval {
                    rule_id, reason, ..
                } => {
                    effective_init_script = None;
                    guardrail_warning = Some(format!(
                        "安全护栏已跳过需人工审批的 init_script [{}]: {}",
                        rule_id, reason
                    ));
                }
            }
        }
        Ok((effective_init_script, guardrail_warning))
    }

    fn validate_and_resolve_dag_deps(
        &self,
        task_id: &str,
        raw_depends_on: &[String],
    ) -> Result<(Vec<String>, usize)> {
        let mut depends_on: Vec<String> = Vec::new();
        for raw_dep in raw_depends_on {
            let dep = raw_dep.trim().to_string();
            if !dep.is_empty() && !depends_on.contains(&dep) {
                depends_on.push(dep);
            }
        }

        let mut pending_deps_count = 0usize;
        if !depends_on.is_empty() {
            let mut dag = self.build_dag_from_db()?;
            for dep_id in &depends_on {
                let upstream = self
                    .db
                    .get_task(dep_id)?
                    .ok_or_else(|| anyhow!("前置依赖任务不存在: {}", dep_id))?;
                dag.add_dependency(task_id, dep_id)?;
                if !upstream.has_status(TaskStatus::Done) {
                    pending_deps_count += 1;
                }
            }
        }
        Ok((depends_on, pending_deps_count))
    }

    /// Inspects whether `project.path` is currently occupied by another task (either holding
    /// `ISOLATION_MAIN_BRANCH` until merged/released, or a live task executing in `project.path`).
    /// Must be called while holding `project_git_lock(&project.id)`.
    pub(super) fn inspect_main_dir_occupancy_locked(
        &self,
        project: &Project,
        exclude_task_id: &str,
    ) -> (bool, Option<String>) {
        let proj_key = git::normalize_workdir_key(&project.path);
        let tasks = self
            .db
            .list_tasks_for_project(&project.id)
            .unwrap_or_default();
        for other in &tasks {
            if other.id == exclude_task_id {
                continue;
            }
            if other.is_main_branch_workspace() {
                return (true, other.base_branch.clone());
            }
        }
        if !proj_key.is_empty() {
            for other in &tasks {
                if other.id == exclude_task_id {
                    continue;
                }
                if other.is_live() && git::normalize_workdir_key(&other.workdir) == proj_key {
                    return (true, other.base_branch.clone());
                }
            }
        }
        (false, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_task_workspace_locked(
        &self,
        project: &Project,
        task_id: &str,
        title: &str,
        prompt: &str,
        read_only_unbranched: bool,
        share_workdir_from_task_id: Option<&str>,
        inherit_workdir_from: Option<&str>,
        effective_init_script: Option<&str>,
    ) -> Result<PlannedTaskWorkspace> {
        if let Some(share_tid) = share_workdir_from_task_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let owner = self
                .db
                .get_task(share_tid)?
                .ok_or_else(|| anyhow!("共享工作目录的目标任务不存在: {}", share_tid))?;
            return Ok(PlannedTaskWorkspace {
                isolation_type: "shared".to_string(),
                workdir: owner.workdir,
                branch_name: owner.branch_name,
                base_branch: owner.base_branch,
                pending_spec: None,
                shared_owner_id: Some(share_tid.to_string()),
            });
        }

        if let Some(inherit_tid) = inherit_workdir_from {
            let upstream = self
                .db
                .get_task(inherit_tid)?
                .ok_or_else(|| anyhow!("继承工作区的上游任务不存在: {}", inherit_tid))?;
            let upstream_has_feature_ws = upstream.owns_feature_branch_workspace()
                || upstream.isolation_type == crate::models::ISOLATION_SHARED;
            let upstream_dir_exists =
                !upstream.workdir.trim().is_empty() && Path::new(&upstream.workdir).exists();
            let upstream_pending_wt = upstream.is_non_terminal();
            if upstream_has_feature_ws && (upstream_dir_exists || upstream_pending_wt) {
                // Seamlessly reuse upstream's live/pending workspace so committed & uncommitted
                // changes flow directly into the next pipeline stage with zero code loss.
                let owner_id = self
                    .find_shared_workdir_owner_id(&upstream)
                    .unwrap_or_else(|| upstream.id.clone());
                return Ok(PlannedTaskWorkspace {
                    isolation_type: "shared".to_string(),
                    workdir: upstream.workdir,
                    branch_name: upstream.branch_name,
                    base_branch: upstream.base_branch,
                    pending_spec: None,
                    shared_owner_id: Some(owner_id),
                });
            }
            if let Some(ref up_branch) = upstream
                .branch_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .filter(|b| {
                    !project.is_builtin_workspace() && local_git_branch_exists(&project.path, b)
                })
            {
                // Upstream worktree directory was cleaned up, but its branch still exists:
                // create a fresh isolated worktree branched cleanly from upstream's branch.
                let (wt_dir, new_branch) = create_worktree_from_upstream_branch(
                    &project.path,
                    &project.name,
                    task_id,
                    title,
                    prompt,
                    up_branch,
                    self.worktrees_root(),
                )?;
                let base = upstream
                    .base_branch
                    .clone()
                    .or_else(|| Some(up_branch.clone()));
                return Ok(PlannedTaskWorkspace {
                    isolation_type: "worktree".to_string(),
                    workdir: wt_dir,
                    branch_name: Some(new_branch),
                    base_branch: base,
                    pending_spec: None,
                    shared_owner_id: None,
                });
            }
            // Upstream ran without a feature branch (e.g. legacy direct/read-only): plan a normal
            // workspace for the downstream task while preserving `inherit_workdir_from` lineage.
            return self.plan_standard_project_workspace_locked(
                project,
                task_id,
                title,
                prompt,
                read_only_unbranched,
                effective_init_script,
            );
        }

        if project.is_builtin_workspace() {
            let subdir_name = git::build_workspace_subdir_name(task_id, title);
            let subdir = Path::new(&project.path).join(subdir_name);
            std::fs::create_dir_all(&subdir)?;
            return Ok(PlannedTaskWorkspace {
                isolation_type: "direct".to_string(),
                workdir: subdir.to_string_lossy().to_string(),
                branch_name: None,
                base_branch: None,
                pending_spec: None,
                shared_owner_id: None,
            });
        }

        self.plan_standard_project_workspace_locked(
            project,
            task_id,
            title,
            prompt,
            read_only_unbranched,
            effective_init_script,
        )
    }

    fn plan_standard_project_workspace_locked(
        &self,
        project: &Project,
        task_id: &str,
        title: &str,
        prompt: &str,
        read_only_unbranched: bool,
        effective_init_script: Option<&str>,
    ) -> Result<PlannedTaskWorkspace> {
        let (main_dir_occupied, occupied_base) =
            self.inspect_main_dir_occupancy_locked(project, task_id);
        let mut plan = git::plan_unified_workdir_in_root(
            &project.path,
            &project.name,
            task_id,
            title,
            Some(prompt),
            main_dir_occupied,
            occupied_base.as_deref(),
            read_only_unbranched,
            self.worktrees_root(),
        )?;

        // When allocated the main directory, atomically create & check out the feature branch
        // right now under `project_git_lock`. If checkout fails for any reason (e.g. git lockfile),
        // gracefully fall back to planning an isolated worktree.
        if plan.isolation_type == ISOLATION_MAIN_BRANCH {
            if let Some(ref br) = plan.branch_name {
                if let Err(e) = git::checkout_main_branch_workspace(&project.path, br) {
                    logging::warn(
                        "workspace",
                        &format!(
                            "主目录切换特性分支 {} 失败，自动退避为隔离 Worktree: {}",
                            br, e
                        ),
                    );
                    plan = git::plan_unified_workdir_in_root(
                        &project.path,
                        &project.name,
                        task_id,
                        title,
                        Some(prompt),
                        true,
                        plan.base_branch.as_deref(),
                        false,
                        self.worktrees_root(),
                    )?;
                }
            }
        }

        let pending_spec = if plan.needs_materialization {
            Some(PendingWorktreeSpec {
                project_path: project.path.clone(),
                plan: plan.clone(),
                init_script: effective_init_script
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            })
        } else {
            None
        };
        Ok(PlannedTaskWorkspace {
            isolation_type: plan.isolation_type,
            workdir: plan.workdir,
            branch_name: plan.branch_name,
            base_branch: plan.base_branch,
            pending_spec,
            shared_owner_id: None,
        })
    }

    fn build_dispatch_effective_prompt(
        &self,
        project: &Project,
        task: &Task,
        transient_handoff_prefix: Option<&str>,
    ) -> String {
        let mut effective_prompt = if project.default_instructions.trim().is_empty() {
            task.prompt.clone()
        } else {
            format!(
                "{}\n\n[项目默认规范与约束]\n{}",
                task.prompt,
                project.default_instructions.trim()
            )
        };
        if let Some(handoff_prefix) = transient_handoff_prefix
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            effective_prompt =
                inject_transient_block_preserving_slash(&effective_prompt, handoff_prefix);
        }
        if let Some(ref tid) = task.team_id {
            let preamble =
                build_team_member_preamble_for_db(&self.db, tid, &task.id, &task.member_name);
            if !preamble.is_empty() {
                effective_prompt =
                    inject_transient_block_preserving_slash(&effective_prompt, &preamble);
            }
        }
        effective_prompt
    }

    fn enqueue_or_launch_dispatched_task(
        &self,
        task: &mut Task,
        project_id: &str,
        provider: &str,
        needs_async_worktree: bool,
        pending_deps_count: usize,
    ) -> Result<()> {
        if pending_deps_count > 0 {
            self.emit_tasks_changed();
            return Ok(());
        }

        match self
            .scheduler
            .enqueue(&task.id, project_id, TaskPriority::Normal)
        {
            ScheduleDecision::RunNow => {
                let spec = self
                    .queued_launches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&task.id);
                let step = if needs_async_worktree {
                    "正在准备隔离工作区 (Worktree)...".to_string()
                } else {
                    format!("正在启动 {} 子 Agent...", provider)
                };
                let transitioned = self
                    .db
                    .update_task_status_if(
                        &task.id,
                        &[TaskStatus::Queued.as_str()],
                        TaskStatus::Running.as_str(),
                        Some(&step),
                        None,
                        None,
                        None,
                    )
                    .unwrap_or(false);
                if !transitioned {
                    let _ = self.scheduler.cancel(&task.id);
                    if let Ok(Some(cur)) = self.db.get_task(&task.id) {
                        *task = cur;
                    }
                    self.emit_tasks_changed();
                    return Ok(());
                }
                task.status = TaskStatus::Running.as_str().to_string();
                task.latest_step_text = step;
                self.emit_tasks_changed();

                if let Some(spec) = spec {
                    if let Err(e) = self.spawn_worker_run(
                        task,
                        spec.prompt,
                        spec.force_skip_permissions,
                        spec.attachment_paths,
                        spec.native_team,
                    ) {
                        self.rollback_failed_worker_launch(task, "启动子 Agent 失败", &e);
                        return Err(e);
                    }
                } else {
                    let e = anyhow!("任务启动配置丢失，已中止调度");
                    self.rollback_failed_worker_launch(task, "启动子 Agent 失败", &e);
                    return Err(e);
                }
            }
            ScheduleDecision::Queued { position } => {
                let step = format!("并发槽位已满，排队等待中（第 {} 位）...", position);
                if self
                    .db
                    .update_task_status_if(
                        &task.id,
                        &[TaskStatus::Queued.as_str()],
                        TaskStatus::Queued.as_str(),
                        Some(&step),
                        None,
                        None,
                        None,
                    )
                    .unwrap_or(false)
                {
                    task.latest_step_text = step;
                } else if let Ok(Some(cur)) = self.db.get_task(&task.id) {
                    *task = cur;
                }
                self.emit_tasks_changed();
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::models::{DeliveryPolicy, DispatchTaskInput, Project, Task};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::process::Command;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_build_upstream_results_populates_real_changed_files_and_inherit_workdir_from() {
        // Real temp git repo with an upstream worktree containing both committed & uncommitted changes
        let root = std::env::temp_dir().join(format!(
            "baton-inherit-wt-test-{}",
            uuid::Uuid::new_v4()
        ));
        let repo_dir = root.join("repo");
        let wt_dir = root.join("wt-stage1");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let run_git = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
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
        std::fs::write(repo_dir.join("README.md"), "# demo\n").unwrap();
        run_git(&repo_dir, &["add", "-A"]);
        run_git(&repo_dir, &["commit", "-m", "initial"]);

        // Create upstream worktree on branch feat/stage1
        run_git(
            &repo_dir,
            &[
                "worktree",
                "add",
                "-b",
                "feat/stage1",
                wt_dir.to_str().unwrap(),
                "main",
            ],
        );
        std::fs::write(wt_dir.join("stage1.rs"), "pub fn stage1() {}\n").unwrap();
        run_git(&wt_dir, &["add", "stage1.rs"]);
        run_git(&wt_dir, &["commit", "-m", "add stage1"]);
        // Also add an uncommitted file in upstream worktree
        std::fs::write(wt_dir.join("uncommitted.txt"), "wip notes\n").unwrap();

        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let host = Arc::new(crate::host::NoopHostBridge);
        let orch = Orchestrator::new(Arc::clone(&db), host, tokio::runtime::Handle::current());

        let now = Utc::now().timestamp_millis();
        let proj = Project {
            id: "proj-inherit".into(),
            name: "inherit-demo".into(),
            path: repo_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&proj).unwrap();

        let upstream_task = Task {
            id: "task-stage1".into(),
            project_id: proj.id.clone(),
            project_name: proj.name.clone(),
            title: "Stage 1 scaffold".into(),
            prompt: "create stage1".into(),
            status: "done".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt_dir.to_string_lossy().to_string(),
            branch_name: Some("feat/stage1".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("Scaffolded stage1".into()),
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
        db.insert_task(&upstream_task).unwrap();

        // 3. build_upstream_results MUST populate real changed_files (both committed + untracked!)
        let upstreams = orch
            .task_service
            .build_upstream_results(&["task-stage1".to_string()]);
        assert_eq!(upstreams.len(), 1);
        assert!(
            upstreams[0].changed_files.contains(&"stage1.rs".to_string()),
            "expected committed stage1.rs in changed_files: {:?}",
            upstreams[0].changed_files
        );
        assert!(
            upstreams[0]
                .changed_files
                .contains(&"uncommitted.txt".to_string()),
            "expected untracked uncommitted.txt in changed_files: {:?}",
            upstreams[0].changed_files
        );
        assert!(upstreams[0].diff_files_count >= 2);

        // 4. Create downstream task with `inherit_workdir_from` (start_immediately=false so no CLI spawns)
        let wf = orch
            .start_workflow_run(
                &proj.id,
                None,
                "Multi-stage pipeline",
                vec![crate::services::workflow_service::WorkflowStepSpec {
                    name: "Stage 2 implement".into(),
                    kind: crate::models::WorkflowStepKind::Implement,
                    linked_task_id: None,
                    linked_team_id: None,
                    on_failure: crate::models::WorkflowFailurePolicy::Pause,
                    max_retries: Some(0),
                    command: None,
                    irreversible: false,
                    summary: None,
                }],
                None,
            )
            .unwrap();
        let step_id = wf.steps[0].id.clone();

        let downstream = orch
            .dispatch_task_with_options(
                DispatchTaskInput {
                    project_id: proj.id.clone(),
                    title: "Stage 2 implement".into(),
                    prompt: "build on stage1".into(),
                    isolation: Some("worktree".into()),
                    mode: Some("auto".into()),
                    model: None,
                    provider: Some("agy".into()),
                    attachment_ids: vec![],
                    depends_on: vec!["task-stage1".into()],
                    allow_mode_escalation: false,
                    native_team: false,
                    team_id: None,
                    member_name: None,
                    share_workdir_from_task_id: None,
                    extra_dirs: vec![],
                    start_immediately: false,
                },
                TaskDispatchOptions {
                    inherit_workdir_from: Some("task-stage1".into()),
                    workflow_run_id: Some(wf.id.clone()),
                    workflow_step_id: Some(step_id.clone()),
                    access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                    mounted_task_ids: vec![],
                    inherited_project_id: None,
                    inherited_project_source: None,
                    transient_handoff_prefix: None,
                    ..TaskDispatchOptions::default()
                },
            )
            .unwrap();

        assert_eq!(downstream.isolation_type, "shared");
        assert_eq!(downstream.workdir, wt_dir.to_string_lossy().to_string());
        assert_eq!(downstream.branch_name.as_deref(), Some("feat/stage1"));
        assert_eq!(
            downstream.inherit_workdir_from.as_deref(),
            Some("task-stage1")
        );
        assert_eq!(downstream.workflow_run_id.as_deref(), Some(wf.id.as_str()));
        assert_eq!(
            downstream.workflow_step_id.as_deref(),
            Some(step_id.as_str())
        );
        // Verify both upstream files exist right inside downstream's workdir!
        assert!(std::path::Path::new(&downstream.workdir)
            .join("stage1.rs")
            .is_file());
        assert!(std::path::Path::new(&downstream.workdir)
            .join("uncommitted.txt")
            .is_file());
        // Verify workflow step was bidirectionally linked to downstream task
        let reloaded_wf = orch.get_workflow_run(&wf.id).unwrap().unwrap();
        assert_eq!(
            reloaded_wf.steps[0].linked_task_id.as_deref(),
            Some(downstream.id.as_str())
        );

        // 5. If upstream worktree dir was cleaned up while branch `feat/stage1` still exists,
        //    downstream cleanly branches a new worktree from `feat/stage1` keeping committed code!
        run_git(
            &repo_dir,
            &["worktree", "remove", "--force", wt_dir.to_str().unwrap()],
        );
        assert!(!wt_dir.exists());

        let stage3 = orch
            .dispatch_task_with_options(
                DispatchTaskInput {
                    project_id: proj.id.clone(),
                    title: "Stage 3 integration verify".into(),
                    prompt: "verify stage1 branch".into(),
                    isolation: Some("worktree".into()),
                    mode: Some("auto".into()),
                    model: None,
                    provider: Some("agy".into()),
                    attachment_ids: vec![],
                    depends_on: vec![],
                    allow_mode_escalation: false,
                    native_team: false,
                    team_id: None,
                    member_name: None,
                    share_workdir_from_task_id: None,
                    extra_dirs: vec![],
                    start_immediately: false,
                },
                TaskDispatchOptions {
                    inherit_workdir_from: Some("task-stage1".into()),
                    workflow_run_id: None,
                    workflow_step_id: None,
                    access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                    mounted_task_ids: vec![],
                    inherited_project_id: None,
                    inherited_project_source: None,
                    transient_handoff_prefix: None,
                    ..TaskDispatchOptions::default()
                },
            )
            .unwrap();
        assert_eq!(stage3.isolation_type, "worktree");
        assert!(
            std::path::Path::new(&stage3.workdir)
                .join("stage1.rs")
                .is_file(),
            "new worktree branched from feat/stage1 must contain committed stage1.rs"
        );

        // Clean up the newly materialized temp worktree before removing root
        let _ = Command::new("git")
            .arg("-C")
            .arg(&repo_dir)
            .args(["worktree", "remove", "--force", &stage3.workdir])
            .output();

        // 6. link_task_to_workflow updates task and step cleanly
        let linked = orch
            .link_task_to_workflow(&stage3.id, Some(&wf.id), Some(&step_id))
            .unwrap();
        assert_eq!(linked.workflow_run_id.as_deref(), Some(wf.id.as_str()));
        assert_eq!(linked.workflow_step_id.as_deref(), Some(step_id.as_str()));

        let _ = std::fs::remove_dir_all(&root);
    }
}
