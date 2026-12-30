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
use crate::services::team_service::build_team_peer_extra_dirs_for_db;
use crate::worker::interactive::{run_interactive_worker, InteractiveWorkerRequest};
use crate::worker::permission::{PermissionMode, WorkspaceWritePolicy};
use crate::worker::provider::{select_program_binary, AgentCliKind};
use crate::worker::{WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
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

        let (team_mcp_url, team_extra_dirs) = if let Some(ref tid) = task.team_id {
            (
                self.team_mcp_url_for_task(tid, &task.id),
                build_team_peer_extra_dirs_for_db(&self.db, tid, &task.id, &task.workdir),
            )
        } else {
            (None, vec![])
        };

        let bound_project = self.db.get_project(&task.project_id).ok().flatten();
        let registered_projects = self.db.list_projects().unwrap_or_default();
        let write_policy = WorkspaceWritePolicy::for_task(
            task,
            bound_project.as_ref(),
            &registered_projects,
        );
        let runtime_prompt = if let Some(guidance) = write_policy.transient_runtime_guidance() {
            if prompt.trim_start().starts_with('/') {
                format!("{}\n\n{}", prompt, guidance)
            } else {
                format!("{}\n\n{}", guidance, prompt)
            }
        } else {
            prompt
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
            extra_dirs: team_extra_dirs,
            mcp_url: team_mcp_url,
            native_team,
            write_policy,
        };
        let approvals = Arc::clone(&self.approvals);
        let db = Arc::clone(&self.db);
        let host = Arc::clone(&self.host);
        let git_lock = self.project_git_lock(&task.project_id);
        let worktree_prep = Arc::clone(&self.worktree_prep);

        self.runtime.spawn(async move {
            let ready = prepare_worker_workspace_before_launch(
                workspace_prep,
                &mut interactive_req,
                run_id,
                worktree_prep,
                db,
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
            run_interactive_worker(interactive_req, tx, workers, approvals, cancel_rx).await;
        });
        Ok(())
    }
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
    use super::resolve_effective_worker_model;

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
}
