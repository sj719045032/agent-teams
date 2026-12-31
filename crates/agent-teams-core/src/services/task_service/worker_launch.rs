//! Interactive worker process spawning, provider/model resolution, and pre-launch workspace
//! preparation handoff.

use super::worktree_prep::{
    run_async_worktree_materialization, WorkerWorkspacePrep, WorktreePrepTracker,
    WorktreeReadyState,
};
use super::TaskService;
use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{normalize_provider_id, AppSettings, Task};
use crate::services::task_context_service::inject_transient_block_preserving_slash;
use crate::services::team_service::{
    build_team_peer_extra_dirs_for_db, refresh_transient_team_context_in_prompt,
};
use crate::worker::interactive::{run_interactive_worker, InteractiveWorkerRequest};
use crate::worker::permission::{PermissionMode, WorkspaceWritePolicy};
use crate::worker::provider::{select_program_binary, AgentCliKind};
use crate::worker::{WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, watch};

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

impl TaskService {
    fn resolve_worker_binary_path(
        &self,
        provider_id: &str,
        settings: &AppSettings,
    ) -> Result<String> {
        let provider_kind = AgentCliKind::from_id(provider_id);
        // Validate provider & binary BEFORE registering a new run in WorkerPool so a
        // validation error never leaks a dangling RunningEntry or cancels an unrelated run.
        if matches!(provider_kind, AgentCliKind::Custom(_)) {
            return Err(anyhow!(
                "暂不支持自定义非交互 CLI Provider「{}」，请使用内置交互引擎（agy / claude / codex）",
                provider_id
            ));
        }

        let custom_paths = self.settings_service.effective_provider_paths(settings);
        if provider_kind == AgentCliKind::Agy {
            Ok(custom_paths
                .get("agy")
                .cloned()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| settings.agy_path.clone()))
        } else {
            let provider = self
                .provider_registry
                .resolve_provider(Some(provider_id), &custom_paths)
                .ok_or_else(|| anyhow!("找不到已注册的 CLI Provider: {}", provider_id))?;
            let override_path = custom_paths
                .get(provider.id())
                .map(|s| s.as_str())
                .filter(|s| !s.trim().is_empty());
            Ok(select_program_binary(
                override_path,
                &provider.default_binary_candidates(),
                provider.id(),
            ))
        }
    }

    pub(super) fn spawn_worker_run(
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
        let binary_path = self.resolve_worker_binary_path(&provider_id, &settings)?;

        let tx = self.worker_event_tx.clone();
        let workers = Arc::clone(&self.workers);
        let perm_mode = PermissionMode::parse(&task.mode);
        let effective_perm_mode = if force_skip_permissions {
            PermissionMode::Turbo
        } else {
            perm_mode
        };

        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        // Allocates a fresh run_id and cancels any older run cleanly without race clobbering
        let run_id = self.workers.start_new_run(task.id.clone(), cancel_tx);
        self.record_task_run_started(&task.id);

        let workspace_prep = self.claim_workspace_prep(task, run_id);

        let (team_mcp_url, mut extra_dirs) = if let Some(ref tid) = task.team_id {
            (
                self.team_mcp_url_for_task(tid, &task.id),
                build_team_peer_extra_dirs_for_db(&self.db, tid, &task.id, &task.workdir),
            )
        } else {
            (None, vec![])
        };

        // Single authoritative runtime injection point for `<UPSTREAM_HANDOFF>` (`Events != Prompts`):
        // runs on every cold launch (`agy_conversation_id.is_none()`), covering standalone tasks,
        // promoted DAG dependents, restarted queued tasks, standby team members woken by `@mention`,
        // and cross-engine cold restarts — without ever polluting persisted `tasks.prompt` or `task_events`.
        let mut context_extra_dirs: Vec<String> = Vec::new();
        let prompt_with_upstream =
            if task.agy_conversation_id.is_none() && !prompt.contains("<UPSTREAM_HANDOFF>") {
                if let Some(injection) = self
                    .task_context_service
                    .build_transient_handoff_for_task(&task.id)
                {
                    for dir in injection.extra_read_only_dirs {
                        if !context_extra_dirs.contains(&dir) {
                            context_extra_dirs.push(dir.clone());
                        }
                        if !extra_dirs.contains(&dir) {
                            extra_dirs.push(dir);
                        }
                    }
                    inject_transient_block_preserving_slash(&prompt, &injection.handoff_block)
                } else {
                    prompt
                }
            } else {
                prompt
            };

        let bound_project = self.db.get_project(&task.project_id).ok().flatten();
        let registered_projects = self.db.list_projects().unwrap_or_default();
        let mut write_policy = WorkspaceWritePolicy::for_task(
            task,
            bound_project.as_ref(),
            &registered_projects,
        );
        for ro_dir in &context_extra_dirs {
            write_policy.protect_read_only_dir(ro_dir);
        }
        let runtime_prompt = if let Some(guidance) = write_policy.transient_runtime_guidance() {
            inject_transient_block_preserving_slash(&prompt_with_upstream, &guidance)
        } else {
            prompt_with_upstream
        };

        let mut interactive_req = InteractiveWorkerRequest {
            task_id: task.id.clone(),
            run_id,
            project_name: task.project_name.clone(),
            task_title: task.title.clone(),
            provider_id,
            binary_path,
            workdir: task.workdir.clone(),
            prompt: runtime_prompt,
            mode: effective_perm_mode,
            model: effective_model,
            session_id: task.agy_conversation_id.clone(),
            attachment_paths,
            extra_dirs,
            mcp_url: team_mcp_url,
            native_team,
            write_policy,
            extra_env: BTreeMap::new(),
        };
        let cache_project_path = bound_project
            .as_ref()
            .filter(|p| !p.is_builtin_workspace() && !p.path.trim().is_empty())
            .map(|p| p.path.clone());
        let approvals = Arc::clone(&self.approvals);
        let db = Arc::clone(&self.db);
        let host = Arc::clone(&self.host);
        let git_lock = self.project_git_lock(&task.project_id);
        let worktree_prep = Arc::clone(&self.worktree_prep);
        let team_id_owned = task.team_id.clone();
        let member_name_owned = task.member_name.clone();
        let mounted_task_ids = task.mounted_task_ids.clone();

        self.runtime.spawn(async move {
            let ready = prepare_worker_workspace_before_launch(
                workspace_prep,
                &mut interactive_req,
                run_id,
                Arc::clone(&worktree_prep),
                Arc::clone(&db),
                host,
                git_lock,
                Arc::clone(&workers),
                &tx,
                &mut cancel_rx,
            )
            .await;
            if !ready {
                return;
            }
            if !mounted_task_ids.is_empty() {
                if !await_mounted_worktrees_before_launch(
                    &mounted_task_ids,
                    &worktree_prep,
                    &interactive_req.task_id,
                    run_id,
                    &tx,
                    &mut cancel_rx,
                )
                .await
                {
                    return;
                }
                if let Some(ref tid) = team_id_owned {
                    let mut refreshed_extra_dirs = build_team_peer_extra_dirs_for_db(
                        &db,
                        tid,
                        &interactive_req.task_id,
                        &interactive_req.workdir,
                    );
                    for dir in &context_extra_dirs {
                        if !refreshed_extra_dirs.contains(dir) {
                            refreshed_extra_dirs.push(dir.clone());
                        }
                    }
                    interactive_req.extra_dirs = refreshed_extra_dirs;
                    interactive_req.prompt = refresh_transient_team_context_in_prompt(
                        &interactive_req.prompt,
                        &db,
                        tid,
                        &interactive_req.task_id,
                        &member_name_owned,
                        &interactive_req.extra_dirs,
                    );
                }
            }
            if !interactive_req.write_policy.is_read_only_locked() {
                if let Some(proj_path) = cache_project_path.clone() {
                    let resolved_shell = crate::shell_env::resolved_shell_env_async().await;
                    let workdir_owned = interactive_req.workdir.clone();
                    let caches_root_owned = db.caches_root().to_path_buf();
                    let shell_extra_env = resolved_shell.extra_env.clone();
                    let cache_env = tokio::task::spawn_blocking(move || {
                        git::build_worktree_build_env(
                            Path::new(&proj_path),
                            Path::new(&workdir_owned),
                            &caches_root_owned,
                            Some(&shell_extra_env),
                        )
                    })
                    .await
                    .unwrap_or_default();
                    interactive_req.extra_env.extend(cache_env);
                }
            }
            if !capture_task_workspace_baseline_if_absent(
                &db,
                &workers,
                &interactive_req.task_id,
                run_id,
                &interactive_req.workdir,
            )
            .await
            {
                return;
            }
            run_interactive_worker(interactive_req, tx, workers, approvals, cancel_rx).await;
        });
        Ok(())
    }
}

/// Captures a non-mutating Git workspace baseline (`HEAD` + working-tree hash) right after
/// workspace preparation completes and before the worker CLI spawns, so post-task diffing and
/// deterministic verification gating only fire when this task produces new workspace mutations.
///
/// Fail-Closed invariants (`AGENTS.md §1.2, §1.5`):
/// - Only eligible when `task.tracks_code_diff()`, no baseline is recorded yet,
///   `!workspace_mutated`, `diff_* == 0`, and `verify_retries_used == 0`.
/// - If a task has no baseline yet already has prior diff/retry activity, marks it
///   `workspace_mutated = true` without snapshotting so unverified edits can never be absorbed
///   into a fresh baseline.
/// - If snapshotting fails (e.g. git lock/timeout), immediately marks `workspace_mutated = true`
///   so subsequent retries/resumes stay Fail-Closed instead of capturing a dirty baseline.
///
/// Returns `false` if this run was cancelled or superseded while capturing the baseline.
async fn capture_task_workspace_baseline_if_absent(
    db: &Arc<Database>,
    workers: &Arc<WorkerPool>,
    task_id: &str,
    run_id: u64,
    workdir: &str,
) -> bool {
    if !workers.is_current_run(task_id, run_id) {
        return false;
    }
    let Some(task) = db.get_task(task_id).ok().flatten() else {
        return workers.is_current_run(task_id, run_id);
    };
    if !task.tracks_code_diff() {
        return workers.is_current_run(task_id, run_id);
    }

    let has_baseline = db
        .get_task_workspace_baseline(task_id)
        .ok()
        .flatten()
        .is_some();
    if has_baseline {
        return workers.is_current_run(task_id, run_id);
    }

    let already_mutated = db.is_task_workspace_mutated(task_id).unwrap_or(true);
    let has_prior_activity = task.diff_files_count != 0
        || task.diff_additions != 0
        || task.diff_deletions != 0
        || task.verify_retries_used > 0;
    if already_mutated || has_prior_activity {
        if !already_mutated {
            let _ = db.mark_task_workspace_mutated(task_id, true);
        }
        return workers.is_current_run(task_id, run_id);
    }

    let workdir_owned = workdir.to_string();
    let baseline_opt = tokio::task::spawn_blocking(move || {
        git::snapshot_workspace_baseline(Path::new(&workdir_owned)).ok()
    })
    .await
    .ok()
    .flatten();

    if !workers.is_current_run(task_id, run_id) {
        return false;
    }
    if let Some(baseline) = baseline_opt {
        let _ = db.set_task_workspace_baseline_if_absent(task_id, &baseline);
    } else {
        // Snapshot failed (e.g., transient git lock/timeout or non-git dir): mark Fail-Closed
        // so later retries or follow-ups never snapshot an already-modified workspace as clean.
        let _ = db.mark_task_workspace_mutated(task_id, true);
    }
    true
}

/// Waits for all explicitly mounted peer worktrees (e.g. for a cross-repo read-only reviewer)
/// to finish materializing before assembling final `extra_dirs`, respecting task cancellation.
async fn await_mounted_worktrees_before_launch(
    mounted_task_ids: &[String],
    worktree_prep: &Arc<WorktreePrepTracker>,
    self_task_id: &str,
    run_id: u64,
    tx: &mpsc::UnboundedSender<WorkerEvent>,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> bool {
    let mut receivers: Vec<watch::Receiver<WorktreeReadyState>> = mounted_task_ids
        .iter()
        .filter_map(|id| worktree_prep.subscribe_worktree_ready(id))
        .collect();
    if receivers.is_empty() {
        return true;
    }

    let _ = tx.send(WorkerEvent::Preview {
        task_id: self_task_id.to_string(),
        run_id,
        summary_text: "等待已挂载成员的隔离工作区就绪...".to_string(),
        step_kind: crate::models::STEP_KIND_STEP.to_string(),
        total_tokens: None,
    });

    for rx in &mut receivers {
        loop {
            let state = rx.borrow_and_update().clone();
            match state {
                WorktreeReadyState::Preparing => {
                    tokio::select! {
                        biased;
                        _ = &mut *cancel_rx => {
                            let _ = tx.send(WorkerEvent::Stopped {
                                task_id: self_task_id.to_string(),
                                run_id,
                            });
                            return false;
                        }
                        changed = rx.changed() => {
                            if changed.is_err() {
                                break;
                            }
                        }
                    }
                }
                WorktreeReadyState::Pending
                | WorktreeReadyState::Ready { .. }
                | WorktreeReadyState::Failed(_)
                | WorktreeReadyState::Cancelled => break,
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
async fn prepare_worker_workspace_before_launch(
    workspace_prep: WorkerWorkspacePrep,
    interactive_req: &mut InteractiveWorkerRequest,
    run_id: u64,
    worktree_prep: Arc<WorktreePrepTracker>,
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    git_lock: Arc<Mutex<()>>,
    workers: Arc<WorkerPool>,
    tx: &mpsc::UnboundedSender<WorkerEvent>,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> bool {
    match workspace_prep {
        WorkerWorkspacePrep::Immediate => true,
        WorkerWorkspacePrep::SharedOwnerFailed(msg) => {
            let _ = tx.send(WorkerEvent::Error {
                task_id: interactive_req.task_id.clone(),
                run_id,
                message: format!("共享工作区准备失败: {}", msg),
            });
            false
        }
        WorkerWorkspacePrep::MaterializeSelf { spec } => {
            let Some(ready_workdir) = run_async_worktree_materialization(
                worktree_prep,
                interactive_req.task_id.clone(),
                interactive_req.task_id.clone(),
                run_id,
                spec,
                db,
                host,
                git_lock,
                workers,
                tx,
                cancel_rx,
            )
            .await
            else {
                return false;
            };
            interactive_req.write_policy.update_workdir(&ready_workdir);
            interactive_req.workdir = ready_workdir;
            let _ = tx.send(WorkerEvent::Preview {
                task_id: interactive_req.task_id.clone(),
                run_id,
                summary_text: format!("正在启动 {} 子 Agent...", interactive_req.provider_id),
                step_kind: crate::models::STEP_KIND_STEP.to_string(),
                total_tokens: None,
            });
            true
        }
        WorkerWorkspacePrep::MaterializeSharedOwner {
            owner_task_id,
            spec,
        } => {
            let Some(ready_workdir) = run_async_worktree_materialization(
                worktree_prep,
                owner_task_id,
                interactive_req.task_id.clone(),
                run_id,
                spec,
                db,
                host,
                git_lock,
                workers,
                tx,
                cancel_rx,
            )
            .await
            else {
                return false;
            };
            interactive_req.write_policy.update_workdir(&ready_workdir);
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
            true
        }
        WorkerWorkspacePrep::WaitWorktreeReady {
            owner_task_id,
            target_isolation_type,
            ready_rx,
        } => {
            wait_for_worktree_ready(
                owner_task_id,
                target_isolation_type,
                ready_rx,
                interactive_req,
                run_id,
                worktree_prep,
                db,
                host,
                git_lock,
                workers,
                tx,
                cancel_rx,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn wait_for_worktree_ready(
    owner_task_id: String,
    target_isolation_type: &'static str,
    mut ready_rx: watch::Receiver<WorktreeReadyState>,
    interactive_req: &mut InteractiveWorkerRequest,
    run_id: u64,
    worktree_prep: Arc<WorktreePrepTracker>,
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    git_lock: Arc<Mutex<()>>,
    workers: Arc<WorkerPool>,
    tx: &mpsc::UnboundedSender<WorkerEvent>,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> bool {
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
                interactive_req.write_policy.update_workdir(&workdir);
                interactive_req.workdir = workdir.clone();
                interactive_req.extra_dirs.retain(|d| {
                    git::normalize_workdir_key(d) != git::normalize_workdir_key(&workdir)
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
                return true;
            }
            WorktreeReadyState::Failed(msg) => {
                let prefix = if target_isolation_type == "worktree" {
                    "准备隔离工作区失败"
                } else {
                    "共享工作区准备失败"
                };
                let _ = tx.send(WorkerEvent::Error {
                    task_id: interactive_req.task_id.clone(),
                    run_id,
                    message: format!("{}: {}", prefix, msg),
                });
                return false;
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
                    if let Ok(Some(updated)) = db.get_task(&interactive_req.task_id) {
                        emit_serialized(host.as_ref(), "task-updated", &updated);
                    }
                    interactive_req.write_policy.update_workdir(&owner.workdir);
                    interactive_req.workdir = owner.workdir;
                    return true;
                }
                // If the worktree owner itself was waiting on a peer whose prep got
                // cancelled, cleanly take over materialization instead of failing.
                if target_isolation_type == "worktree" {
                    if let Some(reclaimed_spec) =
                        worktree_prep.try_reclaim_owner_spec_after_cancel(&owner_task_id, run_id)
                    {
                        let Some(ready_workdir) = run_async_worktree_materialization(
                            Arc::clone(&worktree_prep),
                            owner_task_id.clone(),
                            interactive_req.task_id.clone(),
                            run_id,
                            reclaimed_spec,
                            Arc::clone(&db),
                            Arc::clone(&host),
                            Arc::clone(&git_lock),
                            Arc::clone(&workers),
                            tx,
                            cancel_rx,
                        )
                        .await
                        else {
                            return false;
                        };
                        interactive_req.write_policy.update_workdir(&ready_workdir);
                        interactive_req.workdir = ready_workdir;
                        return true;
                    }
                }
                let _ = tx.send(WorkerEvent::Error {
                    task_id: interactive_req.task_id.clone(),
                    run_id,
                    message: "共享工作区所属任务已中止，工作区未就绪".to_string(),
                });
                return false;
            }
            WorktreeReadyState::Pending | WorktreeReadyState::Preparing => {
                tokio::select! {
                    biased;
                    _ = &mut *cancel_rx => {
                        let _ = tx.send(WorkerEvent::Stopped {
                            task_id: interactive_req.task_id.clone(),
                            run_id,
                        });
                        return false;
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
                                if let Ok(Some(updated)) = db.get_task(&interactive_req.task_id) {
                                    emit_serialized(host.as_ref(), "task-updated", &updated);
                                }
                                interactive_req.write_policy.update_workdir(&owner.workdir);
                                interactive_req.workdir = owner.workdir;
                                return true;
                            }
                            let _ = tx.send(WorkerEvent::Error {
                                task_id: interactive_req.task_id.clone(),
                                run_id,
                                message: "等待工作区就绪时状态通道已关闭".to_string(),
                            });
                            return false;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::worktree_prep::{WorktreePrepTracker, WorktreeReadyState};
    use super::{
        await_mounted_worktrees_before_launch, capture_task_workspace_baseline_if_absent,
        resolve_effective_worker_model,
    };
    use crate::db::Database;
    use crate::git;
    use crate::models::{DeliveryPolicy, Project, Task, TaskStatus};
    use crate::services::team_service::{
        build_team_peer_extra_dirs_for_db, refresh_transient_team_context_in_prompt,
    };
    use crate::worker::WorkerPool;
    use std::process::Command;
    use std::sync::Arc;
    use tokio::sync::{mpsc, oneshot};
    use uuid::Uuid;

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
            resolve_effective_worker_model(None, "agy", "agy", "gemini-4-hydrogen-low"),
            "gemini-4-hydrogen-low"
        );
        // Different provider MUST NOT inherit incompatible default worker_model
        assert_eq!(
            resolve_effective_worker_model(Some(""), "codex", "agy", "gemini-4-hydrogen-low"),
            ""
        );
        assert_eq!(
            resolve_effective_worker_model(None, "claude", "agy", "gemini-4-hydrogen-low"),
            ""
        );
    }

    #[tokio::test]
    async fn test_capture_task_workspace_baseline_if_absent_preserves_existing_and_skips_shared_team_reviewer() {
        let root = std::env::temp_dir().join(format!("baton-wl-baseline-{}", Uuid::new_v4()));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_dir)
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
        std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);
        std::fs::write(repo_dir.join("base.txt"), "v1\ndirty\n").unwrap();

        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let workers = Arc::new(WorkerPool::new());
        let repo_str = repo_dir.to_string_lossy().to_string();
        db.upsert_project(&Project {
            id: "proj-wl".into(),
            name: "wl".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        })
        .unwrap();

        let make_task = |id: &str, iso: &str, team_id: Option<String>| Task {
            id: id.into(),
            project_id: "proj-wl".into(),
            project_name: "wl".into(),
            title: id.into(),
            prompt: "p".into(),
            status: TaskStatus::Running.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: iso.into(),
            workdir: repo_str.clone(),
            branch_name: Some("main".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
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
            team_id,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };

        db.insert_task(&make_task("t-direct", "direct", None))
            .unwrap();
        db.insert_task(&make_task("t-shared-rev", "shared", Some("team-1".into())))
            .unwrap();

        // 1. Captures initial dirty baseline on first run
        let run1 = workers.start_new_run("t-direct".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(&db, &workers, "t-direct", run1, &repo_str)
                .await
        );
        let first_baseline = db
            .get_task_workspace_baseline("t-direct")
            .unwrap()
            .expect("baseline must be persisted");
        assert_eq!(
            first_baseline,
            git::snapshot_workspace_baseline(&repo_dir).unwrap()
        );

        // 2. Subsequent run after workspace edit MUST preserve the original baseline
        std::fs::write(repo_dir.join("added.txt"), "agent edit\n").unwrap();
        let run2 = workers.start_new_run("t-direct".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(&db, &workers, "t-direct", run2, &repo_str)
                .await
        );
        assert_eq!(
            db.get_task_workspace_baseline("t-direct").unwrap(),
            Some(first_baseline)
        );

        // 3. Stale run_id returns false immediately
        assert!(
            !capture_task_workspace_baseline_if_absent(&db, &workers, "t-direct", run1, &repo_str)
                .await
        );

        // 4. Shared team reviewer (!tracks_code_diff) skips baseline capture
        let rev_run = workers.start_new_run("t-shared-rev".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(
                &db,
                &workers,
                "t-shared-rev",
                rev_run,
                &repo_str
            )
            .await
        );
        assert!(db
            .get_task_workspace_baseline("t-shared-rev")
            .unwrap()
            .is_none());

        // 5. Legacy / no-baseline task with prior diff_files_count > 0 or verify_retries_used > 0
        //    MUST NOT capture a dirty baseline and must lock workspace_mutated = true (Fail-Closed).
        let mut legacy_diff = make_task("t-legacy-diff", "direct", None);
        legacy_diff.diff_files_count = 1;
        db.insert_task(&legacy_diff).unwrap();
        let run_ld = workers.start_new_run("t-legacy-diff".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(&db, &workers, "t-legacy-diff", run_ld, &repo_str)
                .await
        );
        assert!(db.get_task_workspace_baseline("t-legacy-diff").unwrap().is_none());
        assert!(db.is_task_workspace_mutated("t-legacy-diff").unwrap());

        let mut retry_no_bl = make_task("t-retry-no-bl", "direct", None);
        retry_no_bl.verify_retries_used = 1;
        db.insert_task(&retry_no_bl).unwrap();
        let run_rt = workers.start_new_run("t-retry-no-bl".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(&db, &workers, "t-retry-no-bl", run_rt, &repo_str)
                .await
        );
        assert!(db.get_task_workspace_baseline("t-retry-no-bl").unwrap().is_none());
        assert!(db.is_task_workspace_mutated("t-retry-no-bl").unwrap());

        // 6. Snapshot failure marks workspace_mutated = true Fail-Closed so a subsequent retry
        //    on a valid workdir never absorbs Turn 1 edits into a fake clean baseline.
        db.insert_task(&make_task("t-snap-fail", "direct", None))
            .unwrap();
        let missing_dir = root.join("does-not-exist").to_string_lossy().to_string();
        let run_sf1 = workers.start_new_run("t-snap-fail".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(&db, &workers, "t-snap-fail", run_sf1, &missing_dir)
                .await
        );
        assert!(db.get_task_workspace_baseline("t-snap-fail").unwrap().is_none());
        assert!(
            db.is_task_workspace_mutated("t-snap-fail").unwrap(),
            "failed baseline snapshot must fail-closed by marking workspace_mutated = true"
        );
        // Subsequent retry with valid repo_str must STILL refuse to capture a baseline!
        let run_sf2 = workers.start_new_run("t-snap-fail".into(), oneshot::channel().0);
        assert!(
            capture_task_workspace_baseline_if_absent(&db, &workers, "t-snap-fail", run_sf2, &repo_str)
                .await
        );
        assert!(
            db.get_task_workspace_baseline("t-snap-fail").unwrap().is_none(),
            "subsequent run after snapshot failure must never capture dirty workspace as baseline"
        );
        // Even direct DB call refuses when workspace_mutated = 1
        let live_bl = git::snapshot_workspace_baseline(&repo_dir).unwrap();
        assert!(
            !db.set_task_workspace_baseline_if_absent("t-snap-fail", &live_bl)
                .unwrap()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn test_await_mounted_worktrees_skips_pending_without_deadlock_and_waits_for_preparing() {
        use super::super::worktree_prep::PendingWorktreeSpec;
        use std::time::Duration;

        let tracker = Arc::new(WorktreePrepTracker::default());
        let mk_spec = |dir: &str| PendingWorktreeSpec {
            project_path: "/tmp/proj".to_string(),
            plan: git::WorkdirPlan {
                isolation_type: "worktree".to_string(),
                workdir: dir.to_string(),
                branch_name: Some("feat/test".to_string()),
                base_branch: Some("main".to_string()),
                start_point: None,
                needs_materialization: true,
            },
            init_script: None,
        };

        // 1. Peer in `Pending` state (e.g. Standby or Queued) MUST NOT be subscribed or block
        tracker.register_planned_worktree("t-standby-peer", mk_spec("/tmp/wt-standby"));
        assert!(
            tracker.subscribe_worktree_ready("t-standby-peer").is_none(),
            "Pending worktree must not block mounted reviewer"
        );

        let (tx, _rx) = mpsc::unbounded_channel();
        let (_cancel_tx, mut cancel_rx) = oneshot::channel();
        let ok_pending = tokio::time::timeout(
            Duration::from_millis(200),
            await_mounted_worktrees_before_launch(
                &["t-standby-peer".to_string()],
                &tracker,
                "t-reviewer",
                1,
                &tx,
                &mut cancel_rx,
            ),
        )
        .await
        .expect("must not deadlock waiting on Pending worktree");
        assert!(ok_pending);

        // 2. Peer actively `Preparing` MUST be awaited until `Ready`
        tracker.register_planned_worktree("t-active-peer", mk_spec("/tmp/wt-active"));
        let reclaimed = tracker.try_reclaim_owner_spec_after_cancel("t-active-peer", 1);
        assert!(reclaimed.is_some());
        assert!(tracker.subscribe_worktree_ready("t-active-peer").is_some());

        let tracker_done = Arc::clone(&tracker);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            tracker_done.mark_state_if_run(
                "t-active-peer",
                "t-active-peer",
                1,
                WorktreeReadyState::Ready {
                    workdir: "/tmp/wt-active".to_string(),
                    branch_name: Some("feat/test".to_string()),
                    base_branch: Some("main".to_string()),
                },
                true,
            );
        });

        let ok_preparing = tokio::time::timeout(
            Duration::from_secs(2),
            await_mounted_worktrees_before_launch(
                &["t-standby-peer".to_string(), "t-active-peer".to_string()],
                &tracker,
                "t-reviewer",
                2,
                &tx,
                &mut cancel_rx,
            ),
        )
        .await
        .expect("Preparing worktree wait should complete promptly once Ready");
        assert!(ok_preparing);
    }

    #[test]
    fn test_refresh_transient_team_context_updates_mounted_worktree_dirs() {
        use crate::models::{DeliveryPolicy, Project, Team, TeamConclusionSource, WorkspaceAccessMode};
        use crate::services::team_service::build_team_member_preamble_for_db;

        let root = std::env::temp_dir().join(format!(
            "agent-teams-refresh-ctx-{}",
            uuid::Uuid::new_v4()
        ));
        let main_repo = root.join("main-repo");
        let mat_wt = root.join("wt-dev-materialized");
        std::fs::create_dir_all(&main_repo).unwrap();
        let db = Database::open(root.join("data.db")).unwrap();
        let now = chrono::Utc::now().timestamp_millis();

        db.upsert_project(&Project {
            id: "p1".into(),
            name: "repo-a".into(),
            path: main_repo.to_string_lossy().to_string(),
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

        db.insert_team(&Team {
            id: "team-r1".into(),
            title: "跨仓审查".into(),
            goal: "核对物化目录".into(),
            status: "active".into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        // Initially dev's planned worktree does not exist on disk yet
        let dev = Task {
            id: "t-dev".into(),
            project_id: "p1".into(),
            project_name: "repo-a".into(),
            title: "Dev".into(),
            prompt: "code".into(),
            status: "running".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: mat_wt.to_string_lossy().to_string(),
            branch_name: Some("feat/x".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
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
            team_id: Some("team-r1".into()),
            member_name: "dev".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        let mut rev = dev.clone();
        rev.id = "t-rev".into();
        rev.member_name = "reviewer".into();
        rev.isolation_type = "direct".into();
        rev.workdir = main_repo.to_string_lossy().to_string();
        rev.access_mode = WorkspaceAccessMode::ReadOnly;
        rev.mounted_task_ids = vec!["t-dev".into()];
        db.insert_task(&dev).unwrap();
        db.insert_task(&rev).unwrap();

        // Dispatch-time preamble misses mat_wt because it wasn't created yet
        let initial_preamble = build_team_member_preamble_for_db(&db, "team-r1", "t-rev", "reviewer");
        let initial_prompt = format!("{}\n\n请开始只读审查。", initial_preamble);
        assert!(!initial_prompt.contains("已只读挂载的跨仓/队友工作目录"));

        // Now materialize worktree on disk and refresh transient prompt
        std::fs::create_dir_all(&mat_wt).unwrap();
        let extra = build_team_peer_extra_dirs_for_db(&db, "team-r1", "t-rev", &rev.workdir);
        assert_eq!(extra, vec![mat_wt.to_string_lossy().to_string()]);

        let refreshed = refresh_transient_team_context_in_prompt(
            &initial_prompt,
            &db,
            "team-r1",
            "t-rev",
            "reviewer",
            &extra,
        );
        assert!(refreshed.contains("已只读挂载的跨仓/队友工作目录"));
        assert!(refreshed.contains(&mat_wt.to_string_lossy().to_string()));
        assert!(refreshed.ends_with("请开始只读审查。"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
