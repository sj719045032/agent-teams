//! Instance-scoped async Git worktree materialization, shared-workdir ownership coordination,
//! and upstream branch worktree inheritance.

use super::TaskService;
use crate::db::Database;
use crate::git;
use crate::guardrails::GuardrailDecision;
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::models::{Task, TaskStatus};
use crate::worker::{WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Debug, Clone)]
pub(super) struct PendingWorktreeSpec {
    pub(super) project_path: String,
    pub(super) plan: git::WorkdirPlan,
    pub(super) init_script: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) enum WorktreeReadyState {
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
struct WorktreePrepState {
    worktrees: HashMap<String, WorktreeEntry>,
    shared_owners: HashMap<String, String>,
}

/// Instance-scoped worktree preparation coordinator owned by [`TaskService`].
///
/// Tracks planned worktrees and shared-workdir ownership strictly per service instance,
/// completely eliminating process-global static registries and `Arc::as_ptr` isolation hacks.
#[derive(Default)]
pub(super) struct WorktreePrepTracker {
    state: Mutex<WorktreePrepState>,
}

impl WorktreePrepTracker {
    pub(super) fn register_planned_worktree(&self, task_id: &str, spec: PendingWorktreeSpec) {
        let mut reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, _rx) = watch::channel(WorktreeReadyState::Pending);
        reg.worktrees.insert(
            task_id.to_string(),
            WorktreeEntry {
                spec: Some(spec),
                preparing_task_id: None,
                preparing_run_id: None,
                tx,
            },
        );
    }

    pub(super) fn register_shared_owner(&self, task_id: &str, owner_task_id: &str) {
        let mut reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        reg.shared_owners
            .insert(task_id.to_string(), owner_task_id.to_string());
    }

    pub(super) fn shared_owner_for(&self, task_id: &str) -> Option<String> {
        let reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        reg.shared_owners.get(task_id).cloned()
    }

    /// Subscribes ONLY to a peer task's actively `Preparing` worktree readiness channel so
    /// cross-repo read-only reviewers wait for in-flight materializations without ever
    /// deadlocking on `Pending` (`Standby`, DAG-blocked, or queued) members.
    pub(super) fn subscribe_worktree_ready(
        &self,
        task_id: &str,
    ) -> Option<watch::Receiver<WorktreeReadyState>> {
        let reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = reg.worktrees.get(task_id)?;
        let cur = entry.tx.borrow().clone();
        if matches!(cur, WorktreeReadyState::Preparing) {
            Some(entry.tx.subscribe())
        } else {
            None
        }
    }

    pub(super) fn cleanup_task(&self, task_id: &str) {
        let mut reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = reg.worktrees.remove(task_id) {
            let _ = entry.tx.send_replace(WorktreeReadyState::Cancelled);
        }
        reg.shared_owners.remove(task_id);
    }

    pub(super) fn mark_state_if_run(
        &self,
        owner_task_id: &str,
        launcher_task_id: &str,
        run_id: u64,
        next_state: WorktreeReadyState,
        clear_spec: bool,
    ) {
        let mut reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = reg.worktrees.get_mut(owner_task_id) {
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

    pub(super) fn try_reclaim_owner_spec_after_cancel(
        &self,
        owner_task_id: &str,
        run_id: u64,
    ) -> Option<PendingWorktreeSpec> {
        let mut reg = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = reg.worktrees.get_mut(owner_task_id)?;
        if matches!(
            &*entry.tx.borrow(),
            WorktreeReadyState::Preparing | WorktreeReadyState::Ready { .. }
        ) {
            return None;
        }
        let spec = entry.spec.clone()?;
        entry.preparing_task_id = Some(owner_task_id.to_string());
        entry.preparing_run_id = Some(run_id);
        let _ = entry.tx.send_replace(WorktreeReadyState::Preparing);
        Some(spec)
    }
}

pub(super) enum WorkerWorkspacePrep {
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

/// Checks whether a local branch `branch_name` exists in `repo_dir`.
pub(super) fn local_git_branch_exists(repo_dir: &str, branch_name: &str) -> bool {
    let ref_name = format!("refs/heads/{}", branch_name.trim());
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(repo_dir)
        .args(["rev-parse", "--verify", &ref_name])
        .env("PATH", crate::shell_env::enriched_path_env_nonblocking())
        .env("GIT_TERMINAL_PROMPT", "0");
    git::run_cmd_with_timeout(cmd, Duration::from_secs(10), "git rev-parse branch")
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Materializes a new isolated worktree branched cleanly from `upstream_branch` when the
/// upstream task's original worktree directory is gone but its git branch still exists.
pub(super) fn create_worktree_from_upstream_branch(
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
        .env("PATH", crate::shell_env::enriched_path_env_nonblocking())
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = git::run_cmd_with_timeout(
        cmd,
        Duration::from_secs(30),
        "git worktree add from upstream",
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(
            "基于上游分支 {} 创建继承 Worktree 失败: {}",
            upstream_branch,
            stderr.trim()
        ));
    }
    let caches_root = git::caches_root_for_worktrees_root(worktrees_root);
    let _ = git::prepare_worktree_shared_caches(project_path, &plan.workdir, &caches_root, None);
    Ok((plan.workdir, new_branch))
}

impl TaskService {
    /// Recreates a fresh isolated worktree from the project's latest `base_branch` when a user
    /// unarchives and continues/resumes a task whose previous worktree was already cleaned
    /// (`isolation_type == "worktree_cleaned"`). Preserves task history & summary without ever
    /// falling back to editing the main repository directory in-place.
    pub(crate) fn ensure_worktree_for_cleaned_task(&self, task: &Task) -> Result<Task> {
        if task.isolation_type != crate::models::ISOLATION_WORKTREE_CLEANED
            || crate::models::is_builtin_workspace_id(&task.project_id)
        {
            return Ok(task.clone());
        }
        let Some(project) = self.db.get_project(&task.project_id)? else {
            return Ok(task.clone());
        };
        if !Path::new(&project.path).exists() || !git::is_git_repo(&project.path) {
            return Ok(task.clone());
        }

        let prepared = {
            let git_lock = self.project_git_lock(&project.id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
            let (main_dir_occupied, occupied_base) =
                self.inspect_main_dir_occupancy_locked(&project, &task.id);
            let plan = git::plan_unified_workdir_in_root(
                &project.path,
                &project.name,
                &task.id,
                &task.title,
                Some(&task.prompt),
                main_dir_occupied,
                occupied_base.as_deref(),
                false,
                &self.worktrees_root,
            )?;
            if plan.isolation_type == crate::models::ISOLATION_MAIN_BRANCH {
                if let Some(ref br) = plan.branch_name {
                    match git::checkout_main_branch_workspace(&project.path, br) {
                        Ok(()) => git::PreparedWorkdir {
                            isolation_type: crate::models::ISOLATION_MAIN_BRANCH.to_string(),
                            workdir: plan.workdir,
                            branch_name: plan.branch_name,
                            base_branch: plan.base_branch,
                            init_warning: None,
                        },
                        Err(_) => git::recreate_worktree_from_base_in_root(
                            &project.path,
                            &project.name,
                            &task.id,
                            &task.title,
                            Some(&task.prompt),
                            task.base_branch.as_deref(),
                            &self.worktrees_root,
                        )?,
                    }
                } else {
                    git::recreate_worktree_from_base_in_root(
                        &project.path,
                        &project.name,
                        &task.id,
                        &task.title,
                        Some(&task.prompt),
                        task.base_branch.as_deref(),
                        &self.worktrees_root,
                    )?
                }
            } else {
                git::recreate_worktree_from_base_in_root(
                    &project.path,
                    &project.name,
                    &task.id,
                    &task.title,
                    Some(&task.prompt),
                    task.base_branch.as_deref(),
                    &self.worktrees_root,
                )?
            }
        };

        if prepared.isolation_type == crate::models::ISOLATION_WORKTREE {
            let cache_report = git::prepare_worktree_shared_caches(
                &project.path,
                &prepared.workdir,
                self.db.caches_root(),
                None,
            );

            if let Some(script) = project
                .init_script
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let allowed = matches!(
                    self.diagnostics_service.evaluate_command_guardrail(
                        Some(&task.id),
                        Some(&project.id),
                        "init_script",
                        script,
                        Path::new(&project.path),
                    ),
                    GuardrailDecision::Allow
                );
                if allowed {
                    if let Some(warn_msg) = git::run_worktree_init_script_with_env(
                        script,
                        &prepared.workdir,
                        &project.path,
                        Duration::from_secs(60),
                        None,
                        Some(&cache_report.injected_env),
                    ) {
                        logging::warn(
                            "worktree-restore",
                            &format!("重建 Worktree 后执行 init_script 告警: {}", warn_msg),
                        );
                    }
                }
            }
        }

        self.db.update_task_workspace(
            &task.id,
            &prepared.isolation_type,
            &prepared.workdir,
            prepared.branch_name.as_deref(),
            prepared.base_branch.as_deref(),
        )?;
        let _ = self.db.update_task_pr_url(&task.id, None);
        let _ = self.db.clear_task_conversation_id(&task.id);
        let _ = self.db.update_task_diff_stats(&task.id, 0, 0, 0);
        let _ = self.db.reset_task_workspace_baseline(&task.id);

        let restored_note = if prepared.isolation_type == crate::models::ISOLATION_MAIN_BRANCH {
            format!(
                "已基于最新 {} 在主目录切出新特性分支 {}，继续沿用任务上下文执行。",
                prepared.base_branch.as_deref().unwrap_or("HEAD"),
                prepared.branch_name.as_deref().unwrap_or("feature")
            )
        } else {
            format!(
                "已基于最新 {} 重建独立 Worktree 分支 {}，继续沿用任务上下文执行。",
                prepared.base_branch.as_deref().unwrap_or("HEAD"),
                prepared.branch_name.as_deref().unwrap_or("worktree")
            )
        };
        if let Ok(ev) = self.db.append_task_event(
            &task.id,
            "worktree_restored",
            None,
            None,
            &restored_note,
        ) {
            self.emit_event("task-event", ev);
        }
        self.emit_task_updated(&task.id);

        Ok(self
            .db
            .get_task(&task.id)?
            .unwrap_or_else(|| task.clone()))
    }

    pub(super) fn find_shared_workdir_owner_id(&self, task: &Task) -> Option<String> {
        if let Some(owner_id) = self.worktree_prep.shared_owner_for(&task.id) {
            return Some(owner_id);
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
                        && other.owns_feature_branch_workspace()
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
    pub(super) fn sync_shared_workdir_from_owner(&self, task_id: &str) -> Result<()> {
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
                match self.diagnostics_service.evaluate_command_guardrail(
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
        let base_branch = task.base_branch.clone().or_else(|| {
            git::detect_baseline_branch(&project.path)
                .or_else(|| Some(git::detect_default_base_branch(&project.path)))
        });
        let start_point = base_branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty() && !b.starts_with('-') && git::branch_exists(&project.path, b))
            .map(str::to_string);
        Some(PendingWorktreeSpec {
            project_path: project.path,
            plan: git::WorkdirPlan {
                isolation_type: "worktree".to_string(),
                workdir: task.workdir.clone(),
                branch_name,
                base_branch,
                start_point,
                needs_materialization: true,
            },
            init_script: effective_init_script,
        })
    }

    pub(super) fn claim_workspace_prep(&self, task: &Task, run_id: u64) -> WorkerWorkspacePrep {
        if task.isolation_type == "worktree" {
            {
                let mut reg = self
                    .worktree_prep
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = reg.worktrees.get_mut(&task.id) {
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
                    let mut reg = self
                        .worktree_prep
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let (tx, _rx) = watch::channel(WorktreeReadyState::Preparing);
                    reg.worktrees.insert(
                        task.id.clone(),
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
                let mut reg = self
                    .worktree_prep
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = reg.worktrees.get_mut(&owner_id) {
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
                        let mut reg = self
                            .worktree_prep
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let (tx, _rx) = watch::channel(WorktreeReadyState::Preparing);
                        reg.worktrees.insert(
                            owner_id.clone(),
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
}

/// Runs `git worktree add` (under `project_git_lock`) + optional `init_script` (lock-free,
/// cancellable) asynchronously on Tokio's blocking pool right before spawning the interactive CLI.
/// Persists finalized workspace metadata to SQLite via `db.update_task_workspace`, emits
/// `task-updated` / `task-event`, broadcasts readiness to any waiting shared-workdir peers,
/// and guarantees clean cancellation/error rollback via `WorkerEvent::Stopped` / `Error`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_async_worktree_materialization(
    worktree_prep: Arc<WorktreePrepTracker>,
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
        worktree_prep.mark_state_if_run(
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
    let caches_root_bg = db.caches_root().to_path_buf();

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

        let cache_report = git::prepare_worktree_shared_caches(
            &spec_bg.project_path,
            &prepared.workdir,
            &caches_root_bg,
            Some(&cancel_flag_bg),
        );

        if cancel_flag_bg.load(Ordering::SeqCst) {
            return Err(anyhow!("__WORKTREE_PREP_CANCELLED__"));
        }

        if let Some(ref script) = spec_bg.init_script {
            prepared.init_warning = git::run_worktree_init_script_with_env(
                script,
                &prepared.workdir,
                &spec_bg.project_path,
                Duration::from_secs(60),
                Some(&cancel_flag_bg),
                Some(&cache_report.injected_env),
            );
        }
        Ok(prepared)
    });

    let outcome = tokio::select! {
        biased;
        _ = &mut *cancel_rx => {
            cancel_flag.store(true, Ordering::SeqCst);
            let _ = blocking_handle.await;
            abort_materialization_on_cancel(
                &worktree_prep,
                &created_new_dir,
                &workers,
                &db,
                &owner_task_id,
                &launcher_task_id,
                run_id,
                &spec,
                &git_lock,
                tx,
            )
            .await;
            return None;
        }
        res = &mut blocking_handle => res,
    };

    let prepared = match outcome {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            let msg = e.to_string();
            if cancel_flag.load(Ordering::SeqCst) || msg == "__WORKTREE_PREP_CANCELLED__" {
                abort_materialization_on_cancel(
                    &worktree_prep,
                    &created_new_dir,
                    &workers,
                    &db,
                    &owner_task_id,
                    &launcher_task_id,
                    run_id,
                    &spec,
                    &git_lock,
                    tx,
                )
                .await;
                return None;
            }
            worktree_prep.mark_state_if_run(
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
            worktree_prep.mark_state_if_run(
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
        abort_materialization_on_cancel(
            &worktree_prep,
            &created_new_dir,
            &workers,
            &db,
            &owner_task_id,
            &launcher_task_id,
            run_id,
            &spec,
            &git_lock,
            tx,
        )
        .await;
        return None;
    }

    Some(finalize_materialized_worktree_metadata(
        &worktree_prep,
        &db,
        host.as_ref(),
        &owner_task_id,
        &launcher_task_id,
        run_id,
        prepared,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn abort_materialization_on_cancel(
    worktree_prep: &WorktreePrepTracker,
    created_new_dir: &AtomicBool,
    workers: &WorkerPool,
    db: &Database,
    owner_task_id: &str,
    launcher_task_id: &str,
    run_id: u64,
    spec: &PendingWorktreeSpec,
    git_lock: &Arc<Mutex<()>>,
    tx: &mpsc::UnboundedSender<WorkerEvent>,
) {
    if let Some(clean_handle) = cleanup_cancelled_new_worktree(
        created_new_dir,
        workers,
        db,
        owner_task_id,
        launcher_task_id,
        run_id,
        spec,
        git_lock,
    ) {
        let _ = clean_handle.await;
    }
    worktree_prep.mark_state_if_run(
        owner_task_id,
        launcher_task_id,
        run_id,
        WorktreeReadyState::Cancelled,
        false,
    );
    let _ = tx.send(WorkerEvent::Stopped {
        task_id: launcher_task_id.to_string(),
        run_id,
    });
}

#[allow(clippy::too_many_arguments)]
fn cleanup_cancelled_new_worktree(
    created_new_dir: &AtomicBool,
    workers: &WorkerPool,
    db: &Database,
    owner_task_id: &str,
    launcher_task_id: &str,
    run_id: u64,
    spec: &PendingWorktreeSpec,
    git_lock: &Arc<Mutex<()>>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !created_new_dir.load(Ordering::SeqCst) {
        return None;
    }
    // Only remove a brand-new worktree if no newer run has taken over this task.
    let safe_to_clean = workers.is_current_run(launcher_task_id, run_id)
        || db
            .get_task(owner_task_id)
            .ok()
            .flatten()
            .map(|t| t.has_status(TaskStatus::Archived))
            .unwrap_or(true);
    if !safe_to_clean {
        return None;
    }
    let proj = spec.project_path.clone();
    let wt = spec.plan.workdir.clone();
    let br = spec.plan.branch_name.clone();
    let lock = Arc::clone(git_lock);
    Some(tokio::task::spawn_blocking(move || {
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = git::cleanup_worktree(&proj, &wt, br.as_deref(), true);
    }))
}

fn finalize_materialized_worktree_metadata(
    worktree_prep: &WorktreePrepTracker,
    db: &Database,
    host: &dyn HostBridge,
    owner_task_id: &str,
    launcher_task_id: &str,
    run_id: u64,
    prepared: git::PreparedWorkdir,
) -> String {
    if let Err(e) = db.update_task_workspace(
        owner_task_id,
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
            launcher_task_id,
            "shared",
            &prepared.workdir,
            prepared.branch_name.as_deref(),
            prepared.base_branch.as_deref(),
        );
    }

    if let Some(warn_msg) = prepared.init_warning {
        if let Ok(ev) = db.append_task_event(
            owner_task_id,
            TaskStatus::WaitingInput.as_str(),
            None,
            None,
            &format!("Worktree 初始化脚本警告：{}", warn_msg),
        ) {
            emit_serialized(host, "task-event", &ev);
        }
    }

    if let Ok(Some(updated_owner)) = db.get_task(owner_task_id) {
        emit_serialized(host, "task-updated", &updated_owner);
    }
    if owner_task_id != launcher_task_id {
        if let Ok(Some(updated_launcher)) = db.get_task(launcher_task_id) {
            emit_serialized(host, "task-updated", &updated_launcher);
        }
    }

    let workdir = prepared.workdir.clone();
    worktree_prep.mark_state_if_run(
        owner_task_id,
        launcher_task_id,
        run_id,
        WorktreeReadyState::Ready {
            workdir: prepared.workdir,
            branch_name: prepared.branch_name,
            base_branch: prepared.base_branch,
        },
        true,
    );

    workdir
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AppSettings, DispatchTaskInput, Project};
    use crate::orchestrator::Orchestrator;

    #[test]
    fn test_worktree_prep_tracker_is_strictly_instance_scoped() {
        use crate::git::WorkdirPlan;

        let tracker_a = WorktreePrepTracker::default();
        let tracker_b = WorktreePrepTracker::default();

        tracker_a.register_planned_worktree(
            "same-task-id",
            PendingWorktreeSpec {
                project_path: "/tmp/repo-a".to_string(),
                plan: WorkdirPlan {
                    isolation_type: "worktree".to_string(),
                    workdir: "/tmp/wt-a".to_string(),
                    branch_name: Some("feat/a".to_string()),
                    base_branch: Some("main".to_string()),
                    start_point: None,
                    needs_materialization: true,
                },
                init_script: None,
            },
        );
        tracker_a.register_shared_owner("peer-task", "owner-a");
        tracker_b.register_shared_owner("peer-task", "owner-b");

        assert_eq!(
            tracker_a.shared_owner_for("peer-task").as_deref(),
            Some("owner-a")
        );
        assert_eq!(
            tracker_b.shared_owner_for("peer-task").as_deref(),
            Some("owner-b")
        );

        // Cleaning up tracker_a MUST NOT affect tracker_b's state for the same task IDs
        tracker_a.cleanup_task("same-task-id");
        tracker_a.cleanup_task("peer-task");
        assert_eq!(tracker_a.shared_owner_for("peer-task"), None);
        assert_eq!(
            tracker_b.shared_owner_for("peer-task").as_deref(),
            Some("owner-b")
        );
    }

    #[cfg(unix)]
    fn write_mock_agy_acp_script(
        dir: &std::path::Path,
        log_file: &std::path::Path,
    ) -> std::path::PathBuf {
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
        use std::time::Instant;

        struct RecordingHost(Arc<Mutex<Vec<String>>>);
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, _payload: serde_json::Value) {
                self.0.lock().unwrap().push(event.to_string());
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-async-wt");
        let aux_dir = std::env::temp_dir().join(format!(
            "agent-teams-async-wt-aux-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let log_file = aux_dir.join("cli.log");
        let stub = write_mock_agy_acp_script(&aux_dir, &log_file);

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let settings = AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();

        let events = Arc::new(Mutex::new(Vec::new()));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost(Arc::clone(&events))),
            tokio::runtime::Handle::current(),
        );

        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        // Dirty main directory so unified allocator backs off to async worktree materialization
        std::fs::write(repo_dir.join("main_dirty.tmp"), "trigger worktree backoff\n").unwrap();
        db.upsert_project(&Project {
            id: "proj-async-wt".into(),
            name: "async-wt-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: Some(
                "sleep 0.35 && echo ok > init_done.txt && echo warn_detail >&2 && exit 2".into(),
            ),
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
            task_events.iter().any(|ev| {
                ev.event_type == "waiting_input" && ev.content.contains("Worktree 初始化脚本警告")
            }),
            "expected init_script warning event, got: {:?}",
            task_events
        );
        assert!(
            events.lock().unwrap().iter().any(|e| e == "task-updated"),
            "expected task-updated event after async worktree materialization"
        );
        assert_eq!(orch.scheduler.snapshot().running_count, 0);

        let _ = git::cleanup_worktree(
            &repo_str,
            &final_task.workdir,
            final_task.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_async_worktree_failure_releases_scheduler_slot_and_marks_error() {
        use std::process::Command;
        use std::time::Instant;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-wt-fail");
        let aux_dir = std::env::temp_dir().join(format!(
            "agent-teams-wt-fail-aux-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let stub = write_mock_agy_acp_script(&aux_dir, &aux_dir.join("cli.log"));

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let settings = AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        // Dirty main directory so unified allocator backs off to async worktree materialization
        std::fs::write(repo_dir.join("main_dirty.tmp"), "trigger worktree backoff\n").unwrap();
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
        use std::time::Instant;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-wt-cancel");
        let aux_dir = std::env::temp_dir().join(format!(
            "agent-teams-wt-cancel-aux-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let stub = write_mock_agy_acp_script(&aux_dir, &aux_dir.join("cli.log"));

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let settings = AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        // Dirty main directory so unified allocator backs off to async worktree materialization
        std::fs::write(repo_dir.join("main_dirty.tmp"), "trigger worktree backoff\n").unwrap();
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
        use std::time::Instant;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-owner-wait");
        let aux_dir = std::env::temp_dir().join(format!(
            "agent-teams-owner-wait-aux-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let log_file = aux_dir.join("cli.log");
        let init_count_file = aux_dir.join("init_count.log");
        let stub = write_mock_agy_acp_script(&aux_dir, &log_file);

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let settings = AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        // Dirty main directory so unified allocator backs off to async worktree materialization
        std::fs::write(repo_dir.join("main_dirty.tmp"), "trigger worktree backoff\n").unwrap();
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
        assert!(Path::new(&owner_after.workdir)
            .join("init_done.txt")
            .exists());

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

    #[cfg(unix)]
    #[tokio::test]
    async fn test_async_worktree_hydrates_node_modules_and_injects_shared_cargo_target_dir() {
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;
        use std::time::Instant;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = init_temp_git_repo("agent-teams-wt-cache-e2e");
        let aux_dir = std::env::temp_dir().join(format!(
            "agent-teams-wt-cache-e2e-aux-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

        // Turn temp git repo into a Rust + Node project with gitignored node_modules
        std::fs::write(repo_dir.join(".gitignore"), "node_modules/\ntarget/\n").unwrap();
        std::fs::write(repo_dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(
            repo_dir.join("package.json"),
            r#"{"name":"demo","dependencies":{"tiny":"1.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(repo_dir.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "add rust and node manifests"]);

        // Populate untracked main-repo node_modules + a dirty marker so unified allocator backs off to worktree
        std::fs::create_dir_all(repo_dir.join("node_modules/tiny")).unwrap();
        std::fs::write(
            repo_dir.join("node_modules/tiny/index.js"),
            "export const ok = true;\n",
        )
        .unwrap();
        std::fs::write(repo_dir.join("main_dirty.tmp"), "trigger worktree backoff\n").unwrap();

        // Stub agy ACP binary that records CARGO_TARGET_DIR, BATON_WORKTREE_CACHE_DIR, and node_modules presence
        let env_log = aux_dir.join("worker_env.log");
        let stub = aux_dir.join("mock-agy-cache.sh");
        let body = format!(
            r#"#!/bin/sh
LOG="{}"
HAS_NM="no"
if [ -f "$PWD/node_modules/tiny/index.js" ]; then
  HAS_NM="yes"
fi
printf '%s|%s|%s|%s\n' "$PWD" "$HAS_NM" "$CARGO_TARGET_DIR" "$BATON_WORKTREE_CACHE_DIR" >> "$LOG"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"mock-cache-sess"}}}}\n' "$id"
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
            env_log.to_string_lossy()
        );
        std::fs::write(&stub, body).unwrap();
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let settings = AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let init_env_log = aux_dir.join("init_env.log");
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-wt-cache".into(),
            name: "wt-cache-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: Some(format!(
                "printf '%s' \"$CARGO_TARGET_DIR\" > '{}'",
                init_env_log.to_string_lossy()
            )),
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
                project_id: "proj-wt-cache".into(),
                title: "Cache hydration test".into(),
                prompt: "verify shared caches".into(),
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

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut final_task = task.clone();
        while Instant::now() < deadline {
            if let Ok(Some(cur)) = db.get_task(&task.id) {
                final_task = cur;
                if final_task.status == "done" || final_task.status == "error" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        assert_eq!(
            final_task.status, "done",
            "expected done, got status={} err={:?}",
            final_task.status, final_task.error_message
        );

        let expected_cargo_target = git::project_cargo_target_dir(db.caches_root(), &repo_dir);
        let expected_cache_dir = git::project_cache_dir(db.caches_root(), &repo_dir);
        let log_text = std::fs::read_to_string(&env_log).unwrap();
        let parts: Vec<&str> = log_text.trim().split('|').collect();
        assert_eq!(parts.len(), 4, "unexpected worker env log: {}", log_text);
        assert_eq!(parts[1], "yes", "worktree must have hydrated node_modules");
        // Respect ambient CARGO_TARGET_DIR if set in test runner env; otherwise must match shared dir
        if std::env::var("CARGO_TARGET_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .is_none()
        {
            assert_eq!(PathBuf::from(parts[2]), expected_cargo_target);
            assert_eq!(
                PathBuf::from(std::fs::read_to_string(&init_env_log).unwrap().trim()),
                expected_cargo_target
            );
        }
        assert_eq!(PathBuf::from(parts[3]), expected_cache_dir);
        assert!(
            !git::is_dirty(&final_task.workdir),
            "hydrated node_modules must never dirty git status"
        );

        // Deleting the project cleans up both the clean worktree and its shared build cache dir
        orch.delete_project("proj-wt-cache").unwrap();
        assert!(
            !expected_cache_dir.exists(),
            "deleting project must reclaim its per-project build cache directory"
        );
        // Main repo node_modules MUST remain intact!
        assert!(repo_dir.join("node_modules/tiny/index.js").is_file());

        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[tokio::test]
    async fn test_reconstruct_worktree_spec_preserves_baseline_start_point_against_main_branch_occupant() {
        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-reconstruct-sp-{}",
            uuid::Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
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

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        db.upsert_project(&Project {
            id: "proj-sp".into(),
            name: "sp-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        })
        .unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        let mk_input = |title: &str| DispatchTaskInput {
            project_id: "proj-sp".into(),
            title: title.into(),
            prompt: title.into(),
            isolation: None,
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
        };

        // 1. Task 1 occupies main directory on its feature branch and commits a file there
        let t1 = orch.dispatch_task(mk_input("Task one on main")).unwrap();
        assert_eq!(t1.isolation_type, crate::models::ISOLATION_MAIN_BRANCH);
        std::fs::write(repo_dir.join("task1_only.txt"), "do not leak\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "feat: task1 only"]);

        // 2. Task 2 (standby / deferred) backs off to isolated `worktree` anchored to `main`
        let t2 = orch.dispatch_task(mk_input("Task two deferred")).unwrap();
        assert_eq!(t2.isolation_type, crate::models::ISOLATION_WORKTREE);
        assert_eq!(t2.base_branch.as_deref(), Some("main"));

        // Simulate app restart by reconstructing worktree spec solely from DB task record
        let spec = orch
            .task_service
            .reconstruct_worktree_spec(&t2)
            .expect("reconstruct_worktree_spec must return a spec");
        assert_eq!(
            spec.plan.start_point.as_deref(),
            Some("main"),
            "reconstructed worktree spec must preserve baseline start_point"
        );

        let wt = git::create_worktree_dir(&repo_str, &spec.plan).unwrap();
        assert!(
            !Path::new(&wt.workdir).join("task1_only.txt").exists(),
            "delayed/restarted worktree MUST NOT branch off Task 1's occupied main-dir feature branch"
        );

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true);
        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
