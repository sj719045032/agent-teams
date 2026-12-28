use crate::attachments;
use crate::dag::{self, TaskDag, UpstreamTaskResult};
use crate::db::Database;
use crate::git;
use crate::guardrails::GuardrailDecision;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::migrations::TelemetryRun;
use crate::models::{
    normalize_mode, normalize_provider_id, AutonomyLevel, DispatchTaskInput, Task, TaskEvent,
};
use crate::orchestrator::{Orchestrator, QueuedLaunchSpec};
use crate::scheduler::{ScheduleDecision, TaskPriority};
use crate::worker::approval::{ElevationRequest, PendingApproval};
use crate::worker::interactive::{run_interactive_worker, InteractiveWorkerRequest};
use crate::worker::permission::{PermissionMode, PermissionPolicy};
use crate::worker::provider::{select_program_binary, AgentCliKind};
use crate::worker::{WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

#[derive(Debug, Clone)]
struct PendingWorktreeSpec {
    project_path: String,
    plan: git::WorkdirPlan,
    init_script: Option<String>,
}

#[derive(Debug, Clone)]
enum WorktreeReadyState {
    Pending,
    Preparing,
    Ready {
        workdir: String,
        branch_name: Option<String>,
        base_branch: Option<String>,
    },
    Failed(String),
    Cancelled,
}

struct WorktreeEntry {
    spec: Option<PendingWorktreeSpec>,
    preparing_task_id: Option<String>,
    preparing_run_id: Option<u64>,
    tx: watch::Sender<WorktreeReadyState>,
}

#[derive(Default)]
struct WorktreePrepRegistry {
    worktrees: HashMap<(usize, String), WorktreeEntry>,
    shared_owners: HashMap<(usize, String), String>,
}

fn worktree_registry() -> &'static Mutex<WorktreePrepRegistry> {
    static REGISTRY: OnceLock<Mutex<WorktreePrepRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(WorktreePrepRegistry::default()))
}

fn db_scope_key(db: &Arc<Database>) -> usize {
    Arc::as_ptr(db) as usize
}

fn register_planned_worktree(scope: usize, task_id: &str, spec: PendingWorktreeSpec) {
    let mut reg = worktree_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (tx, _rx) = watch::channel(WorktreeReadyState::Pending);
    reg.worktrees.insert(
        (scope, task_id.to_string()),
        WorktreeEntry {
            spec: Some(spec),
            preparing_task_id: None,
            preparing_run_id: None,
            tx,
        },
    );
}

fn register_shared_owner(scope: usize, task_id: &str, owner_task_id: &str) {
    let mut reg = worktree_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.shared_owners
        .insert((scope, task_id.to_string()), owner_task_id.to_string());
}

fn cleanup_task_worktree_tracking(scope: usize, task_id: &str) {
    let mut reg = worktree_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = reg.worktrees.remove(&(scope, task_id.to_string())) {
        let _ = entry.tx.send_replace(WorktreeReadyState::Cancelled);
    }
    reg.shared_owners.remove(&(scope, task_id.to_string()));
}

fn mark_worktree_state_if_run(
    scope: usize,
    owner_task_id: &str,
    launcher_task_id: &str,
    run_id: u64,
    next_state: WorktreeReadyState,
    clear_spec: bool,
) {
    let mut reg = worktree_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = reg.worktrees.get_mut(&(scope, owner_task_id.to_string())) {
        if entry.preparing_task_id.as_deref() == Some(launcher_task_id)
            && entry.preparing_run_id == Some(run_id)
        {
            entry.preparing_task_id = None;
            entry.preparing_run_id = None;
            if clear_spec {
                entry.spec = None;
            }
            let _ = entry.tx.send_replace(next_state);
        }
    }
}

fn try_reclaim_owner_spec_after_cancel(
    scope: usize,
    owner_task_id: &str,
    run_id: u64,
) -> Option<PendingWorktreeSpec> {
    let mut reg = worktree_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let entry = reg.worktrees.get_mut(&(scope, owner_task_id.to_string()))?;
    if matches!(&*entry.tx.borrow(), WorktreeReadyState::Preparing | WorktreeReadyState::Ready { .. }) {
        return None;
    }
    let spec = entry.spec.clone()?;
    entry.preparing_task_id = Some(owner_task_id.to_string());
    entry.preparing_run_id = Some(run_id);
    let _ = entry.tx.send_replace(WorktreeReadyState::Preparing);
    Some(spec)
}

enum WorkerWorkspacePrep {
    Immediate,
    MaterializeSelf {
        spec: PendingWorktreeSpec,
    },
    WaitWorktreeReady {
        owner_task_id: String,
        target_isolation_type: &'static str,
        ready_rx: watch::Receiver<WorktreeReadyState>,
    },
    MaterializeSharedOwner {
        owner_task_id: String,
        spec: PendingWorktreeSpec,
    },
    SharedOwnerFailed(String),
}

pub const MAX_TASK_TITLE_CHARS: usize = 120;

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
    /// Transient handoff prompt prefix injected only at CLI invocation time (Events != Prompts).
    pub transient_handoff_prefix: Option<String>,
}

/// Determines whether a read-only investigation task may seamlessly dispatch a NEW
/// **isolated Git Worktree** fix task without showing an interactive `request_task_elevation` card.
///
/// Security invariant (`AGENTS.md §1.4` & Plan §4):
/// - Returns `true` ONLY when `autonomy == AutonomyLevel::HandsFree`, user global
///   `permission_mode` is `Auto` or `Turbo`, `target_is_isolated_worktree == true`,
///   AND `user_requested_end_to_end == true`.
/// - In-place edits on the main working tree (`!target_is_isolated_worktree`) ALWAYS return `false`.
pub fn can_dispatch_isolated_worktree_fix_without_elevation(
    autonomy: AutonomyLevel,
    permission_mode: PermissionMode,
    target_is_isolated_worktree: bool,
    user_requested_end_to_end: bool,
) -> bool {
    autonomy == AutonomyLevel::HandsFree
        && matches!(permission_mode, PermissionMode::Auto | PermissionMode::Turbo)
        && target_is_isolated_worktree
        && user_requested_end_to_end
}

/// Collects real changed file paths and diff counts from an upstream task's workspace.
/// Read-only (`plan`) tasks never claim workspace edits (honoring `Task::tracks_code_diff()`).
fn collect_task_changed_files(task: &Task) -> (Vec<String>, i64, i64, i64) {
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
    match git::get_diff(workdir, task.base_branch.as_deref(), &task.isolation_type) {
        Ok(diff) if diff.is_git_repo => {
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

/// Checks whether a local branch `branch_name` exists in `repo_dir`.
fn local_git_branch_exists(repo_dir: &str, branch_name: &str) -> bool {
    let ref_name = format!("refs/heads/{}", branch_name.trim());
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(repo_dir)
        .args(["rev-parse", "--verify", &ref_name])
        .env("GIT_TERMINAL_PROMPT", "0");
    git::run_cmd_with_timeout(cmd, Duration::from_secs(10), "git rev-parse branch")
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Materializes a new isolated worktree branched cleanly from `upstream_branch` when the
/// upstream task's original worktree directory is gone but its git branch still exists.
fn create_worktree_from_upstream_branch(
    project_path: &str,
    project_name: &str,
    task_id: &str,
    task_title: &str,
    task_prompt: &str,
    upstream_branch: &str,
    worktrees_root: &Path,
) -> Result<(String, String)> {
    let plan = git::plan_workdir_with_prompt_in_root(
        project_path,
        project_name,
        task_id,
        task_title,
        Some(task_prompt),
        "worktree",
        1,
        worktrees_root,
    )?;
    let new_branch = plan
        .branch_name
        .clone()
        .unwrap_or_else(|| git::build_feature_branch_name(task_title, Some(task_prompt), task_id));
    let wt_path = Path::new(&plan.workdir);
    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(project_path)
        .args([
            "worktree",
            "add",
            "-b",
            &new_branch,
            &plan.workdir,
            upstream_branch,
        ])
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = git::run_cmd_with_timeout(cmd, Duration::from_secs(30), "git worktree add from upstream")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(
            "基于上游分支 {} 创建继承 Worktree 失败: {}",
            upstream_branch,
            stderr.trim()
        ));
    }
    Ok((plan.workdir, new_branch))
}

/// Normalizes a user-edited task title: collapses whitespace/newlines, rejects empty input,
/// and caps length at `MAX_TASK_TITLE_CHARS`.
pub fn normalize_task_title(raw: &str) -> Result<String> {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Err(anyhow!("任务标题不能为空"));
    }
    let capped: String = collapsed.chars().take(MAX_TASK_TITLE_CHARS).collect();
    Ok(capped)
}

impl Orchestrator {
    pub fn rename_task(&self, task_id: &str, title: &str) -> Result<Task> {
        let normalized = normalize_task_title(title)?;
        let existing = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if existing.title == normalized {
            return Ok(existing);
        }
        self.db.update_task_title(task_id, &normalized)?;
        let updated = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(updated)
    }

    pub fn update_task_mode(&self, task_id: &str, mode: &str) -> Result<Task> {
        let normalized = normalize_mode(mode);
        self.db.update_task_mode(task_id, normalized)?;
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(task)
    }

    pub fn update_task_model(&self, task_id: &str, model: &str) -> Result<Task> {
        self.db.update_task_model(task_id, model.trim())?;
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(task)
    }

    pub fn update_task_provider(&self, task_id: &str, provider: &str) -> Result<Task> {
        let prev = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if matches!(prev.status.as_str(), "running" | "queued") {
            return Err(anyhow!("任务正在运行中，请先停止后再切换工作 CLI 引擎"));
        }
        let next_prov = normalize_provider_id(provider);
        let prev_prov = normalize_provider_id(&prev.provider);
        if next_prov != prev_prov {
            self.db.update_task_provider(task_id, &next_prov, true, true)?;
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "provider_switch",
                None,
                Some(&next_prov),
                &format!("已切换工作 CLI 引擎：{} -> {}（下次续跑将自动交接上下文）", prev_prov, next_prov),
            ) {
                self.emit_event("task-event", ev);
            }
            self.emit_tasks_changed();
        }
        self.db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))
    }

    pub fn get_task_events(&self, task_id: &str) -> Result<Vec<TaskEvent>> {
        self.db.list_task_events(task_id, 500)
    }

    fn build_dag_from_db(&self) -> Result<TaskDag> {
        let mut dag = TaskDag::new();
        for (tid, dep_id) in self.db.get_all_task_dependencies()? {
            let _ = dag.add_dependency(tid, dep_id);
        }
        Ok(dag)
    }

    fn build_upstream_results(&self, upstream_ids: &[String]) -> Vec<UpstreamTaskResult> {
        let mut results = Vec::new();
        for dep_id in upstream_ids {
            if let Ok(Some(t)) = self.db.get_task(dep_id) {
                let (changed_files, diff_files_count, diff_additions, diff_deletions) =
                    collect_task_changed_files(&t);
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
        let _ = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let wf_run = workflow_run_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let wf_step = workflow_step_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        self.db.update_task_workflow_link(task_id, wf_run, wf_step)?;

        // Keep WorkflowStep.linked_task_id bidirectionally synchronized when step exists.
        if let (Some(run_id), Some(step_id)) = (wf_run, wf_step) {
            if let Ok(Some(run)) = self.db.get_workflow_run(run_id) {
                if let Some(mut step) = run.steps.into_iter().find(|s| s.id == step_id) {
                    if step.linked_task_id.as_deref() != Some(task_id) {
                        step.linked_task_id = Some(task_id.to_string());
                        step.updated_at = Utc::now().timestamp_millis();
                        let _ = self.db.update_workflow_step(&step);
                    }
                }
            }
        }

        let updated = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_task_updated(task_id);
        Ok(updated)
    }

    /// Checks whether promoting a read-only investigation task in `project_id` to a new
    /// isolated worktree can skip the interactive elevation card under the current control-plane policy.
    pub fn can_promote_task_to_worktree_without_elevation(
        &self,
        project_id: &str,
        target_is_isolated_worktree: bool,
        user_requested_end_to_end: bool,
    ) -> bool {
        let settings = self.db.load_settings().unwrap_or_default();
        let autonomy = self
            .db
            .get_project(project_id)
            .ok()
            .flatten()
            .and_then(|p| p.autonomy_override)
            .unwrap_or(settings.default_autonomy_level);
        let perm_mode = PermissionMode::parse(&settings.default_worker_mode);
        can_dispatch_isolated_worktree_fix_without_elevation(
            autonomy,
            perm_mode,
            target_is_isolated_worktree,
            user_requested_end_to_end,
        )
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
        let workflow_step_id = options
            .workflow_step_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let project = self
            .db
            .resolve_project_or_workspace(&input.project_id)?
            .ok_or_else(|| anyhow!("找不到项目: {}", input.project_id))?;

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
        let req_iso = resolve_effective_isolation(&mode, input.isolation.as_deref());

        let resolved_attachments = self.db.get_attachments_by_ids(
            &input
                .attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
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
        let mut effective_init_script: Option<&str> = project.init_script.as_deref();
        let mut guardrail_warning: Option<String> = None;
        if let Some(script) = effective_init_script
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let decision = self.evaluate_command_guardrail(
                Some(&task_id),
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

        // 2. Validate DAG dependencies (cycle detection & upstream existence)
        let mut depends_on: Vec<String> = Vec::new();
        for raw_dep in input.depends_on {
            let dep = raw_dep.trim().to_string();
            if !dep.is_empty() && !depends_on.contains(&dep) {
                depends_on.push(dep);
            }
        }

        let mut pending_deps_count = 0usize;
        let mut immediate_handoff = String::new();
        if !depends_on.is_empty() {
            let mut dag = self.build_dag_from_db()?;
            for dep_id in &depends_on {
                let upstream = self
                    .db
                    .get_task(dep_id)?
                    .ok_or_else(|| anyhow!("前置依赖任务不存在: {}", dep_id))?;
                dag.add_dependency(&task_id, dep_id)?;
                if upstream.status != "done" {
                    pending_deps_count += 1;
                }
            }
            if pending_deps_count == 0 {
                let upstreams = self.build_upstream_results(&depends_on);
                immediate_handoff = dag::build_handoff_context(&upstreams);
            }
        }

        // 3. Persist task in initial `queued` state + dependencies + launch spec BEFORE
        //    entering TaskScheduler to eliminate any enqueue/promotion race condition.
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
        // Note: `count_running_tasks_for_project` counts both `running` and `queued` tasks.
        let (mut task, needs_async_worktree) = {
            let git_lock = self.project_git_lock(&project.id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            let (
                isolation_type,
                workdir,
                branch_name,
                base_branch,
                pending_spec,
                shared_owner_id,
            ) = if let Some(ref share_tid) = input
                .share_workdir_from_task_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let owner = self
                    .db
                    .get_task(share_tid)?
                    .ok_or_else(|| anyhow!("共享工作目录的目标任务不存在: {}", share_tid))?;
                (
                    "shared".to_string(),
                    owner.workdir,
                    owner.branch_name,
                    owner.base_branch,
                    None,
                    Some((*share_tid).to_string()),
                )
            } else if let Some(ref inherit_tid) = inherit_workdir_from {
                let upstream = self
                    .db
                    .get_task(inherit_tid)?
                    .ok_or_else(|| anyhow!("继承工作区的上游任务不存在: {}", inherit_tid))?;
                let upstream_has_worktree =
                    matches!(upstream.isolation_type.as_str(), "worktree" | "shared");
                let upstream_dir_exists =
                    !upstream.workdir.trim().is_empty() && Path::new(&upstream.workdir).exists();
                let upstream_pending_wt = matches!(
                    upstream.status.as_str(),
                    "queued" | "running" | "standby" | "waiting_input"
                );
                if upstream_has_worktree && (upstream_dir_exists || upstream_pending_wt) {
                    // Seamlessly reuse upstream's live/pending worktree so committed & uncommitted
                    // changes flow directly into the next pipeline stage with zero code loss.
                    let owner_id = self
                        .find_shared_workdir_owner_id(&upstream)
                        .unwrap_or_else(|| upstream.id.clone());
                    (
                        "shared".to_string(),
                        upstream.workdir,
                        upstream.branch_name,
                        upstream.base_branch,
                        None,
                        Some(owner_id),
                    )
                } else if let Some(ref up_branch) = upstream
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .filter(|b| !project.is_builtin_workspace() && local_git_branch_exists(&project.path, b))
                {
                    // Upstream worktree directory was cleaned up, but its branch still exists:
                    // create a fresh isolated worktree branched cleanly from upstream's branch.
                    let (wt_dir, new_branch) = create_worktree_from_upstream_branch(
                        &project.path,
                        &project.name,
                        &task_id,
                        &input.title,
                        &input.prompt,
                        up_branch,
                        self.worktrees_root(),
                    )?;
                    let base = upstream
                        .base_branch
                        .clone()
                        .or_else(|| Some(up_branch.clone()));
                    (
                        "worktree".to_string(),
                        wt_dir,
                        Some(new_branch),
                        base,
                        None,
                        None,
                    )
                } else {
                    // Upstream ran in `direct` mode (e.g. read-only research): plan a normal
                    // workspace for the downstream task while preserving `inherit_workdir_from` lineage.
                    let running_count = self.db.count_running_tasks_for_project(&project.id)?;
                    let plan = git::plan_workdir_with_prompt_in_root(
                        &project.path,
                        &project.name,
                        &task_id,
                        &input.title,
                        Some(&input.prompt),
                        req_iso,
                        running_count,
                        self.worktrees_root(),
                    )?;
                    let pending = if plan.needs_materialization {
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
                    (
                        plan.isolation_type,
                        plan.workdir,
                        plan.branch_name,
                        plan.base_branch,
                        pending,
                        None,
                    )
                }
            } else if project.is_builtin_workspace() {
                let subdir_name = git::build_workspace_subdir_name(&task_id, &input.title);
                let subdir = Path::new(&project.path).join(subdir_name);
                std::fs::create_dir_all(&subdir)?;
                let workdir_str = subdir.to_string_lossy().to_string();
                (
                    "direct".to_string(),
                    workdir_str,
                    None,
                    None,
                    None,
                    None,
                )
            } else {
                let running_count = self.db.count_running_tasks_for_project(&project.id)?;
                let plan = git::plan_workdir_with_prompt_in_root(
                    &project.path,
                    &project.name,
                    &task_id,
                    &input.title,
                    Some(&input.prompt),
                    req_iso,
                    running_count,
                    self.worktrees_root(),
                )?;
                let pending = if plan.needs_materialization {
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
                (
                    plan.isolation_type,
                    plan.workdir,
                    plan.branch_name,
                    plan.base_branch,
                    pending,
                    None,
                )
            };

            let now = Utc::now().timestamp_millis();
            let initial_status = if input.start_immediately {
                "queued"
            } else {
                "standby"
            };
            let task = Task {
                id: task_id.clone(),
                project_id: project.id.clone(),
                project_name: project.name.clone(),
                title: input.title.trim().to_string(),
                prompt: input.prompt.trim().to_string(),
                status: initial_status.to_string(),
                mode: mode.clone(),
                model,
                provider: provider.clone(),
                isolation_type,
                workdir,
                branch_name,
                base_branch,
                pr_url: None,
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
                inherit_workdir_from: inherit_workdir_from.clone(),
                workflow_run_id: workflow_run_id.clone(),
                workflow_step_id: workflow_step_id.clone(),
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };

            self.db.insert_task(&task)?;

            let scope = db_scope_key(&self.db);
            let has_pending_wt = pending_spec.is_some();
            if let Some(spec) = pending_spec {
                register_planned_worktree(scope, &task.id, spec);
            }
            if let Some(owner_id) = shared_owner_id {
                register_shared_owner(scope, &task.id, &owner_id);
            }

            if !depends_on.is_empty() {
                if let Err(e) = self.db.add_task_dependencies(&task.id, &depends_on) {
                    logging::warn("dag", &format!("持久化任务依赖关系失败: {}", e));
                }
            }
            if let (Some(ref wf_run_id), Some(ref wf_step_id)) = (&workflow_run_id, &workflow_step_id)
            {
                if let Ok(Some(run)) = self.db.get_workflow_run(wf_run_id) {
                    if let Some(mut step) = run.steps.into_iter().find(|s| s.id == *wf_step_id) {
                        step.linked_task_id = Some(task.id.clone());
                        step.updated_at = Utc::now().timestamp_millis();
                        let _ = self.db.update_workflow_step(&step);
                    }
                }
            }
            (task, has_pending_wt)
        };

        let dep_note = if depends_on.is_empty() {
            String::new()
        } else {
            format!("\n前置依赖：{}", depends_on.join(", "))
        };
        let _ = self.db.append_task_event_with_attachments(
            &task.id,
            "dispatch",
            None,
            Some("user_input"),
            &format!(
                "派发任务到 {} [{} | {}]{}\n指令：{}",
                task.workdir, task.isolation_type, task.mode, dep_note, task.prompt
            ),
            &resolved_attachments,
        );
        if let Some(warn_msg) = guardrail_warning {
            let _ = self.db.append_task_event(
                &task.id,
                "waiting_input",
                None,
                Some("guardrail"),
                &warn_msg,
            );
        }

        let mut effective_prompt = if project.default_instructions.trim().is_empty() {
            task.prompt.clone()
        } else {
            format!(
                "{}\n\n[项目默认规范与约束]\n{}",
                task.prompt,
                project.default_instructions.trim()
            )
        };
        if !immediate_handoff.is_empty() {
            // Preserve leading native slash command (e.g. `/swarm`, `/batch`) at position 0
            if effective_prompt.trim_start().starts_with('/') {
                effective_prompt = format!("{}\n\n{}", effective_prompt, immediate_handoff);
            } else {
                effective_prompt = format!("{}\n\n{}", immediate_handoff, effective_prompt);
            }
        }
        if let Some(handoff_prefix) = transient_handoff_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if effective_prompt.trim_start().starts_with('/') {
                effective_prompt = format!("{}\n\n{}", effective_prompt, handoff_prefix);
            } else {
                effective_prompt = format!("{}\n\n{}", handoff_prefix, effective_prompt);
            }
        }
        if let Some(ref tid) = task.team_id {
            let preamble = self.build_team_member_preamble(tid, &task.id, &task.member_name);
            if !preamble.is_empty() {
                if effective_prompt.trim_start().starts_with('/') {
                    effective_prompt = format!("{}\n\n{}", effective_prompt, preamble);
                } else {
                    effective_prompt = format!("{}\n\n{}", preamble, effective_prompt);
                }
            }
        }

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
        if pending_deps_count == 0 {
            match self
                .scheduler
                .enqueue(&task.id, &project.id, TaskPriority::Normal)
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
                            &["queued"],
                            "running",
                            Some(&step),
                            None,
                            None,
                            None,
                        )
                        .unwrap_or(false);
                    if !transitioned {
                        let _ = self.scheduler.cancel(&task.id);
                        if let Ok(Some(cur)) = self.db.get_task(&task.id) {
                            task = cur;
                        }
                        self.emit_tasks_changed();
                        return Ok(task);
                    }
                    task.status = "running".to_string();
                    task.latest_step_text = step;
                    self.emit_tasks_changed();

                    if let Some(spec) = spec {
                        if let Err(e) = self.spawn_worker_run(
                            &task,
                            spec.prompt,
                            spec.force_skip_permissions,
                            spec.attachment_paths,
                            spec.native_team,
                        ) {
                            self.rollback_failed_worker_launch(&task, "启动子 Agent 失败", &e);
                            return Err(e);
                        }
                    } else {
                        let e = anyhow!("任务启动配置丢失，已中止调度");
                        self.rollback_failed_worker_launch(&task, "启动子 Agent 失败", &e);
                        return Err(e);
                    }
                }
                ScheduleDecision::Queued { position } => {
                    let step = format!("并发槽位已满，排队等待中（第 {} 位）...", position);
                    if self
                        .db
                        .update_task_status_if(
                            &task.id,
                            &["queued"],
                            "queued",
                            Some(&step),
                            None,
                            None,
                            None,
                        )
                        .unwrap_or(false)
                    {
                        task.latest_step_text = step;
                    } else if let Ok(Some(cur)) = self.db.get_task(&task.id) {
                        task = cur;
                    }
                    self.emit_tasks_changed();
                }
            }
        } else {
            self.emit_tasks_changed();
        }

        Ok(task)
    }

    fn rollback_failed_worker_launch(&self, task: &Task, step_text: &str, err: &anyhow::Error) {
        let err_msg = err.to_string();
        self.detach_and_stop_task_worker(&task.id);
        let _ = self.db.update_task_status_if(
            &task.id,
            &["running", "queued"],
            "error",
            Some(step_text),
            None,
            Some(&err_msg),
            None,
        );
        let _ = self
            .db
            .append_task_event(&task.id, "error", None, None, &err_msg);
        self.on_task_terminal_state(Some(task), &task.id, "error", None, true);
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
                    &["queued"],
                    "running",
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
    ) {
        let now = Utc::now().timestamp_millis();
        let started_at = self
            .task_started_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        // 1. Record telemetry run
        if record_telemetry {
            if let Some(task) = task_opt {
                let duration_ms = started_at
                    .map(|s| (now - s).max(0))
                    .unwrap_or_else(|| (now - task.created_at).max(0));
                let run = TelemetryRun {
                    id: Uuid::new_v4().to_string(),
                    task_id: Some(task.id.clone()),
                    project_id: Some(task.project_id.clone()),
                    provider: task.provider.clone(),
                    model: task.model.clone(),
                    status: terminal_status.to_string(),
                    input_tokens: 0,
                    output_tokens: 0,
                    total_tokens: total_tokens.unwrap_or(task.total_tokens),
                    duration_ms,
                    created_at: now,
                };
                if let Err(e) = self.db.record_telemetry_run(&run) {
                    logging::warn("telemetry", &format!("记录遥测运行失败: {}", e));
                }
            }
        }

        // 2. Check DAG downstream unblocking (when done) or failure notification
        if terminal_status == "done" {
            self.promote_ready_dag_dependents(task_id);
        } else if terminal_status == "error" || terminal_status == "stopped" {
            self.mark_blocked_dag_dependents();
        }

        // 3. Release concurrency slot & automatically promote queued tasks
        let promoted = self.scheduler.mark_finished(task_id);
        for next_task in promoted {
            self.launch_promoted_task(&next_task.task_id);
        }

        // 4. Notify report batch tracker in case a stashed sibling batch can now flush
        self.notify_callback_batches_changed();
    }

    fn promote_ready_dag_dependents(&self, completed_task_id: &str) {
        let Ok(dag) = self.build_dag_from_db() else {
            return;
        };
        let direct_dependents = dag.dependents_of(completed_task_id);
        if direct_dependents.is_empty() {
            return;
        }
        let Ok(status_map) = self.db.list_task_status_map() else {
            return;
        };
        let ready_set: HashSet<String> = dag.ready_tasks(&status_map).into_iter().collect();

        for downstream_id in direct_dependents {
            if !ready_set.contains(&downstream_id) {
                continue;
            }
            let Some(downstream_task) = self.db.get_task(&downstream_id).ok().flatten() else {
                continue;
            };
            if downstream_task.status != "queued" {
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
                    self.launch_promoted_task(&downstream_id);
                }
                ScheduleDecision::Queued { position } => {
                    let step = format!("前置依赖已完成，排队等待槽位（第 {} 位）...", position);
                    let _ = self.db.update_task_status_if(
                        &downstream_id,
                        &["queued"],
                        "queued",
                        Some(&step),
                        None,
                        None,
                        None,
                    );
                    self.emit_task_updated(&downstream_id);
                }
            }
        }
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
            let note = format!(
                "前置依赖任务异常阻塞（{}），修复/重跑前置任务后可继续",
                failed_ids
                    .iter()
                    .map(|id| id.chars().take(8).collect::<String>())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let _ = self.db.update_task_status_if(
                &downstream_id,
                &["queued"],
                "queued",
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
    fn schedule_and_launch_task_run(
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
                    "running",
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
                    "queued",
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

    pub fn send_to_task(
        &self,
        task_id: &str,
        message: String,
        override_mode: Option<String>,
        override_model: Option<String>,
        override_provider: Option<String>,
        force_skip_permissions: bool,
        attachment_ids: Vec<String>,
    ) -> Result<Task> {
        let prev_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev_task.status == "archived" {
            return Err(anyhow!("归档任务已封存，请先取消归档后再继续发送指令"));
        }

        let resolved_attachments = self.db.get_attachments_by_ids(
            &attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        // Handle provider switching (handoff across CLIs: agy <-> codex <-> claude)
        let mut provider_switched = false;
        let prev_prov = normalize_provider_id(&prev_task.provider);
        if let Some(raw_prov) = override_provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let next_prov = normalize_provider_id(raw_prov);
            if next_prov != prev_prov {
                provider_switched = true;
                let clear_model = override_model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none();
                self.db
                    .update_task_provider(task_id, &next_prov, true, clear_model)?;
                if let Ok(ev) = self.db.append_task_event(
                    task_id,
                    "provider_switch",
                    None,
                    Some(&next_prov),
                    &format!("切换工作 CLI 引擎：{} -> {}", prev_prov, next_prov),
                ) {
                    self.emit_event("task-event", ev);
                }
            }
        }

        // Persist updated mode into SQLite BEFORE spawning!
        if let Some(m) = override_mode {
            let normalized = normalize_mode(&m);
            if normalized != prev_task.mode {
                self.db.update_task_mode(task_id, normalized)?;
                if let Ok(ev) = self.db.append_task_event(
                    task_id,
                    "mode_upgrade",
                    None,
                    Some(normalized),
                    &format!("权限模式已切换：{} → {}", prev_task.mode, normalized),
                ) {
                    self.emit_event("task-event", ev);
                }
            }
        } else if force_skip_permissions {
            // Approving permissions upgrades the task to turbo cleanly so it won't stall again
            self.db.update_task_mode(task_id, "turbo")?;
        }

        if let Some(mdl) = override_model {
            self.db.update_task_model(task_id, mdl.trim())?;
        }

        let base_msg = if message.trim().is_empty() && !resolved_attachments.is_empty() {
            "请查看我新附带的图片并结合上下文继续处理。".to_string()
        } else {
            message
        };

        // When handing off to a different CLI OR resuming a task with no saved CLI session
        // (e.g. crashed/restarted mid-handshake or cold standby start), rebuild compact mission
        // + team preamble context so the worker never loses its role or original prompt.
        let cold_restart = prev_task.agy_conversation_id.is_none();
        let needs_handoff_context = provider_switched || cold_restart;
        let mut worker_prompt = if needs_handoff_context {
            let prior = prev_task
                .final_summary
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&prev_task.latest_step_text);
            let prior_short: String = prior.chars().take(1200).collect();
            let orig_prompt_short: String = prev_task.prompt.chars().take(1600).collect();
            format!(
                "<CLI_HANDOFF_CONTEXT>\n任务标题：{}\n原始目标：{}\n上一阶段进度/结论：{}\n</CLI_HANDOFF_CONTEXT>\n\n{}",
                prev_task.title, orig_prompt_short, prior_short, base_msg
            )
        } else {
            base_msg.clone()
        };
        if cold_restart {
            if let Some(ref tid) = prev_task.team_id {
                let preamble =
                    self.build_team_member_preamble(tid, &prev_task.id, &prev_task.member_name);
                if !preamble.is_empty() {
                    worker_prompt = format!("{}\n\n{}", preamble, worker_prompt);
                }
            }
        }

        // Keep team state machine synchronized when resuming/messaging any member of a paused/completed team
        // (guarded by team_lock + CAS so concurrent `disband_team` can never be flipped back to `active`).
        if let Some(ref tid) = prev_task.team_id {
            let reactivated = {
                let t_lock = self.team_lock(tid);
                let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(Some(team)) = self.db.get_team(tid) {
                    if team.status == "paused" || team.status == "completed" {
                        self.db
                            .update_team_status_if(tid, &team.status, "active")
                            .unwrap_or(false)
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if reactivated {
                self.emit_teams_changed();
            }
        }

        if let Ok(ev) = self.db.append_task_event_with_attachments(
            task_id,
            "followup",
            None,
            Some("user_input"),
            &format!("追问/批复：{}", base_msg),
            &resolved_attachments,
        ) {
            self.emit_event("task-event", ev);
        }

        let att_paths: Vec<String> = resolved_attachments
            .iter()
            .map(|a| a.storage_path.clone())
            .collect();
        self.schedule_and_launch_task_run(
            task_id,
            "收到新指令，继续执行中...",
            "追问启动子 Agent 失败",
            QueuedLaunchSpec {
                prompt: worker_prompt,
                force_skip_permissions,
                attachment_paths: att_paths,
                native_team: false,
            },
        )
    }

    /// Control-plane action: promotes an existing task (typically read-only `plan`) into a new
    /// isolated Git Worktree task in writable mode, carrying forward the source task's full
    /// investigation conclusion as transient handoff context (keeping DB events clean).
    pub fn promote_task_to_worktree(
        &self,
        source_task_id: &str,
        instruction: Option<String>,
        override_mode: Option<String>,
        attachment_ids: Vec<String>,
    ) -> Result<Task> {
        let source_task = self
            .db
            .get_task(source_task_id)?
            .ok_or_else(|| anyhow!("找不到源任务: {}", source_task_id))?;
        if source_task.status == "archived" {
            return Err(anyhow!("归档任务已封存，请先取消归档后再转独立 Worktree 执行"));
        }

        let settings = self.db.load_settings().unwrap_or_default();
        let locale = i18n::normalize_locale(&settings.language);
        let target_mode = PermissionPolicy::resolve_writable_upgrade_mode(
            override_mode.as_deref(),
            &settings.default_worker_mode,
        );

        let clean_instruction = instruction
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| match locale {
                i18n::Locale::EnUs => {
                    "Implement the fix based on the investigation findings in this isolated Worktree branch and run verification."
                        .to_string()
                }
                i18n::Locale::ZhCn => {
                    "请基于上述只读排查结论，在独立 Worktree 分支中完成代码修复并运行验证。"
                        .to_string()
                }
            });

        // Resolve the fullest available investigation conclusion (self-healing historical truncated tasks)
        let conclusion = self.resolve_best_task_conclusion(&source_task);
        let handoff_context = build_investigation_handoff_context(&source_task, &conclusion);

        let new_title = build_worktree_fix_title(&source_task.title, locale);
        let model = (!source_task.model.trim().is_empty()).then(|| source_task.model.clone());

        self.cancel_task_approvals(source_task_id);

        let created = self.dispatch_task_with_options(
            DispatchTaskInput {
                project_id: source_task.project_id.clone(),
                title: new_title,
                prompt: clean_instruction,
                isolation: Some("worktree".to_string()),
                mode: Some(target_mode.as_str().to_string()),
                model,
                provider: Some(source_task.provider.clone()),
                attachment_ids,
                depends_on: vec![],
                allow_mode_escalation: true,
                native_team: false,
                team_id: None,
                member_name: None,
                share_workdir_from_task_id: None,
                extra_dirs: vec![],
                start_immediately: true,
            },
            TaskDispatchOptions {
                inherit_workdir_from: Some(source_task.id.clone()),
                workflow_run_id: source_task.workflow_run_id.clone(),
                workflow_step_id: source_task.workflow_step_id.clone(),
                transient_handoff_prefix: Some(handoff_context),
            },
        )?;

        if let Ok(ev) = self.db.append_task_event(
            source_task_id,
            "mode_upgrade",
            None,
            Some("worktree"),
            &format!(
                "已转独立 Worktree 执行 → 《{}》（权限：{}）",
                created.title, created.mode
            ),
        ) {
            self.emit_event("task-event", ev);
        }

        Ok(created)
    }

    pub fn list_queued_task_followups(&self, task_id: &str) -> Vec<crate::models::QueuedTaskFollowup> {
        self.queued_followups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task_id)
            .cloned()
            .unwrap_or_default()
    }

    fn emit_task_queued_followups(
        &self,
        task_id: &str,
        items: Vec<crate::models::QueuedTaskFollowup>,
    ) {
        self.emit_event(
            "task-queued-followups",
            crate::models::TaskQueuedFollowupsEvent {
                task_id: task_id.to_string(),
                items,
            },
        );
    }

    fn clear_queued_task_followups(&self, task_id: &str) {
        let removed = self
            .queued_followups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        if removed.is_some() {
            self.emit_task_queued_followups(task_id, Vec::new());
        }
    }

    /// Queues a follow-up instruction for a running/queued task without interrupting its
    /// active execution turn. If the task has already settled into an idle state (`done`,
    /// `stopped`, `error`, `waiting_input`, `standby`), dispatches immediately via `send_to_task`
    /// so the user's message is never stranded in a queue.
    pub fn queue_task_followup(
        &self,
        task_id: &str,
        message: String,
        attachment_ids: Vec<String>,
    ) -> Result<Vec<crate::models::QueuedTaskFollowup>> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.status == "archived" {
            return Err(anyhow!("归档任务已封存，请先取消归档后再继续发送指令"));
        }
        let trimmed_msg = message.trim().to_string();
        let capped_attachments: Vec<String> = attachment_ids
            .into_iter()
            .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
            .collect();
        if trimmed_msg.is_empty() && capped_attachments.is_empty() {
            return Err(anyhow!("追问内容不能为空"));
        }

        if task.status != "running" && task.status != "queued" {
            let _ = self.send_to_task(
                task_id,
                trimmed_msg,
                None,
                None,
                None,
                false,
                capped_attachments,
            )?;
            return Ok(self.list_queued_task_followups(task_id));
        }

        let item = crate::models::QueuedTaskFollowup {
            id: Uuid::new_v4().to_string(),
            task_id: task_id.to_string(),
            message: trimmed_msg,
            attachment_ids: capped_attachments,
            created_at: Utc::now().timestamp_millis(),
        };
        let snapshot = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = map.entry(task_id.to_string()).or_default();
            entry.push(item);
            entry.clone()
        };
        self.emit_task_queued_followups(task_id, snapshot.clone());
        Ok(snapshot)
    }

    /// Removes a single queued follow-up item before it executes.
    pub fn cancel_queued_task_followup(
        &self,
        task_id: &str,
        followup_id: &str,
    ) -> Vec<crate::models::QueuedTaskFollowup> {
        let snapshot = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(items) = map.get_mut(task_id) {
                items.retain(|it| it.id != followup_id);
                if items.is_empty() {
                    map.remove(task_id);
                    Vec::new()
                } else {
                    items.clone()
                }
            } else {
                Vec::new()
            }
        };
        self.emit_task_queued_followups(task_id, snapshot.clone());
        snapshot
    }

    fn merge_queued_items(
        items: Vec<crate::models::QueuedTaskFollowup>,
    ) -> (String, Vec<String>) {
        let mut msg_parts: Vec<String> = Vec::new();
        let mut att_ids: Vec<String> = Vec::new();
        for item in items {
            let trimmed = item.message.trim();
            if !trimmed.is_empty() {
                msg_parts.push(trimmed.to_string());
            }
            for att in item.attachment_ids {
                if !att_ids.contains(&att) && att_ids.len() < attachments::MAX_ATTACHMENTS_PER_MESSAGE
                {
                    att_ids.push(att);
                }
            }
        }
        (msg_parts.join("\n\n"), att_ids)
    }

    /// Immediately interrupts the task's current run (if active) and dispatches the
    /// selected queued follow-up (or all queued follow-ups when `followup_id` is `None`).
    pub fn send_queued_task_followup_now(
        &self,
        task_id: &str,
        followup_id: Option<&str>,
    ) -> Result<Task> {
        let (to_send, remaining) = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match followup_id {
                Some(target_id) => {
                    let mut picked = Vec::new();
                    let rem = if let Some(items) = map.get_mut(task_id) {
                        if let Some(pos) = items.iter().position(|it| it.id == target_id) {
                            picked.push(items.remove(pos));
                        }
                        if items.is_empty() {
                            map.remove(task_id);
                            Vec::new()
                        } else {
                            items.clone()
                        }
                    } else {
                        Vec::new()
                    };
                    (picked, rem)
                }
                None => {
                    let drained = map.remove(task_id).unwrap_or_default();
                    (drained, Vec::new())
                }
            }
        };

        self.emit_task_queued_followups(task_id, remaining);
        if to_send.is_empty() {
            return Err(anyhow!("未找到可立即发送的待发追问指令"));
        }
        let (merged_message, merged_attachments) = Self::merge_queued_items(to_send);
        self.send_to_task(
            task_id,
            merged_message,
            None,
            None,
            None,
            false,
            merged_attachments,
        )
    }

    /// Atomically drains any queued follow-ups for `task_id` upon turn completion and
    /// launches the next turn seamlessly in the same CLI session.
    /// Returns `true` when a follow-up turn was launched (so the caller skips intermediate
    /// completion notifications/callbacks).
    pub(crate) fn drain_queued_followups_if_any(&self, task_id: &str) -> bool {
        let drained = {
            let mut map = self
                .queued_followups
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(task_id).unwrap_or_default()
        };
        if drained.is_empty() {
            return false;
        }
        self.emit_task_queued_followups(task_id, Vec::new());
        let (merged_message, merged_attachments) = Self::merge_queued_items(drained);
        match self.send_to_task(
            task_id,
            merged_message,
            None,
            None,
            None,
            false,
            merged_attachments,
        ) {
            Ok(_) => {
                logging::info(
                    "task-queue",
                    &format!("任务 {} 本轮完成后已自动续跑排队追问", task_id),
                );
                true
            }
            Err(e) => {
                logging::warn(
                    "task-queue",
                    &format!("任务 {} 自动续跑排队追问失败: {}", task_id, e),
                );
                false
            }
        }
    }

    /// Orchestration-plane request: asks the user via an interactive confirmation card
    /// (`ApprovalBanner`) to explicitly approve upgrading a read-only `plan` task to writable
    /// (either in-place or in a new isolated Worktree).
    ///
    /// Security invariant (AGENTS.md §1.4): NEVER mutates `task.mode` or starts a write run
    /// until the user clicks an approval button on the UI Control Plane.
    pub fn request_task_elevation(
        &self,
        task_id: &str,
        message: String,
        attachment_ids: Vec<String>,
    ) -> Result<PendingApproval> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.status == "archived" {
            return Err(anyhow!("归档任务已封存，请先取消归档后再操作"));
        }
        if PermissionMode::parse(&task.mode) != PermissionMode::Plan {
            return Err(anyhow!(
                "任务《{}》当前已是可写模式（{}），无需提权，请直接向该任务发送指令。",
                task.title,
                task.mode
            ));
        }
        let clean_message = message.trim().to_string();
        if clean_message.is_empty() {
            return Err(anyhow!("缺少要执行的修复指令 message"));
        }

        let settings = self.db.load_settings().unwrap_or_default();
        let locale = i18n::normalize_locale(&settings.language);
        let target_mode =
            PermissionPolicy::resolve_writable_upgrade_mode(None, &settings.default_worker_mode);

        let title = match locale {
            i18n::Locale::EnUs => format!(
                "Upgrade read-only task to writable ({})",
                target_mode.as_str()
            ),
            i18n::Locale::ZhCn => format!(
                "请求将只读任务升级为可写（{}）",
                target_mode.as_str()
            ),
        };

        let (pending, replaced) = self.approvals.register_elevation(
            task.id.clone(),
            task.project_name.clone(),
            task.title.clone(),
            task.provider.clone(),
            title,
            ElevationRequest {
                task_id: task.id.clone(),
                target_mode: target_mode.as_str().to_string(),
                instruction: clean_message,
                attachment_ids: attachment_ids
                    .into_iter()
                    .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                    .collect(),
            },
        );

        for old in replaced {
            self.emit_event(
                "approval-resolved",
                serde_json::json!({
                    "approvalId": old.approval_id,
                    "taskId": old.task_id,
                    "allowed": false,
                    "allowTask": false,
                }),
            );
        }
        self.emit_event("approval-requested", &pending);
        let (notif_title, notif_body) = match locale {
            i18n::Locale::EnUs => (
                format!("Confirm Write Upgrade · {}", task.project_name),
                format!("\"{}\" requests upgrade from Plan to {}", task.title, target_mode.as_str()),
            ),
            i18n::Locale::ZhCn => (
                format!("需要确认提权 · {}", task.project_name),
                format!("《{}》请求由 Plan 只读升级为 {}", task.title, target_mode.as_str()),
            ),
        };
        self.send_native_notification(&notif_title, &notif_body);

        Ok(pending)
    }

    fn resolve_best_task_conclusion(&self, task: &Task) -> String {
        if let Ok(events) = self.db.list_task_events(&task.id, 60) {
            for ev in events.iter().rev() {
                if (ev.event_type == "done" || ev.step_type.as_deref() == Some("agent_response"))
                    && !ev.content.trim().is_empty()
                {
                    return ev.content.trim().to_string();
                }
            }
        }
        if let Some(summary) = task
            .final_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return summary.to_string();
        }
        task.latest_step_text.trim().to_string()
    }

    /// Wakes a team member to process unread board messages:
    /// - Persists a clean `team_handoff` domain event (pure Markdown, zero XML prompt wrappers)
    /// - Dynamically passes `<TEAM_BOARD_UPDATE>` only transiently to the worker CLI process.
    pub fn wake_task_for_team_handoff(
        &self,
        task_id: &str,
        clean_board_markdown: String,
        cli_prompt_with_xml: String,
    ) -> Result<Task> {
        let prev = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev.status == "archived" {
            return Err(anyhow!("归档成员任务已封存，无法唤醒交接"));
        }

        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        if let Ok(ev) = self.db.append_task_event(
            task_id,
            "team_handoff",
            None,
            Some("team_board"),
            &clean_board_markdown,
        ) {
            self.emit_event("task-event", ev);
        }

        self.schedule_and_launch_task_run(
            task_id,
            "收到小队交接，继续执行中...",
            "小队交接唤醒失败",
            QueuedLaunchSpec {
                prompt: cli_prompt_with_xml,
                force_skip_permissions: false,
                attachment_paths: vec![],
                native_team: false,
            },
        )
    }

    /// Backend-owned task resume / cross-engine handoff (stays within the same `Task`).
    ///
    /// - Persists a clean `engine_handoff` (when switching engines) or `followup` domain event
    ///   without polluting `task_events` with LLM XML wrappers.
    /// - Dynamically builds `<RESUME_HANDOFF_CONTEXT>` (original prompt + prior summary/error +
    ///   current worktree diff summary) transiently only when invoking the CLI process.
    pub fn resume_task(
        &self,
        task_id: &str,
        message: Option<String>,
        override_provider: Option<String>,
        override_model: Option<String>,
    ) -> Result<Task> {
        let prev_task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if prev_task.status == "archived" {
            return Err(anyhow!("归档任务已封存，请先取消归档后再续跑"));
        }

        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        let prev_prov = normalize_provider_id(&prev_task.provider);
        let mut target_prov = prev_prov.clone();
        let mut provider_switched = false;

        if let Some(raw_prov) = override_provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let next_prov = normalize_provider_id(raw_prov);
            if next_prov != prev_prov {
                provider_switched = true;
                target_prov = next_prov.clone();
                let clear_model = override_model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none();
                self.db
                    .update_task_provider(task_id, &next_prov, true, clear_model)?;
            }
        }

        if let Some(mdl) = override_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.db.update_task_model(task_id, mdl)?;
        }

        let user_note = message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let default_instruction = if provider_switched {
            format!(
                "已由 {} 切换至 {} 接力续跑，请结合已有进展与工作区改动继续完成任务。",
                prev_prov, target_prov
            )
        } else {
            "请从上次中断处继续完成任务。".to_string()
        };

        // 1. Persist clean domain event (Events != Prompts)
        if provider_switched {
            let clean_event = match &user_note {
                Some(note) => format!(
                    "换引擎续跑（{} → {}）：{}",
                    prev_prov, target_prov, note
                ),
                None => format!("换引擎续跑（{} → {}）", prev_prov, target_prov),
            };
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "engine_handoff",
                None,
                Some(&format!("{}->{}", prev_prov, target_prov)),
                &clean_event,
            ) {
                self.emit_event("task-event", ev);
            }
        } else {
            let clean_event = user_note
                .clone()
                .unwrap_or_else(|| "从中断处继续执行".to_string());
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "followup",
                None,
                Some("user_input"),
                &format!("续跑：{}", clean_event),
            ) {
                self.emit_event("task-event", ev);
            }
        }

        // 2. Dynamically assemble transient CLI handoff prompt (never persisted to task_events)
        let needs_handoff_context = provider_switched
            || prev_task.agy_conversation_id.is_none()
            || prev_task.status == "error";

        let cli_prompt = if needs_handoff_context {
            let mut ctx_parts = vec![
                format!("任务标题：{}", prev_task.title),
                format!(
                    "原始目标：{}",
                    prev_task.prompt.chars().take(800).collect::<String>()
                ),
            ];
            if let Some(summary) = prev_task
                .final_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                ctx_parts.push(format!(
                    "上一阶段结论：{}",
                    summary.chars().take(1200).collect::<String>()
                ));
            } else if !prev_task.latest_step_text.trim().is_empty() {
                ctx_parts.push(format!("上一阶段进度：{}", prev_task.latest_step_text.trim()));
            }
            if let Some(err) = prev_task
                .error_message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                ctx_parts.push(format!(
                    "上一任报错信息：{}",
                    err.chars().take(600).collect::<String>()
                ));
            }
            if let Ok(diff) = git::get_diff(
                &prev_task.workdir,
                prev_task.base_branch.as_deref(),
                &prev_task.isolation_type,
            ) {
                if !diff.files.is_empty() {
                    let file_list = diff
                        .files
                        .iter()
                        .take(15)
                        .map(|f| format!("{} (+{} -{})", f.path, f.additions, f.deletions))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ctx_parts.push(format!(
                        "当前工作区已有改动（{} 个文件，+{} -{}）：{}",
                        diff.files.len(),
                        diff.total_additions,
                        diff.total_deletions,
                        file_list
                    ));
                }
            }
            let instruction = user_note.unwrap_or(default_instruction);
            format!(
                "<RESUME_HANDOFF_CONTEXT>\n{}\n</RESUME_HANDOFF_CONTEXT>\n\n{}",
                ctx_parts.join("\n"),
                instruction
            )
        } else {
            user_note.unwrap_or(default_instruction)
        };

        let step = if provider_switched {
            format!("已切换至 {} 引擎续跑中...", target_prov)
        } else {
            "正在恢复任务执行...".to_string()
        };
        self.schedule_and_launch_task_run(
            task_id,
            &step,
            "续跑启动子 Agent 失败",
            QueuedLaunchSpec {
                prompt: cli_prompt,
                force_skip_permissions: false,
                attachment_paths: vec![],
                native_team: false,
            },
        )
    }

    fn find_shared_workdir_owner_id(&self, task: &Task) -> Option<String> {
        let scope = db_scope_key(&self.db);
        {
            let reg = worktree_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(owner_id) = reg.shared_owners.get(&(scope, task.id.clone())) {
                return Some(owner_id.clone());
            }
        }
        let target_key = git::normalize_workdir_key(&task.workdir);
        if target_key.is_empty() {
            return None;
        }
        self.db
            .list_tasks_for_project(&task.project_id)
            .ok()
            .and_then(|tasks| {
                tasks.into_iter().find_map(|other| {
                    if other.id != task.id
                        && other.isolation_type == "worktree"
                        && git::normalize_workdir_key(&other.workdir) == target_key
                    {
                        Some(other.id)
                    } else {
                        None
                    }
                })
            })
    }

    /// Synchronizes a `shared` task's `workdir` / `branch_name` / `base_branch` from its
    /// owner task in SQLite when the owner's finalized workspace metadata differs.
    fn sync_shared_workdir_from_owner(&self, task_id: &str) -> Result<()> {
        let Some(task) = self.db.get_task(task_id)? else {
            return Ok(());
        };
        if task.isolation_type != "shared" {
            return Ok(());
        }
        let Some(owner_id) = self.find_shared_workdir_owner_id(&task) else {
            return Ok(());
        };
        let Some(owner) = self.db.get_task(&owner_id)? else {
            return Ok(());
        };
        if owner.workdir != task.workdir
            || owner.branch_name != task.branch_name
            || owner.base_branch != task.base_branch
        {
            self.db.update_task_workspace(
                task_id,
                "shared",
                &owner.workdir,
                owner.branch_name.as_deref(),
                owner.base_branch.as_deref(),
            )?;
            self.emit_task_updated(task_id);
        }
        Ok(())
    }

    fn reconstruct_worktree_spec(&self, task: &Task) -> Option<PendingWorktreeSpec> {
        let project = self.db.get_project(&task.project_id).ok().flatten()?;
        let effective_init_script = project
            .init_script
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|script| {
                match self.evaluate_command_guardrail(
                    Some(&task.id),
                    Some(&project.id),
                    "init_script",
                    script,
                    Path::new(&project.path),
                ) {
                    GuardrailDecision::Allow => Some(script.to_string()),
                    GuardrailDecision::Block { .. } | GuardrailDecision::RequireApproval { .. } => {
                        None
                    }
                }
            });
        let branch_name = task.branch_name.clone().or_else(|| {
            Some(git::build_feature_branch_name(
                &task.title,
                Some(&task.prompt),
                &task.id,
            ))
        });
        let base_branch = task
            .base_branch
            .clone()
            .or_else(|| Some(git::detect_default_base_branch(&project.path)));
        Some(PendingWorktreeSpec {
            project_path: project.path,
            plan: git::WorkdirPlan {
                isolation_type: "worktree".to_string(),
                workdir: task.workdir.clone(),
                branch_name,
                base_branch,
                needs_materialization: true,
            },
            init_script: effective_init_script,
        })
    }

    fn claim_workspace_prep(&self, task: &Task, run_id: u64) -> WorkerWorkspacePrep {
        let scope = db_scope_key(&self.db);
        if task.isolation_type == "worktree" {
            {
                let mut reg = worktree_registry()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = reg.worktrees.get_mut(&(scope, task.id.clone())) {
                    let cur_state = entry.tx.borrow().clone();
                    if matches!(cur_state, WorktreeReadyState::Preparing)
                        && entry.preparing_task_id.as_deref() != Some(task.id.as_str())
                    {
                        return WorkerWorkspacePrep::WaitWorktreeReady {
                            owner_task_id: task.id.clone(),
                            target_isolation_type: "worktree",
                            ready_rx: entry.tx.subscribe(),
                        };
                    }
                    if let Some(spec) = entry.spec.clone() {
                        entry.preparing_task_id = Some(task.id.clone());
                        entry.preparing_run_id = Some(run_id);
                        let _ = entry.tx.send_replace(WorktreeReadyState::Preparing);
                        return WorkerWorkspacePrep::MaterializeSelf { spec };
                    }
                    return WorkerWorkspacePrep::Immediate;
                }
            }
            if !Path::new(&task.workdir).join(".git").exists() {
                if let Some(spec) = self.reconstruct_worktree_spec(task) {
                    let mut reg = worktree_registry()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let (tx, _rx) = watch::channel(WorktreeReadyState::Preparing);
                    reg.worktrees.insert(
                        (scope, task.id.clone()),
                        WorktreeEntry {
                            spec: Some(spec.clone()),
                            preparing_task_id: Some(task.id.clone()),
                            preparing_run_id: Some(run_id),
                            tx,
                        },
                    );
                    return WorkerWorkspacePrep::MaterializeSelf { spec };
                }
            }
            return WorkerWorkspacePrep::Immediate;
        }

        if task.isolation_type == "shared" {
            let Some(owner_id) = self.find_shared_workdir_owner_id(task) else {
                return WorkerWorkspacePrep::Immediate;
            };
            {
                let mut reg = worktree_registry()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = reg.worktrees.get_mut(&(scope, owner_id.clone())) {
                    let cur_state = entry.tx.borrow().clone();
                    match cur_state {
                        WorktreeReadyState::Preparing => {
                            return WorkerWorkspacePrep::WaitWorktreeReady {
                                owner_task_id: owner_id,
                                target_isolation_type: "shared",
                                ready_rx: entry.tx.subscribe(),
                            };
                        }
                        WorktreeReadyState::Ready { .. } => {
                            return WorkerWorkspacePrep::Immediate;
                        }
                        WorktreeReadyState::Pending => {
                            if let Some(spec) = entry.spec.clone() {
                                entry.preparing_task_id = Some(task.id.clone());
                                entry.preparing_run_id = Some(run_id);
                                let _ = entry.tx.send_replace(WorktreeReadyState::Preparing);
                                return WorkerWorkspacePrep::MaterializeSharedOwner {
                                    owner_task_id: owner_id,
                                    spec,
                                };
                            }
                            return WorkerWorkspacePrep::Immediate;
                        }
                        WorktreeReadyState::Failed(msg) => {
                            let exists = self
                                .db
                                .get_task(&owner_id)
                                .ok()
                                .flatten()
                                .map(|o| Path::new(&o.workdir).join(".git").exists())
                                .unwrap_or(false);
                            if exists {
                                return WorkerWorkspacePrep::Immediate;
                            }
                            return WorkerWorkspacePrep::SharedOwnerFailed(msg);
                        }
                        WorktreeReadyState::Cancelled => {
                            let exists = self
                                .db
                                .get_task(&owner_id)
                                .ok()
                                .flatten()
                                .map(|o| Path::new(&o.workdir).join(".git").exists())
                                .unwrap_or(false);
                            if exists {
                                return WorkerWorkspacePrep::Immediate;
                            }
                            return WorkerWorkspacePrep::SharedOwnerFailed(
                                "共享工作区所属任务已中止，工作区未就绪".to_string(),
                            );
                        }
                    }
                }
            }

            if let Ok(Some(owner)) = self.db.get_task(&owner_id) {
                if owner.isolation_type == "worktree"
                    && !Path::new(&owner.workdir).join(".git").exists()
                {
                    if let Some(spec) = self.reconstruct_worktree_spec(&owner) {
                        let mut reg = worktree_registry()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let (tx, _rx) = watch::channel(WorktreeReadyState::Preparing);
                        reg.worktrees.insert(
                            (scope, owner_id.clone()),
                            WorktreeEntry {
                                spec: Some(spec.clone()),
                                preparing_task_id: Some(task.id.clone()),
                                preparing_run_id: Some(run_id),
                                tx,
                            },
                        );
                        return WorkerWorkspacePrep::MaterializeSharedOwner {
                            owner_task_id: owner_id,
                            spec,
                        };
                    }
                }
            }
        }

        WorkerWorkspacePrep::Immediate
    }

    fn spawn_worker_run(
        &self,
        task: &Task,
        prompt: String,
        force_skip_permissions: bool,
        attachment_paths: Vec<String>,
        native_team: bool,
    ) -> Result<()> {
        let settings = self.db.load_settings().unwrap_or_default();
        let provider_id = normalize_provider_id(&task.provider);
        let effective_model = resolve_effective_worker_model(
            Some(&task.model),
            &provider_id,
            &settings.default_worker_provider,
            &settings.worker_model,
        );
        let provider_kind = AgentCliKind::from_id(&provider_id);
        let custom_paths = self.effective_provider_paths(&settings);
        let tx = self.worker_event_tx.clone();
        let workers = Arc::clone(&self.workers);
        let perm_mode = PermissionMode::parse(&task.mode);

        let effective_perm_mode = if force_skip_permissions {
            PermissionMode::Turbo
        } else {
            perm_mode
        };

        // Validate provider & binary BEFORE registering a new run in WorkerPool so a
        // validation error never leaks a dangling RunningEntry or cancels an unrelated run.
        if matches!(provider_kind, AgentCliKind::Custom(_)) {
            return Err(anyhow!(
                "暂不支持自定义非交互 CLI Provider「{}」，请使用内置交互引擎（agy / claude / codex）",
                provider_id
            ));
        }

        let binary_path = if provider_kind == AgentCliKind::Agy {
            custom_paths
                .get("agy")
                .cloned()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(settings.agy_path)
        } else {
            let provider = self
                .provider_registry
                .resolve_provider(Some(&provider_id), &custom_paths)
                .ok_or_else(|| anyhow!("找不到已注册的 CLI Provider: {}", provider_id))?;
            let override_path = custom_paths
                .get(provider.id())
                .map(|s| s.as_str())
                .filter(|s| !s.trim().is_empty());
            select_program_binary(
                override_path,
                &provider.default_binary_candidates(),
                provider.id(),
            )
        };

        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        // Allocates a fresh run_id and cancels any older run cleanly without race clobbering
        let run_id = self.workers.start_new_run(task.id.clone(), cancel_tx);
        self.task_started_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(task.id.clone(), Utc::now().timestamp_millis());

        let workspace_prep = self.claim_workspace_prep(task, run_id);

        let (team_mcp_url, team_extra_dirs) = if let Some(ref tid) = task.team_id {
            (
                self.team_mcp_url_for_task(tid, &task.id),
                self.build_team_peer_extra_dirs(tid, &task.id, &task.workdir),
            )
        } else {
            (None, vec![])
        };

        let transient_prompt = apply_plan_mode_tool_guidance(effective_perm_mode, prompt);

        let mut interactive_req = InteractiveWorkerRequest {
            task_id: task.id.clone(),
            run_id,
            project_name: task.project_name.clone(),
            task_title: task.title.clone(),
            provider_id: provider_id.clone(),
            binary_path,
            workdir: task.workdir.clone(),
            prompt: transient_prompt,
            mode: effective_perm_mode,
            model: effective_model,
            session_id: task.agy_conversation_id.clone(),
            attachment_paths,
            extra_dirs: team_extra_dirs,
            mcp_url: team_mcp_url,
            native_team,
        };
        let approvals = Arc::clone(&self.approvals);
        let db = Arc::clone(&self.db);
        let host = Arc::clone(&self.host);
        let git_lock = self.project_git_lock(&task.project_id);
        let scope = db_scope_key(&self.db);

        self.runtime.spawn(async move {
            match workspace_prep {
                WorkerWorkspacePrep::Immediate => {}
                WorkerWorkspacePrep::SharedOwnerFailed(msg) => {
                    let _ = tx.send(WorkerEvent::Error {
                        task_id: interactive_req.task_id,
                        run_id,
                        message: format!("共享工作区准备失败: {}", msg),
                    });
                    return;
                }
                WorkerWorkspacePrep::MaterializeSelf { spec } => {
                    let Some(ready_workdir) = run_async_worktree_materialization(
                        scope,
                        interactive_req.task_id.clone(),
                        interactive_req.task_id.clone(),
                        run_id,
                        spec,
                        Arc::clone(&db),
                        Arc::clone(&host),
                        git_lock,
                        Arc::clone(&workers),
                        &tx,
                        &mut cancel_rx,
                    )
                    .await
                    else {
                        return;
                    };
                    interactive_req.workdir = ready_workdir;
                    let _ = tx.send(WorkerEvent::Preview {
                        task_id: interactive_req.task_id.clone(),
                        run_id,
                        summary_text: format!("正在启动 {} 子 Agent...", interactive_req.provider_id),
                        step_kind: crate::models::STEP_KIND_STEP.to_string(),
                        total_tokens: None,
                    });
                }
                WorkerWorkspacePrep::MaterializeSharedOwner {
                    owner_task_id,
                    spec,
                } => {
                    let Some(ready_workdir) = run_async_worktree_materialization(
                        scope,
                        owner_task_id,
                        interactive_req.task_id.clone(),
                        run_id,
                        spec,
                        Arc::clone(&db),
                        Arc::clone(&host),
                        git_lock,
                        Arc::clone(&workers),
                        &tx,
                        &mut cancel_rx,
                    )
                    .await
                    else {
                        return;
                    };
                    interactive_req.workdir = ready_workdir.clone();
                    interactive_req.extra_dirs.retain(|d| {
                        git::normalize_workdir_key(d) != git::normalize_workdir_key(&ready_workdir)
                    });
                    let _ = tx.send(WorkerEvent::Preview {
                        task_id: interactive_req.task_id.clone(),
                        run_id,
                        summary_text: format!("正在启动 {} 子 Agent...", interactive_req.provider_id),
                        step_kind: crate::models::STEP_KIND_STEP.to_string(),
                        total_tokens: None,
                    });
                }
                WorkerWorkspacePrep::WaitWorktreeReady {
                    owner_task_id,
                    target_isolation_type,
                    mut ready_rx,
                } => {
                    let wait_msg = if target_isolation_type == "worktree" {
                        "等待隔离工作区 (Worktree) 就绪..."
                    } else {
                        "等待共享工作区 (Worktree) 就绪..."
                    };
                    let _ = tx.send(WorkerEvent::Preview {
                        task_id: interactive_req.task_id.clone(),
                        run_id,
                        summary_text: wait_msg.to_string(),
                        step_kind: crate::models::STEP_KIND_STEP.to_string(),
                        total_tokens: None,
                    });
                    loop {
                        let state = ready_rx.borrow_and_update().clone();
                        match state {
                            WorktreeReadyState::Ready {
                                workdir,
                                branch_name,
                                base_branch,
                            } => {
                                let _ = db.update_task_workspace(
                                    &interactive_req.task_id,
                                    target_isolation_type,
                                    &workdir,
                                    branch_name.as_deref(),
                                    base_branch.as_deref(),
                                );
                                if let Ok(Some(updated)) = db.get_task(&interactive_req.task_id) {
                                    emit_serialized(host.as_ref(), "task-updated", &updated);
                                }
                                interactive_req.workdir = workdir.clone();
                                interactive_req.extra_dirs.retain(|d| {
                                    git::normalize_workdir_key(d)
                                        != git::normalize_workdir_key(&workdir)
                                });
                                let _ = tx.send(WorkerEvent::Preview {
                                    task_id: interactive_req.task_id.clone(),
                                    run_id,
                                    summary_text: format!(
                                        "正在启动 {} 子 Agent...",
                                        interactive_req.provider_id
                                    ),
                                    step_kind: crate::models::STEP_KIND_STEP.to_string(),
                                    total_tokens: None,
                                });
                                break;
                            }
                            WorktreeReadyState::Failed(msg) => {
                                let prefix = if target_isolation_type == "worktree" {
                                    "准备隔离工作区失败"
                                } else {
                                    "共享工作区准备失败"
                                };
                                let _ = tx.send(WorkerEvent::Error {
                                    task_id: interactive_req.task_id,
                                    run_id,
                                    message: format!("{}: {}", prefix, msg),
                                });
                                return;
                            }
                            WorktreeReadyState::Cancelled => {
                                let owner_ready = db
                                    .get_task(&owner_task_id)
                                    .ok()
                                    .flatten()
                                    .filter(|o| Path::new(&o.workdir).join(".git").exists());
                                if let Some(owner) = owner_ready {
                                    let _ = db.update_task_workspace(
                                        &interactive_req.task_id,
                                        target_isolation_type,
                                        &owner.workdir,
                                        owner.branch_name.as_deref(),
                                        owner.base_branch.as_deref(),
                                    );
                                    if let Ok(Some(updated)) = db.get_task(&interactive_req.task_id)
                                    {
                                        emit_serialized(host.as_ref(), "task-updated", &updated);
                                    }
                                    interactive_req.workdir = owner.workdir;
                                    break;
                                }
                                // If the worktree owner itself was waiting on a peer whose prep got
                                // cancelled, cleanly take over materialization instead of failing.
                                if target_isolation_type == "worktree" {
                                    if let Some(reclaimed_spec) =
                                        try_reclaim_owner_spec_after_cancel(
                                            scope,
                                            &owner_task_id,
                                            run_id,
                                        )
                                    {
                                        let Some(ready_workdir) =
                                            run_async_worktree_materialization(
                                                scope,
                                                owner_task_id.clone(),
                                                interactive_req.task_id.clone(),
                                                run_id,
                                                reclaimed_spec,
                                                Arc::clone(&db),
                                                Arc::clone(&host),
                                                Arc::clone(&git_lock),
                                                Arc::clone(&workers),
                                                &tx,
                                                &mut cancel_rx,
                                            )
                                            .await
                                        else {
                                            return;
                                        };
                                        interactive_req.workdir = ready_workdir;
                                        break;
                                    }
                                }
                                let _ = tx.send(WorkerEvent::Error {
                                    task_id: interactive_req.task_id,
                                    run_id,
                                    message: "共享工作区所属任务已中止，工作区未就绪".to_string(),
                                });
                                return;
                            }
                            WorktreeReadyState::Pending | WorktreeReadyState::Preparing => {
                                tokio::select! {
                                    biased;
                                    _ = &mut cancel_rx => {
                                        let _ = tx.send(WorkerEvent::Stopped {
                                            task_id: interactive_req.task_id,
                                            run_id,
                                        });
                                        return;
                                    }
                                    res = ready_rx.changed() => {
                                        if res.is_err() {
                                            let owner_ready = db
                                                .get_task(&owner_task_id)
                                                .ok()
                                                .flatten()
                                                .filter(|o| Path::new(&o.workdir).exists());
                                            if let Some(owner) = owner_ready {
                                                let _ = db.update_task_workspace(
                                                    &interactive_req.task_id,
                                                    target_isolation_type,
                                                    &owner.workdir,
                                                    owner.branch_name.as_deref(),
                                                    owner.base_branch.as_deref(),
                                                );
                                                if let Ok(Some(updated)) =
                                                    db.get_task(&interactive_req.task_id)
                                                {
                                                    emit_serialized(
                                                        host.as_ref(),
                                                        "task-updated",
                                                        &updated,
                                                    );
                                                }
                                                interactive_req.workdir = owner.workdir;
                                                break;
                                            }
                                            let _ = tx.send(WorkerEvent::Error {
                                                task_id: interactive_req.task_id,
                                                run_id,
                                                message: "等待工作区就绪时状态通道已关闭"
                                                    .to_string(),
                                            });
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            run_interactive_worker(interactive_req, tx, workers, approvals, cancel_rx).await;
        });
        Ok(())
    }

    pub fn stop_task(&self, task_id: &str) -> Result<()> {
        let task_before = self.db.get_task(task_id).ok().flatten();
        self.cancel_task_approvals(task_id);
        let stopped = self.workers.stop(task_id);
        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        if !stopped {
            let updated = self.db.update_task_status_if(
                task_id,
                &["running", "queued", "waiting_input"],
                "stopped",
                Some("已手动停止"),
                None,
                None,
                None,
            )?;
            if updated {
                let _ = self
                    .db
                    .append_task_event(task_id, "stopped", None, None, "任务已手动停止");
                self.on_task_terminal_state(task_before.as_ref(), task_id, "stopped", None, true);
                self.emit_tasks_changed();
            }
        }
        Ok(())
    }

    pub fn archive_task(&self, task_id: &str) -> Result<()> {
        // Cancel pending approvals and detach run BEFORE writing archived status
        // so late WorkerEvent::Stopped cannot overwrite it and UI has zero stale cards.
        self.cancel_task_approvals(task_id);
        self.detach_and_stop_task_worker(task_id);
        self.queued_launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);
        self.clear_queued_task_followups(task_id);
        let _ = self.db.update_task_status_if(
            task_id,
            &[
                "queued",
                "running",
                "standby",
                "waiting_input",
                "done",
                "error",
                "stopped",
            ],
            "archived",
            None,
            None,
            None,
            None,
        )?;
        let cancel_res = self.scheduler.cancel(task_id);
        for promoted in cancel_res.promoted {
            self.launch_promoted_task(&promoted.task_id);
        }
        self.emit_tasks_changed();
        self.notify_callback_batches_changed();
        Ok(())
    }

    pub fn unarchive_task(&self, task_id: &str) -> Result<()> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let target_status = if task
            .final_summary
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            "done"
        } else {
            "stopped"
        };
        let _ = self.db.update_task_status_if(
            task_id,
            &["archived"],
            target_status,
            None,
            None,
            None,
            None,
        )?;
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn delete_task(&self, task_id: &str) -> Result<()> {
        let task_before = self.db.get_task(task_id).ok().flatten();
        if let Some(ref task) = task_before {
            let git_lock = self.project_git_lock(&task.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            // Re-read task inside lock to prevent TOCTOU with concurrent worktree/status mutations
            let locked_task = self.db.get_task(task_id).ok().flatten().unwrap_or_else(|| task.clone());

            if locked_task.isolation_type == "worktree" {
                let target_key = git::normalize_workdir_key(&locked_task.workdir);
                let peer_sharing = self
                    .db
                    .list_tasks_for_project(&locked_task.project_id)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|other| {
                        other.id != locked_task.id
                            && git::normalize_workdir_key(&other.workdir) == target_key
                    });

                if let Some(peer) = peer_sharing {
                    // Preserve the worktree for remaining peer task(s) and transfer ownership
                    if peer.isolation_type == "shared" {
                        let _ = self.db.update_task_workdir_and_isolation(
                            &peer.id,
                            "worktree",
                            &peer.workdir,
                            peer.branch_name.as_deref(),
                        );
                    }
                    self.detach_and_stop_task_worker(task_id);
                    self.queued_launches
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(task_id);
                    self.clear_queued_task_followups(task_id);
                    self.cancel_task_approvals(task_id);
                } else {
                    if git::worktree_has_unmerged_changes(
                        &locked_task.workdir,
                        locked_task.base_branch.as_deref(),
                    ) {
                        let branch_hint = locked_task.branch_name.as_deref().unwrap_or("worktree");
                        return Err(anyhow!(
                            "该任务的 Worktree ({}) 存在未合并或未提交的代码改动，请先合并或显式清理 Worktree 后再删除任务。",
                            branch_hint
                        ));
                    }
                    self.detach_and_stop_task_worker(task_id);
                    self.queued_launches
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(task_id);
                    self.clear_queued_task_followups(task_id);
                    self.cancel_task_approvals(task_id);
                    if let Ok(Some(project)) = self.db.get_project(&locked_task.project_id) {
                        git::cleanup_worktree(
                            &project.path,
                            &locked_task.workdir,
                            locked_task.branch_name.as_deref(),
                            true,
                        )?;
                    }
                }
            } else {
                self.detach_and_stop_task_worker(task_id);
                self.queued_launches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(task_id);
                self.clear_queued_task_followups(task_id);
                self.cancel_task_approvals(task_id);

                // Clean up dedicated subfolder inside the built-in general workspace when no
                // remaining peer task shares the same subfolder.
                if crate::models::is_builtin_workspace_id(&locked_task.project_id) {
                    let target_key = git::normalize_workdir_key(&locked_task.workdir);
                    let peer_sharing = self
                        .db
                        .list_tasks_for_project(&locked_task.project_id)
                        .unwrap_or_default()
                        .into_iter()
                        .any(|other| {
                            other.id != locked_task.id
                                && git::normalize_workdir_key(&other.workdir) == target_key
                        });
                    if !peer_sharing {
                        if let (Ok(ws_root), Ok(target_dir)) = (
                            std::fs::canonicalize(self.db.workspace_root()),
                            std::fs::canonicalize(&locked_task.workdir),
                        ) {
                            if target_dir != ws_root && target_dir.parent() == Some(ws_root.as_path())
                            {
                                let _ = std::fs::remove_dir_all(&target_dir);
                            }
                        }
                    }
                }
            }
            cleanup_task_worktree_tracking(db_scope_key(&self.db), task_id);
            self.db.delete_task(task_id)?;
        } else {
            self.detach_and_stop_task_worker(task_id);
            self.queued_launches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(task_id);
            self.cancel_task_approvals(task_id);
            cleanup_task_worktree_tracking(db_scope_key(&self.db), task_id);
            self.db.delete_task(task_id)?;
        }

        let was_active = task_before
            .as_ref()
            .map(|t| matches!(t.status.as_str(), "running" | "queued" | "waiting_input"))
            .unwrap_or(false);
        self.on_task_terminal_state(
            task_before.as_ref(),
            task_id,
            "deleted",
            None,
            was_active,
        );
        self.emit_tasks_changed();
        Ok(())
    }

    pub(crate) fn clear_worktree_tracking(&self, task_id: &str) {
        cleanup_task_worktree_tracking(db_scope_key(&self.db), task_id);
    }
}

/// Runs `git worktree add` (under `project_git_lock`) + optional `init_script` (lock-free,
/// cancellable) asynchronously on Tokio's blocking pool right before spawning the interactive CLI.
/// Persists finalized workspace metadata to SQLite via `db.update_task_workspace`, emits
/// `task-updated` / `task-event`, broadcasts readiness to any waiting shared-workdir peers,
/// and guarantees clean cancellation/error rollback via `WorkerEvent::Stopped` / `Error`.
#[allow(clippy::too_many_arguments)]
async fn run_async_worktree_materialization(
    scope: usize,
    owner_task_id: String,
    launcher_task_id: String,
    run_id: u64,
    spec: PendingWorktreeSpec,
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    git_lock: Arc<Mutex<()>>,
    workers: Arc<WorkerPool>,
    tx: &mpsc::UnboundedSender<WorkerEvent>,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> Option<String> {
    let _ = tx.send(WorkerEvent::Preview {
        task_id: launcher_task_id.clone(),
        run_id,
        summary_text: "正在准备隔离工作区 (Worktree)...".to_string(),
        step_kind: crate::models::STEP_KIND_STEP.to_string(),
        total_tokens: None,
    });

    if cancel_rx.try_recv().is_ok() || !workers.is_current_run(&launcher_task_id, run_id) {
        mark_worktree_state_if_run(
            scope,
            &owner_task_id,
            &launcher_task_id,
            run_id,
            WorktreeReadyState::Cancelled,
            false,
        );
        let _ = tx.send(WorkerEvent::Stopped {
            task_id: launcher_task_id,
            run_id,
        });
        return None;
    }

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let created_new_dir = Arc::new(AtomicBool::new(false));

    let spec_bg = spec.clone();
    let git_lock_bg = Arc::clone(&git_lock);
    let cancel_flag_bg = Arc::clone(&cancel_flag);
    let created_new_bg = Arc::clone(&created_new_dir);

    let mut blocking_handle = tokio::task::spawn_blocking(move || -> Result<git::PreparedWorkdir> {
        let mut prepared = {
            let _guard = git_lock_bg.lock().unwrap_or_else(|e| e.into_inner());
            if cancel_flag_bg.load(Ordering::SeqCst) {
                return Err(anyhow!("__WORKTREE_PREP_CANCELLED__"));
            }
            let already_existed = Path::new(&spec_bg.plan.workdir).join(".git").exists();
            let p = git::create_worktree_dir(&spec_bg.project_path, &spec_bg.plan)?;
            if !already_existed && p.isolation_type == "worktree" {
                created_new_bg.store(true, Ordering::SeqCst);
            }
            p
        };

        if cancel_flag_bg.load(Ordering::SeqCst) {
            return Err(anyhow!("__WORKTREE_PREP_CANCELLED__"));
        }

        if let Some(ref script) = spec_bg.init_script {
            prepared.init_warning = git::run_worktree_init_script(
                script,
                &prepared.workdir,
                &spec_bg.project_path,
                Duration::from_secs(60),
                Some(&cancel_flag_bg),
            );
        }
        Ok(prepared)
    });

    let cleanup_if_cancelled_new_dir = || {
        if !created_new_dir.load(Ordering::SeqCst) {
            return None;
        }
        // Only remove a brand-new worktree if no newer run has taken over this task.
        let safe_to_clean = workers.is_current_run(&launcher_task_id, run_id)
            || db
                .get_task(&owner_task_id)
                .ok()
                .flatten()
                .map(|t| t.status == "archived")
                .unwrap_or(true);
        if !safe_to_clean {
            return None;
        }
        let proj = spec.project_path.clone();
        let wt = spec.plan.workdir.clone();
        let br = spec.plan.branch_name.clone();
        let lock = Arc::clone(&git_lock);
        Some(tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = git::cleanup_worktree(&proj, &wt, br.as_deref(), true);
        }))
    };

    let outcome = tokio::select! {
        biased;
        _ = &mut *cancel_rx => {
            cancel_flag.store(true, Ordering::SeqCst);
            let _ = blocking_handle.await;
            if let Some(clean_handle) = cleanup_if_cancelled_new_dir() {
                let _ = clean_handle.await;
            }
            mark_worktree_state_if_run(
                scope,
                &owner_task_id,
                &launcher_task_id,
                run_id,
                WorktreeReadyState::Cancelled,
                false,
            );
            let _ = tx.send(WorkerEvent::Stopped {
                task_id: launcher_task_id,
                run_id,
            });
            return None;
        }
        res = &mut blocking_handle => res,
    };

    let prepared = match outcome {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            let msg = e.to_string();
            if cancel_flag.load(Ordering::SeqCst) || msg == "__WORKTREE_PREP_CANCELLED__" {
                if let Some(clean_handle) = cleanup_if_cancelled_new_dir() {
                    let _ = clean_handle.await;
                }
                mark_worktree_state_if_run(
                    scope,
                    &owner_task_id,
                    &launcher_task_id,
                    run_id,
                    WorktreeReadyState::Cancelled,
                    false,
                );
                let _ = tx.send(WorkerEvent::Stopped {
                    task_id: launcher_task_id,
                    run_id,
                });
                return None;
            }
            mark_worktree_state_if_run(
                scope,
                &owner_task_id,
                &launcher_task_id,
                run_id,
                WorktreeReadyState::Failed(msg.clone()),
                false,
            );
            let _ = tx.send(WorkerEvent::Error {
                task_id: launcher_task_id,
                run_id,
                message: format!("准备隔离工作区失败: {}", msg),
            });
            return None;
        }
        Err(join_err) => {
            let msg = format!("Worktree 准备后台任务异常退出: {}", join_err);
            mark_worktree_state_if_run(
                scope,
                &owner_task_id,
                &launcher_task_id,
                run_id,
                WorktreeReadyState::Failed(msg.clone()),
                false,
            );
            let _ = tx.send(WorkerEvent::Error {
                task_id: launcher_task_id,
                run_id,
                message: msg,
            });
            return None;
        }
    };

    if cancel_rx.try_recv().is_ok() || !workers.is_current_run(&launcher_task_id, run_id) {
        if let Some(clean_handle) = cleanup_if_cancelled_new_dir() {
            let _ = clean_handle.await;
        }
        mark_worktree_state_if_run(
            scope,
            &owner_task_id,
            &launcher_task_id,
            run_id,
            WorktreeReadyState::Cancelled,
            false,
        );
        let _ = tx.send(WorkerEvent::Stopped {
            task_id: launcher_task_id,
            run_id,
        });
        return None;
    }

    if let Err(e) = db.update_task_workspace(
        &owner_task_id,
        &prepared.isolation_type,
        &prepared.workdir,
        prepared.branch_name.as_deref(),
        prepared.base_branch.as_deref(),
    ) {
        logging::warn(
            "worktree",
            &format!("更新任务 {} Worktree 元数据失败: {}", owner_task_id, e),
        );
    }

    if owner_task_id != launcher_task_id {
        let _ = db.update_task_workspace(
            &launcher_task_id,
            "shared",
            &prepared.workdir,
            prepared.branch_name.as_deref(),
            prepared.base_branch.as_deref(),
        );
    }

    if let Some(warn_msg) = prepared.init_warning {
        if let Ok(ev) = db.append_task_event(
            &owner_task_id,
            "waiting_input",
            None,
            None,
            &format!("Worktree 初始化脚本警告：{}", warn_msg),
        ) {
            emit_serialized(host.as_ref(), "task-event", &ev);
        }
    }

    if let Ok(Some(updated_owner)) = db.get_task(&owner_task_id) {
        emit_serialized(host.as_ref(), "task-updated", &updated_owner);
    }
    if owner_task_id != launcher_task_id {
        if let Ok(Some(updated_launcher)) = db.get_task(&launcher_task_id) {
            emit_serialized(host.as_ref(), "task-updated", &updated_launcher);
        }
    }

    mark_worktree_state_if_run(
        scope,
        &owner_task_id,
        &launcher_task_id,
        run_id,
        WorktreeReadyState::Ready {
            workdir: prepared.workdir.clone(),
            branch_name: prepared.branch_name,
            base_branch: prepared.base_branch,
        },
        true,
    );

    Some(prepared.workdir)
}

/// Read-only (`plan`) tasks requesting `"auto"` (or default) isolation NEVER create a worktree
/// or feature branch; they always resolve to `"direct"`.
pub(crate) fn resolve_effective_isolation<'a>(
    effective_mode: &str,
    requested_isolation: Option<&'a str>,
) -> &'a str {
    let raw = requested_isolation
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto");
    if effective_mode == "plan" && raw.eq_ignore_ascii_case("auto") {
        "direct"
    } else {
        raw
    }
}

/// Dynamically appends transient read-only tool guidance right before spawning a `Plan` mode
/// worker process (never persisted to SQLite `tasks.prompt` or `task_events`).
/// Guides workers across `agy` / `claude` / `codex` to prefer built-in read-only file/search
/// tools over Shell `run_command`/`Bash` so read-only audits complete without redundant shell approvals.
pub(crate) fn apply_plan_mode_tool_guidance(
    effective_mode: PermissionMode,
    prompt: String,
) -> String {
    if effective_mode != PermissionMode::Plan {
        return prompt;
    }
    const GUIDANCE: &str = "<READ_ONLY_TOOL_POLICY>\n\
当前任务以只读 Plan 模式运行（严禁修改任何源码或提交改动）。\n\
请优先使用内置只读文件与搜索工具（如 read_file / list_dir / grep_search / find_by_name / Read / Glob / Grep），避免调用 Shell（run_command / Bash）执行 ls、find、grep、cat 等常规只读查询，以减少不必要的权限审批弹窗。\n\
若确需通过 Shell 执行搜索命令（如 grep / find），请务必限定源码子目录或排除 target/node_modules/.git 等大体积构建目录，且在结束前终止不再需要的后台命令，避免阻塞回合退出。\n\
</READ_ONLY_TOOL_POLICY>";
    if prompt.contains("<READ_ONLY_TOOL_POLICY>") {
        return prompt;
    }
    if prompt.trim().is_empty() {
        return GUIDANCE.to_string();
    }
    // Always append at the end so any leading native slash command (e.g. `/swarm`) stays at position 0
    format!("{}\n\n{}", prompt, GUIDANCE)
}

/// Only inherit `default_worker_model` when the task's CLI provider matches `default_worker_provider`.
/// This prevents passing an `agy` model ID (e.g. `gemini-4-hydrogen-low`) to `codex` or `claude`.
pub(crate) fn resolve_effective_worker_model(
    explicit_model: Option<&str>,
    task_provider: &str,
    default_worker_provider: &str,
    default_worker_model: &str,
) -> String {
    if let Some(m) = explicit_model.map(str::trim).filter(|s| !s.is_empty()) {
        return m.to_string();
    }
    if normalize_provider_id(task_provider) == normalize_provider_id(default_worker_provider) {
        default_worker_model.trim().to_string()
    } else {
        String::new()
    }
}

pub(crate) fn build_worktree_fix_title(source_title: &str, locale: i18n::Locale) -> String {
    let trimmed = source_title.trim();
    if trimmed.is_empty() {
        return match locale {
            i18n::Locale::EnUs => "Worktree Fix".to_string(),
            i18n::Locale::ZhCn => "独立分支修复".to_string(),
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.contains("修复") || lower.contains("fix") {
        trimmed.to_string()
    } else {
        match locale {
            i18n::Locale::EnUs => format!("{} · Fix", trimmed),
            i18n::Locale::ZhCn => format!("{} · 修复", trimmed),
        }
    }
}

pub(crate) fn build_investigation_handoff_context(source_task: &Task, conclusion: &str) -> String {
    const MAX_ORIG_PROMPT_CHARS: usize = 1600;
    const MAX_CONCLUSION_CHARS: usize = 6000;

    let orig_prompt: String = source_task.prompt.trim().chars().take(MAX_ORIG_PROMPT_CHARS).collect();
    let trimmed_conclusion = conclusion.trim();
    let mut conclusion_chars = trimmed_conclusion.chars();
    let taken_conclusion: String = conclusion_chars
        .by_ref()
        .take(MAX_CONCLUSION_CHARS)
        .collect();
    let conclusion_block = if trimmed_conclusion.is_empty() {
        "（原任务暂无文字结论）".to_string()
    } else if conclusion_chars.next().is_some() {
        format!("{}\n…(truncated)", taken_conclusion.trim_end())
    } else {
        taken_conclusion
    };

    format!(
        "<INVESTIGATION_HANDOFF>\n以下内容来自前置只读排查任务，请直接基于已定位结论在当前独立 Worktree 分支实施修复，避免重复做全量排查：\n\n- 原排查任务：{}\n- 原始排查目标：{}\n- 排查结论与方案：\n{}\n</INVESTIGATION_HANDOFF>",
        source_task.title.trim(),
        if orig_prompt.is_empty() { "（无）" } else { &orig_prompt },
        conclusion_block
    )
}

#[cfg(test)]
mod tests {
    use super::resolve_effective_worker_model;
    use crate::db::Database;
    use crate::models::{Project, Task};

    #[test]
    fn test_resolve_effective_worker_model_guards_cross_cli_mismatch() {
        // Explicit model always wins
        assert_eq!(
            resolve_effective_worker_model(
                Some("o4-mini"),
                "codex",
                "agy",
                "gemini-4-hydrogen-low"
            ),
            "o4-mini"
        );
        // Same provider inherits settings.worker_model
        assert_eq!(
            resolve_effective_worker_model(
                None,
                "agy",
                "agy",
                "gemini-4-hydrogen-low"
            ),
            "gemini-4-hydrogen-low"
        );
        // Different provider MUST NOT inherit incompatible default worker_model
        assert_eq!(
            resolve_effective_worker_model(
                Some(""),
                "codex",
                "agy",
                "gemini-4-hydrogen-low"
            ),
            ""
        );
        assert_eq!(
            resolve_effective_worker_model(
                None,
                "claude",
                "agy",
                "gemini-4-hydrogen-low"
            ),
            ""
        );
    }

    #[test]
    fn test_update_task_provider_clears_session_and_model() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-prov-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("test.db")).unwrap();

        let now = chrono::Utc::now().timestamp_millis();
        let proj = Project {
            id: "proj-prov-1".to_string(),
            name: "demo".to_string(),
            path: "/tmp/demo".to_string(),
            description: String::new(),
            default_mode: "turbo".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&proj).unwrap();
        let task = Task {
            id: "t-prov-1".to_string(),
            project_id: proj.id,
            project_name: proj.name,
            title: "Test CLI switch".to_string(),
            prompt: "check code".to_string(),
            status: "done".to_string(),
            mode: "turbo".to_string(),
            model: "gemini-4-hydrogen-low".to_string(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: "/tmp/demo".to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: Some("agy-sess-123".to_string()),
            latest_step_text: "done".to_string(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".to_string()),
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
        db.insert_task(&task).unwrap();

        db.update_task_provider("t-prov-1", "codex", true, true)
            .unwrap();
        let updated = db.get_task("t-prov-1").unwrap().unwrap();
        assert_eq!(updated.provider, "codex");
        assert_eq!(updated.agy_conversation_id, None);
        assert_eq!(updated.model, "");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_send_to_task_launch_failure_rolls_back_and_releases_scheduler_slot() {
        use crate::host::HostBridge;
        use crate::orchestrator::Orchestrator;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!(
            "agent-teams-rollback-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-rb".into(),
            name: "rb".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-rb-1".into(),
            project_id: "proj-rb".into(),
            project_name: "rb".into(),
            title: "Rollback test".into(),
            prompt: "do work".into(),
            status: "stopped".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "unsupported-custom-cli".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "stopped".into(),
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
        })
        .unwrap();

        let err = orch.send_to_task(
            "task-rb-1",
            "continue".into(),
            None,
            None,
            None,
            false,
            vec![],
        );
        assert!(err.is_err(), "unsupported custom provider must fail to launch");

        let after = db.get_task("task-rb-1").unwrap().unwrap();
        assert_eq!(after.status, "error", "status must roll back from running to error");
        assert!(
            after.error_message.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
            "error_message must be recorded on launch rollback"
        );
        assert_eq!(
            orch.scheduler.snapshot().running_count,
            0,
            "scheduler slot must be released on launch failure"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_delete_task_blocks_on_dirty_worktree_and_preserves_files() {
        use crate::git;
        use crate::host::HostBridge;
        use crate::orchestrator::Orchestrator;
        use std::path::Path;
        use std::process::Command;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = std::env::temp_dir().join(format!(
            "agent-teams-delete-wt-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("a.txt"), "base\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let db = Arc::new(Database::open(repo_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "del-demo",
            "99990000-dirty",
            "dirty delete test",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let dirty_file = Path::new(&wt.workdir).join("unsaved.txt");
        std::fs::write(&dirty_file, "important uncommitted work\n").unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-del".into(),
            name: "del-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-del-1".into(),
            project_id: "proj-del".into(),
            project_name: "del-demo".into(),
            title: "Dirty worktree task".into(),
            prompt: "work".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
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
        })
        .unwrap();

        let res = orch.delete_task("task-del-1");
        assert!(res.is_err(), "delete_task must refuse when worktree has uncommitted changes");
        assert!(dirty_file.exists(), "dirty worktree file must be preserved");
        assert!(
            db.get_task("task-del-1").unwrap().is_some(),
            "task record must remain intact when deletion is blocked"
        );

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&repo_dir);
    }

    #[tokio::test]
    async fn test_read_only_plan_mode_never_creates_worktree_on_auto_isolation() {
        use super::resolve_effective_isolation;
        use crate::host::HostBridge;
        use crate::models::DispatchTaskInput;
        use crate::orchestrator::Orchestrator;
        use crate::worker::permission::PermissionMode;
        use std::process::Command;
        use std::sync::Arc;

        assert_eq!(resolve_effective_isolation("plan", None), "direct");
        assert_eq!(resolve_effective_isolation("plan", Some("auto")), "direct");
        assert_eq!(resolve_effective_isolation("plan", Some("AUTO")), "direct");
        assert_eq!(resolve_effective_isolation("plan", Some("worktree")), "worktree");
        assert_eq!(resolve_effective_isolation("turbo", Some("auto")), "auto");

        // Transient read-only tool guidance applies ONLY to Plan mode and preserves leading /swarm
        let plan_prompt = super::apply_plan_mode_tool_guidance(
            PermissionMode::Plan,
            "/swarm 审计代码".to_string(),
        );
        assert!(plan_prompt.starts_with("/swarm 审计代码"));
        assert!(plan_prompt.contains("<READ_ONLY_TOOL_POLICY>"));
        assert_eq!(
            super::apply_plan_mode_tool_guidance(PermissionMode::Plan, plan_prompt.clone()),
            plan_prompt
        );
        assert_eq!(
            super::apply_plan_mode_tool_guidance(PermissionMode::Auto, "fix bug".to_string()),
            "fix bug"
        );
        assert_eq!(
            super::apply_plan_mode_tool_guidance(PermissionMode::Turbo, "fix bug".to_string()),
            "fix bug"
        );

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = std::env::temp_dir().join(format!(
            "agent-teams-readonly-nowt-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("a.txt"), "base\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);
        // Dirty repo would normally force a worktree under "auto" isolation
        std::fs::write(repo_dir.join("dirty.txt"), "local edits\n").unwrap();

        let db = Arc::new(Database::open(repo_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-ro".into(),
            name: "ro-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let task = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "proj-ro".into(),
                title: "Read-only architecture audit".into(),
                prompt: "Inspect codebase".into(),
                isolation: Some("auto".into()),
                mode: Some("plan".into()),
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
            })
            .unwrap();

        assert_eq!(task.mode, "plan");
        assert_eq!(task.isolation_type, "direct");
        assert_eq!(task.workdir, repo_str);
        assert_eq!(task.branch_name.as_deref(), Some("main"));

        let branches_out = Command::new("git")
            .arg("-C")
            .arg(&repo_str)
            .args(["branch", "--list"])
            .output()
            .unwrap();
        let branches: Vec<String> = String::from_utf8_lossy(&branches_out.stdout)
            .lines()
            .map(|l| l.trim().trim_start_matches("* ").to_string())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(branches, vec!["main".to_string()]);

        let _ = std::fs::remove_dir_all(&repo_dir);
    }

    #[cfg(unix)]
    fn write_mock_agy_acp_script(dir: &std::path::Path, log_file: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("mock-agy-acp.sh");
        let body = format!(
            r#"#!/bin/sh
LOG_FILE="{}"
HAS_INIT="no"
if [ -f "$PWD/init_done.txt" ]; then
  HAS_INIT="yes"
fi
printf '%s|%s\n' "$PWD" "$HAS_INIT" >> "$LOG_FILE"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"mock-sess-1"}}}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
            log_file.to_string_lossy()
        );
        std::fs::write(&script, body).unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        script
    }

    #[cfg(unix)]
    fn init_temp_git_repo(prefix: &str) -> std::path::PathBuf {
        use std::process::Command;
        let dir = std::env::temp_dir().join(format!("{}-{}", prefix, uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir_str = dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir_str)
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
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(dir.join("a.txt"), "base\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);
        dir
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_async_worktree_prep_nonblocking_and_init_warning() {
        use crate::git;
        use crate::host::HostBridge;
        use crate::models::{AppSettings, DispatchTaskInput};
        use crate::orchestrator::Orchestrator;
        use std::path::Path;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        struct RecordingHost(Arc<Mutex<Vec<String>>>);
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, _payload: serde_json::Value) {
                self.0.lock().unwrap().push(event.to_string());
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-async-wt");
        let aux_dir = std::env::temp_dir().join(format!("agent-teams-async-wt-aux-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let log_file = aux_dir.join("cli.log");
        let stub = write_mock_agy_acp_script(&aux_dir, &log_file);

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let mut settings = AppSettings::default();
        settings.agy_path = stub.to_string_lossy().to_string();
        db.save_settings(&settings).unwrap();

        let events = Arc::new(Mutex::new(Vec::new()));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost(Arc::clone(&events))),
            tokio::runtime::Handle::current(),
        );

        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        db.upsert_project(&Project {
            id: "proj-async-wt".into(),
            name: "async-wt-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: Some("sleep 0.35 && echo ok > init_done.txt && echo warn_detail >&2 && exit 2".into()),
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let start = Instant::now();
        let task = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "proj-async-wt".into(),
                title: "Async worktree feature".into(),
                prompt: "implement async prep".into(),
                isolation: Some("worktree".into()),
                mode: Some("turbo".into()),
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
                start_immediately: true,
            })
            .unwrap();
        let dispatch_elapsed = start.elapsed();

        assert!(
            dispatch_elapsed < Duration::from_millis(280),
            "dispatch_task must return without waiting for slow init_script (took {:?})",
            dispatch_elapsed
        );
        assert_eq!(task.isolation_type, "worktree");
        assert!(task.branch_name.is_some());

        // Wait for async worktree + init_script + mock CLI completion
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut final_task = task.clone();
        while Instant::now() < deadline {
            if let Ok(Some(cur)) = db.get_task(&task.id) {
                final_task = cur;
                if final_task.status == "done" || final_task.status == "error" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        assert_eq!(
            final_task.status, "done",
            "expected done, got status={} err={:?}",
            final_task.status, final_task.error_message
        );
        assert!(Path::new(&final_task.workdir).join(".git").exists());
        assert!(Path::new(&final_task.workdir).join("init_done.txt").exists());

        // Verify CLI ran inside the materialized worktree AFTER init_script ran
        let cli_log = std::fs::read_to_string(&log_file).unwrap();
        let expected_pwd = std::fs::canonicalize(&final_task.workdir)
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(
            cli_log.contains(&format!("{}|yes", expected_pwd)),
            "expected CLI to run in {} after init_script, got log: {}",
            expected_pwd,
            cli_log
        );

        // Verify init_warning was persisted as a waiting_input task event and task-updated emitted
        let task_events = db.list_task_events(&task.id, 50).unwrap();
        assert!(
            task_events
                .iter()
                .any(|ev| ev.event_type == "waiting_input" && ev.content.contains("Worktree 初始化脚本警告")),
            "expected init_script warning event, got: {:?}",
            task_events
        );
        assert!(
            events.lock().unwrap().iter().any(|e| e == "task-updated"),
            "expected task-updated event after async worktree materialization"
        );
        assert_eq!(orch.scheduler.snapshot().running_count, 0);

        let _ = git::cleanup_worktree(&repo_str, &final_task.workdir, final_task.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_async_worktree_failure_releases_scheduler_slot_and_marks_error() {
        use crate::host::HostBridge;
        use crate::models::{AppSettings, DispatchTaskInput};
        use crate::orchestrator::Orchestrator;
        use std::process::Command;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-wt-fail");
        let aux_dir = std::env::temp_dir().join(format!("agent-teams-wt-fail-aux-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let stub = write_mock_agy_acp_script(&aux_dir, &aux_dir.join("cli.log"));

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let mut settings = AppSettings::default();
        settings.agy_path = stub.to_string_lossy().to_string();
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        db.upsert_project(&Project {
            id: "proj-wt-fail".into(),
            name: "wt-fail-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // Dispatch standby so we can pre-create a conflicting branch before async materialization
        let task = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "proj-wt-fail".into(),
                title: "Conflict branch test".into(),
                prompt: "test failure cleanup".into(),
                isolation: Some("worktree".into()),
                mode: Some("turbo".into()),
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
            })
            .unwrap();
        let conflicting_branch = task.branch_name.clone().unwrap();
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo_str)
            .args(["branch", &conflicting_branch])
            .output()
            .unwrap();
        assert!(out.status.success());

        orch.send_to_task(&task.id, "go".into(), None, None, None, false, vec![])
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut after = task.clone();
        while Instant::now() < deadline {
            if let Ok(Some(cur)) = db.get_task(&task.id) {
                after = cur;
                if after.status == "error" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        assert_eq!(after.status, "error");
        assert!(
            after
                .error_message
                .as_deref()
                .map(|m| m.contains("准备隔离工作区失败"))
                .unwrap_or(false),
            "expected worktree failure error_message, got: {:?}",
            after.error_message
        );
        assert_eq!(
            orch.scheduler.snapshot().running_count,
            0,
            "scheduler slot must be released when async worktree prep fails"
        );

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_async_worktree_cancel_during_init_script_stops_promptly_and_cleans_up() {
        use crate::host::HostBridge;
        use crate::models::{AppSettings, DispatchTaskInput};
        use crate::orchestrator::Orchestrator;
        use std::path::Path;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-wt-cancel");
        let aux_dir = std::env::temp_dir().join(format!("agent-teams-wt-cancel-aux-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let stub = write_mock_agy_acp_script(&aux_dir, &aux_dir.join("cli.log"));

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let mut settings = AppSettings::default();
        settings.agy_path = stub.to_string_lossy().to_string();
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        db.upsert_project(&Project {
            id: "proj-wt-cancel".into(),
            name: "wt-cancel-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: Some("sleep 15".into()),
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let task = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "proj-wt-cancel".into(),
                title: "Cancel slow init".into(),
                prompt: "test cancel".into(),
                isolation: Some("worktree".into()),
                mode: Some("turbo".into()),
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
                start_immediately: true,
            })
            .unwrap();

        // Wait until worktree directory exists and init_script is sleeping
        let wait_wt = Instant::now() + Duration::from_secs(5);
        while Instant::now() < wait_wt && !Path::new(&task.workdir).join(".git").exists() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(Path::new(&task.workdir).join(".git").exists());

        let stop_start = Instant::now();
        orch.stop_task(&task.id).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut after = task.clone();
        while Instant::now() < deadline {
            if let Ok(Some(cur)) = db.get_task(&task.id) {
                after = cur;
                if after.status == "stopped" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        assert_eq!(after.status, "stopped");
        assert!(
            stop_start.elapsed() < Duration::from_secs(4),
            "cancelling during init_script must not wait 15s (took {:?})",
            stop_start.elapsed()
        );
        assert_eq!(orch.scheduler.snapshot().running_count, 0);
        assert!(
            !Path::new(&task.workdir).exists(),
            "unstarted worktree must be cleaned up when cancelled during prep"
        );

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_owner_woken_while_shared_peer_materializing_waits_and_keeps_worktree_isolation() {
        use crate::git;
        use crate::host::HostBridge;
        use crate::models::{AppSettings, DispatchTaskInput};
        use crate::orchestrator::Orchestrator;
        use std::path::Path;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-owner-wait");
        let aux_dir =
            std::env::temp_dir().join(format!("agent-teams-owner-wait-aux-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let log_file = aux_dir.join("cli.log");
        let init_count_file = aux_dir.join("init_count.log");
        let stub = write_mock_agy_acp_script(&aux_dir, &log_file);

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let mut settings = AppSettings::default();
        settings.agy_path = stub.to_string_lossy().to_string();
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        db.upsert_project(&Project {
            id: "proj-owner-wait".into(),
            name: "owner-wait-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: Some(format!(
                "echo run >> '{}' && sleep 0.4 && echo ok > init_done.txt",
                init_count_file.to_string_lossy()
            )),
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // 1. Dispatch owner A in standby (`Pending`, not yet materialized)
        let owner = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "proj-owner-wait".into(),
                title: "Standby owner".into(),
                prompt: "own worktree".into(),
                isolation: Some("worktree".into()),
                mode: Some("turbo".into()),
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
            })
            .unwrap();

        // 2. Dispatch shared peer B immediately -> B claims MaterializeSharedOwner & starts init_script
        let peer = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "proj-owner-wait".into(),
                title: "Eager shared peer".into(),
                prompt: "share owner worktree".into(),
                isolation: None,
                mode: Some("plan".into()),
                model: None,
                provider: Some("agy".into()),
                attachment_ids: vec![],
                depends_on: vec![],
                allow_mode_escalation: false,
                native_team: false,
                team_id: None,
                member_name: None,
                share_workdir_from_task_id: Some(owner.id.clone()),
                extra_dirs: vec![],
                start_immediately: true,
            })
            .unwrap();

        // Wait briefly so B is mid-init_script, then wake owner A!
        tokio::time::sleep(Duration::from_millis(120)).await;
        orch.send_to_task(&owner.id, "start now".into(), None, None, None, false, vec![])
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let a = db.get_task(&owner.id).unwrap().unwrap();
            let b = db.get_task(&peer.id).unwrap().unwrap();
            if a.status == "done" && b.status == "done" {
                break;
            }
            assert_ne!(a.status, "error", "owner failed: {:?}", a.error_message);
            assert_ne!(b.status, "error", "peer failed: {:?}", b.error_message);
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        let owner_after = db.get_task(&owner.id).unwrap().unwrap();
        let peer_after = db.get_task(&peer.id).unwrap().unwrap();
        assert_eq!(owner_after.status, "done");
        assert_eq!(peer_after.status, "done");
        assert_eq!(
            owner_after.isolation_type, "worktree",
            "owner must keep isolation_type == worktree after waiting on peer materialization"
        );
        assert_eq!(peer_after.isolation_type, "shared");
        assert_eq!(owner_after.workdir, peer_after.workdir);
        assert!(Path::new(&owner_after.workdir).join("init_done.txt").exists());

        // Verify init_script ran strictly ONCE (no concurrent duplicate materialization!)
        let init_runs = std::fs::read_to_string(&init_count_file)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        assert_eq!(
            init_runs, 1,
            "init_script must execute exactly once when owner wakes during peer materialization"
        );

        let expected_pwd = std::fs::canonicalize(&owner_after.workdir)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let cli_lines: Vec<String> = std::fs::read_to_string(&log_file)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(cli_lines.len(), 2);
        for line in &cli_lines {
            assert_eq!(line, &format!("{}|yes", expected_pwd));
        }

        let _ = git::cleanup_worktree(
            &repo_str,
            &owner_after.workdir,
            owner_after.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[test]
    fn test_worktree_fix_title_and_investigation_handoff_helpers() {
        assert_eq!(
            super::build_worktree_fix_title("排查事件丢弃", crate::i18n::Locale::ZhCn),
            "排查事件丢弃 · 修复"
        );
        assert_eq!(
            super::build_worktree_fix_title("修复事件丢弃", crate::i18n::Locale::ZhCn),
            "修复事件丢弃"
        );
        assert_eq!(
            super::build_worktree_fix_title("Audit race condition", crate::i18n::Locale::EnUs),
            "Audit race condition · Fix"
        );

        let src = Task {
            id: "src-1".into(),
            project_id: "p1".into(),
            project_name: "demo".into(),
            title: "排查导出截断".into(),
            prompt: "检查为什么 1800 字被截断".into(),
            status: "done".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: "/tmp/demo".into(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("已定位根因".into()),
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
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };
        let block = super::build_investigation_handoff_context(&src, "根因在 orchestrator.rs");
        assert!(block.contains("<INVESTIGATION_HANDOFF>"));
        assert!(block.contains("排查导出截断"));
        assert!(block.contains("根因在 orchestrator.rs"));
    }

    #[tokio::test]
    async fn test_plan_elevation_in_place_and_promote_to_worktree_e2e() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        struct NoopHost;
        impl crate::host::HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let aux_dir = std::env::temp_dir().join(format!(
            "agent-teams-elev-e2e-aux-{}",
            uuid::Uuid::new_v4()
        ));
        let repo_dir = std::env::temp_dir().join(format!(
            "agent-teams-elev-e2e-repo-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&aux_dir).unwrap();
        std::fs::create_dir_all(&repo_dir).unwrap();

        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&repo_dir)
                .output()
                .expect("run git");
            assert!(out.status.success(), "git {:?} failed", args);
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "hello\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "init"]);

        // Fake agy ACP script that records received prompts & mode changes
        let prompt_log = aux_dir.join("prompts.log");
        let fake_agy = aux_dir.join("fake-agy.sh");
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}\n'
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"sess-elev-1"}}}}\n'
      ;;
    *'"method":"session/load"'*)
      printf '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"sess-elev-1"}}}}\n'
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '%s\n' "$line" >> "{log}"
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "${{id:-3}}"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '%s\n' "$line" >> "{log}"
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"sess-elev-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Fixed and verified"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "${{id:-4}}"
      exit 0
      ;;
  esac
done
"#,
            log = prompt_log.display()
        );
        std::fs::write(&fake_agy, script).unwrap();
        std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o755)).unwrap();

        let db_path = aux_dir.join("test.db");
        let db = std::sync::Arc::new(Database::open(db_path).unwrap());
        let mut settings = db.load_settings().unwrap();
        settings.agy_path = fake_agy.to_string_lossy().to_string();
        settings.default_worker_mode = "auto".to_string();
        db.save_settings(&settings).unwrap();

        let orch = crate::orchestrator::Orchestrator::new(
            std::sync::Arc::clone(&db),
            std::sync::Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let repo_str = repo_dir.to_string_lossy().to_string();
        let proj = Project {
            id: "proj-elev-e2e".into(),
            name: "demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        };
        db.upsert_project(&proj).unwrap();

        let plan_task = Task {
            id: "task-plan-src".into(),
            project_id: proj.id.clone(),
            project_name: proj.name.clone(),
            title: "排查渲染问题".into(),
            prompt: "只读排查为什么列表闪烁".into(),
            status: "done".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: repo_str.clone(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: Some("sess-elev-1".into()),
            latest_step_text: "已完成（只读）".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("已定位到缺失 key 导致重渲染".into()),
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
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };
        db.insert_task(&plan_task).unwrap();

        // 1. Test Master request_task_elevation -> user clicks "upgrade_worktree"
        let elev_wt = orch
            .request_task_elevation(
                &plan_task.id,
                "把排查出来的 key 问题修掉".into(),
                vec![],
            )
            .unwrap();
        assert_eq!(elev_wt.target_mode.as_deref(), Some("auto"));

        orch.resolve_approval(&elev_wt.approval_id, "upgrade_worktree", None, None)
            .unwrap();

        let all_tasks = db.list_tasks(true).unwrap();
        let wt_task = all_tasks
            .iter()
            .find(|t| t.id != plan_task.id)
            .expect("upgrade_worktree must create a new task");
        assert_eq!(wt_task.isolation_type, "worktree");
        assert_eq!(wt_task.mode, "auto");
        assert_eq!(wt_task.prompt, "把排查出来的 key 问题修掉");
        assert!(
            !wt_task.prompt.contains("<INVESTIGATION_HANDOFF>"),
            "persisted task.prompt must stay clean without XML wrappers"
        );

        // Wait for worktree task to finish
        for _ in 0..80 {
            if db.get_task(&wt_task.id).unwrap().unwrap().status == "done" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(db.get_task(&wt_task.id).unwrap().unwrap().status, "done");

        // Verify transient CLI prompt received the investigation handoff context
        let log_content = std::fs::read_to_string(&prompt_log).unwrap();
        assert!(
            log_content.contains("INVESTIGATION_HANDOFF")
                && log_content.contains("已定位到缺失 key 导致重渲染"),
            "CLI worker must receive transient investigation handoff context"
        );

        // 2. Test Master request_task_elevation -> user clicks "upgrade_in_place"
        let elev_in_place = orch
            .request_task_elevation(
                &plan_task.id,
                "直接在原会话里修掉".into(),
                vec![],
            )
            .unwrap();
        orch.resolve_approval(&elev_in_place.approval_id, "upgrade_in_place", None, None)
            .unwrap();

        for _ in 0..80 {
            if db.get_task(&plan_task.id).unwrap().unwrap().status == "done" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let upgraded = db.get_task(&plan_task.id).unwrap().unwrap();
        assert_eq!(upgraded.mode, "auto");
        assert_eq!(upgraded.status, "done");

        let src_events = db.list_task_events(&plan_task.id, 30).unwrap();
        assert!(
            src_events.iter().any(|e| e.event_type == "mode_upgrade"),
            "source task must record clean mode_upgrade milestone events"
        );

        let wt_final = db.get_task(&wt_task.id).unwrap().unwrap();
        let _ = crate::git::cleanup_worktree(
            &repo_str,
            &wt_final.workdir,
            wt_final.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[tokio::test]
    async fn test_queued_task_followups_queue_cancel_merge_and_archive_cleanup() {
        use super::{Arc, Orchestrator, Utc, Uuid};
        let dir = std::env::temp_dir().join(format!("baton-qf-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let host = Arc::new(crate::host::NoopHostBridge);
        let orch = Orchestrator::new(Arc::clone(&db), host, tokio::runtime::Handle::current());

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p-qf".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        db.insert_task(&Task {
            id: "t-qf".into(),
            project_id: "p-qf".into(),
            project_name: "demo".into(),
            title: "long deployment".into(),
            prompt: "deploy".into(),
            status: "running".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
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
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        // Empty message without attachments is rejected
        assert!(orch
            .queue_task_followup("t-qf", "   ".into(), vec![])
            .is_err());

        // Queue 3 follow-ups while running (task status remains untouched `running`)
        let q1 = orch
            .queue_task_followup("t-qf", "第一步：查日志".into(), vec!["att-1".into()])
            .unwrap();
        assert_eq!(q1.len(), 1);
        let q2 = orch
            .queue_task_followup("t-qf", "第二步：顺便跑测试".into(), vec!["att-2".into()])
            .unwrap();
        assert_eq!(q2.len(), 2);
        let q3 = orch
            .queue_task_followup(
                "t-qf",
                "第三步：更新 README".into(),
                vec!["att-1".into(), "att-3".into()],
            )
            .unwrap();
        assert_eq!(q3.len(), 3);
        assert_eq!(db.get_task("t-qf").unwrap().unwrap().status, "running");

        // Cancel middle item
        let after_cancel = orch.cancel_queued_task_followup("t-qf", &q2[1].id);
        assert_eq!(after_cancel.len(), 2);
        assert_eq!(after_cancel[0].message, "第一步：查日志");
        assert_eq!(after_cancel[1].message, "第三步：更新 README");

        // Merge helper combines messages in order and deduplicates attachment IDs
        let (merged_msg, merged_atts) = Orchestrator::merge_queued_items(after_cancel);
        assert_eq!(merged_msg, "第一步：查日志\n\n第三步：更新 README");
        assert_eq!(merged_atts, vec!["att-1".to_string(), "att-3".to_string()]);

        // Archiving task clears any remaining queued followups and blocks new queues
        orch.archive_task("t-qf").unwrap();
        assert!(orch.list_queued_task_followups("t-qf").is_empty());
        assert!(orch
            .queue_task_followup("t-qf", "should fail".into(), vec![])
            .is_err());

        // Interrupting / detaching a worker via detach_and_stop_task_worker MUST emit
        // `task-stream { active: false, text: "" }` so stale live output from a steered
        // run never stays stuck at the bottom of the next turn.
        struct CaptureBridge {
            events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
        }
        impl crate::host::HostBridge for CaptureBridge {
            fn emit_event(&self, event: &str, payload: serde_json::Value) {
                self.events
                    .lock()
                    .unwrap()
                    .push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }
        let capture = Arc::new(CaptureBridge {
            events: std::sync::Mutex::new(Vec::new()),
        });
        let orch2 = Orchestrator::new(
            Arc::clone(&db),
            capture.clone(),
            tokio::runtime::Handle::current(),
        );
        orch2.detach_and_stop_task_worker("t-qf");
        let emitted = capture.events.lock().unwrap().clone();
        assert!(
            emitted.iter().any(|(name, payload)| {
                name == "task-stream"
                    && payload.get("taskId").and_then(|v| v.as_str()) == Some("t-qf")
                    && payload.get("active").and_then(|v| v.as_bool()) == Some(false)
                    && payload.get("text").and_then(|v| v.as_str()) == Some("")
            }),
            "expected detach_and_stop_task_worker to clear live task-stream, got: {:?}",
            emitted
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_rename_task_normalizes_and_persists() {
        use super::MAX_TASK_TITLE_CHARS;
        use crate::db::Database;
        use crate::models::{Project, Task};
        use crate::orchestrator::Orchestrator;
        use chrono::Utc;
        use std::sync::Arc;

        let dir = std::env::temp_dir().join(format!("agent-teams-rename-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let host = Arc::new(crate::host::NoopHostBridge);
        let orch = Orchestrator::new(Arc::clone(&db), host, tokio::runtime::Handle::current());

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p-rename".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        db.insert_task(&Task {
            id: "t-rename".into(),
            project_id: "p-rename".into(),
            project_name: "demo".into(),
            title: "初始标题".into(),
            prompt: "prompt".into(),
            status: "done".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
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
        })
        .unwrap();

        assert!(orch.rename_task("t-rename", "   \n\t  ").is_err());
        assert!(orch.rename_task("non-existent", "New Title").is_err());

        let updated = orch
            .rename_task("t-rename", "  修复 cbdc-tool\n并验证  Stage 11-12  ")
            .unwrap();
        assert_eq!(updated.title, "修复 cbdc-tool 并验证 Stage 11-12");
        assert_eq!(
            db.get_task("t-rename").unwrap().unwrap().title,
            "修复 cbdc-tool 并验证 Stage 11-12"
        );

        let long_title = "a".repeat(MAX_TASK_TITLE_CHARS + 30);
        let capped = orch.rename_task("t-rename", &long_title).unwrap();
        assert_eq!(capped.title.chars().count(), MAX_TASK_TITLE_CHARS);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_build_upstream_results_populates_real_changed_files_and_inherit_workdir_from() {
        use super::{
            can_dispatch_isolated_worktree_fix_without_elevation, TaskDispatchOptions,
        };
        use crate::db::Database;
        use crate::models::{AutonomyLevel, DeliveryPolicy, DispatchTaskInput, Project, Task};
        use crate::orchestrator::Orchestrator;
        use crate::worker::permission::PermissionMode;
        use chrono::Utc;
        use std::process::Command;
        use std::sync::Arc;

        // 1. Verify elevation skip helper security matrix
        assert!(can_dispatch_isolated_worktree_fix_without_elevation(
            AutonomyLevel::HandsFree,
            PermissionMode::Auto,
            true,
            true
        ));
        assert!(can_dispatch_isolated_worktree_fix_without_elevation(
            AutonomyLevel::HandsFree,
            PermissionMode::Turbo,
            true,
            true
        ));
        // NEVER skip for in-place main branch edits!
        assert!(!can_dispatch_isolated_worktree_fix_without_elevation(
            AutonomyLevel::HandsFree,
            PermissionMode::Turbo,
            false,
            true
        ));
        // NEVER skip for Milestone/Supervised or Plan/AcceptEdits or non-end-to-end
        assert!(!can_dispatch_isolated_worktree_fix_without_elevation(
            AutonomyLevel::Milestone,
            PermissionMode::Turbo,
            true,
            true
        ));
        assert!(!can_dispatch_isolated_worktree_fix_without_elevation(
            AutonomyLevel::HandsFree,
            PermissionMode::AcceptEdits,
            true,
            true
        ));
        assert!(!can_dispatch_isolated_worktree_fix_without_elevation(
            AutonomyLevel::HandsFree,
            PermissionMode::Turbo,
            true,
            false
        ));

        // 2. Real temp git repo with an upstream worktree containing both committed & uncommitted changes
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
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&upstream_task).unwrap();

        // 3. build_upstream_results MUST populate real changed_files (both committed + untracked!)
        let upstreams = orch.build_upstream_results(&["task-stage1".to_string()]);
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
                    transient_handoff_prefix: None,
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
                    transient_handoff_prefix: None,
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
