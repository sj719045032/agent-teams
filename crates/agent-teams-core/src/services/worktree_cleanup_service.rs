//! Managed background worktree cleanup queue service (`WorktreeCleanupService`).
//!
//! Decouples fast-path logical disbandment / merge detection (<50ms) from slow filesystem
//! `git worktree remove --force` and branch deletion:
//! - Persistent SQLite queue (`pending_worktree_cleanups`, schema v23) recovers cleanly across
//!   crashes/restarts (`reset_running_worktree_cleanups_on_startup`).
//! - Bounded disk concurrency (`Semaphore(2)`), cross-project parallel, same-project serialized
//!   via `project_git_locks`.
//! - Strict fixed lock order `team_lock -> project_git_lock` to eliminate deadlocks and races
//!   with `restore_team` (if team is no longer `disbanded`, the job is cancelled immediately).
//! - 2ms pre-delete TOCTOU gate (`git::is_worktree_safe_to_clean_local`) ensures Fail-Closed
//!   preservation whenever dirty/unmerged changes or active/external references are detected.

use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::models::{
    PendingWorktreeCleanupJob, Task, TaskStatus, WorktreeCleanupJobStatus, ISOLATION_DIRECT,
    ISOLATION_WORKTREE_CLEANED,
};
use crate::services::team_service::emit_teams_changed_for_db;
use crate::services::KeyedLockMap;
use anyhow::Result;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{Notify, Semaphore};

const MAX_CONCURRENT_WORKTREE_CLEANUPS: usize = 2;
/// Maximum number of cleanup jobs executed per wave before flushing a progressive UI broadcast.
const MAX_CLEANUP_WAVE_SIZE: usize = 12;

/// Explicit dependency bundle for constructing [`WorktreeCleanupService`].
pub struct WorktreeCleanupServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub project_git_locks: Arc<KeyedLockMap>,
    pub team_locks: Arc<KeyedLockMap>,
    pub runtime: tokio::runtime::Handle,
    pub shutting_down: Arc<AtomicBool>,
}

/// Outcome flags from executing a single cleanup job (used to batch UI change broadcasts).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanupJobExecOutcome {
    pub tasks_changed: bool,
    pub teams_changed: bool,
    pub status: Option<WorktreeCleanupJobStatus>,
}

pub struct WorktreeCleanupService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    project_git_locks: Arc<KeyedLockMap>,
    team_locks: Arc<KeyedLockMap>,
    runtime: tokio::runtime::Handle,
    shutting_down: Arc<AtomicBool>,
    notify: Arc<Notify>,
    semaphore: Arc<Semaphore>,
}

impl WorktreeCleanupService {
    pub fn new(deps: WorktreeCleanupServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            project_git_locks: deps.project_git_locks,
            team_locks: deps.team_locks,
            runtime: deps.runtime,
            shutting_down: deps.shutting_down,
            notify: Arc::new(Notify::new()),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_WORKTREE_CLEANUPS)),
        }
    }

    /// Wakes the background cleanup loop immediately (non-blocking).
    pub fn notify(&self) {
        self.notify.notify_one();
    }

    /// Persists cleanup jobs to SQLite and wakes the background loop if any were inserted.
    pub fn enqueue_and_notify(&self, jobs: &[PendingWorktreeCleanupJob]) -> Result<usize> {
        let inserted = self.db.enqueue_worktree_cleanup_jobs(jobs)?;
        if inserted > 0 {
            self.notify();
        }
        Ok(inserted)
    }

    fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            emit_serialized(self.host.as_ref(), "tasks-updated", &tasks);
        }
    }

    fn emit_teams_changed(&self) {
        emit_teams_changed_for_db(&self.db, self.host.as_ref());
    }

    /// Resets any crashed `running` jobs back to `pending` and runs the managed background loop
    /// until `shutting_down` is raised.
    pub async fn run_background_loop(self: Arc<Self>) {
        match self.db.reset_running_worktree_cleanups_on_startup() {
            Ok(reset_count) if reset_count > 0 => {
                logging::info(
                    "worktree-cleanup",
                    &format!(
                        "启动恢复：将 {} 个未完成的后台 Worktree 清理作业重置为 pending 并续清",
                        reset_count
                    ),
                );
            }
            Ok(_) => {}
            Err(e) => {
                logging::warn(
                    "worktree-cleanup",
                    &format!("重置遗留 Worktree 清理作业失败: {}", e),
                );
            }
        }

        loop {
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }

            // Drain pending jobs in bounded concurrent waves (Semaphore(2), up to 12 jobs/wave),
            // coalescing `tasks-updated` / `teams-updated` emissions at the tail of each wave
            // so large cleanup bursts refresh the UI progressively without spamming per-item events.
            let mut wave_handles = Vec::new();
            while wave_handles.len() < MAX_CLEANUP_WAVE_SIZE {
                if self.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(permit) = Arc::clone(&self.semaphore).acquire_owned().await else {
                    break;
                };
                let claimed = match self.db.claim_next_pending_worktree_cleanup() {
                    Ok(Some(job)) => job,
                    Ok(None) => {
                        drop(permit);
                        break;
                    }
                    Err(e) => {
                        drop(permit);
                        logging::warn(
                            "worktree-cleanup",
                            &format!("领取后台 Worktree 清理作业失败: {}", e),
                        );
                        break;
                    }
                };

                let svc = Arc::clone(&self);
                let handle = self.runtime.spawn_blocking(move || {
                    let _permit = permit;
                    svc.execute_single_job_blocking(claimed)
                });
                wave_handles.push(handle);
            }

            if !wave_handles.is_empty() {
                let mut any_tasks_changed = false;
                let mut any_teams_changed = false;
                for handle in wave_handles {
                    if let Ok(outcome) = handle.await {
                        any_tasks_changed |= outcome.tasks_changed;
                        any_teams_changed |= outcome.teams_changed;
                    }
                }
                if any_tasks_changed {
                    self.emit_tasks_changed();
                }
                if any_teams_changed {
                    self.emit_teams_changed();
                }
                // Re-check queue immediately in case more jobs arrived while the wave was running.
                continue;
            }

            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }

            // Sleep until notified or a gentle periodic safety wakeup (30s).
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
            }
        }
    }

    /// Synchronously drains all currently `pending` worktree cleanup jobs on the calling thread
    /// and emits a single merged UI update if any state changed.
    ///
    /// Designed for deterministic unit/contract tests without sleeping or polling.
    pub fn drain_pending_cleanups_blocking(&self) -> usize {
        let mut processed = 0usize;
        let mut any_tasks_changed = false;
        let mut any_teams_changed = false;

        while let Ok(Some(job)) = self.db.claim_next_pending_worktree_cleanup() {
            let outcome = self.execute_single_job_blocking(job);
            any_tasks_changed |= outcome.tasks_changed;
            any_teams_changed |= outcome.teams_changed;
            processed += 1;
        }

        if any_tasks_changed {
            self.emit_tasks_changed();
        }
        if any_teams_changed {
            self.emit_teams_changed();
        }

        processed
    }

    /// Executes a single claimed [`PendingWorktreeCleanupJob`] under strict fixed lock ordering
    /// (`team_lock -> project_git_lock`) and a 2ms pre-delete TOCTOU gate.
    pub fn execute_single_job_blocking(
        &self,
        job: PendingWorktreeCleanupJob,
    ) -> CleanupJobExecOutcome {
        // Fixed lock order: 1. `team_lock` (if team job) -> 2. `project_git_lock`.
        let team_lock_arc = job.team_id.as_deref().map(|tid| self.team_locks.get(tid));
        let _team_guard = team_lock_arc
            .as_ref()
            .map(|l| l.lock().unwrap_or_else(|e| e.into_inner()));

        let git_lock = self.project_git_locks.get(&job.project_id);
        let _git_guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        // 1. Re-verify team status under `team_lock`: if user called `restore_team` before cleanup
        //    acquired the lock, abort immediately and NEVER touch the worktree.
        if let Some(ref tid) = job.team_id {
            match self.db.get_team(tid) {
                Ok(Some(team)) if team.is_disbanded() => {}
                Ok(_) => {
                    let _ = self.db.finish_worktree_cleanup_job(
                        &job.id,
                        WorktreeCleanupJobStatus::Cancelled,
                        Some("team_no_longer_disbanded"),
                    );
                    return CleanupJobExecOutcome {
                        tasks_changed: false,
                        teams_changed: false,
                        status: Some(WorktreeCleanupJobStatus::Cancelled),
                    };
                }
                Err(e) => {
                    logging::warn(
                        "worktree-cleanup",
                        &format!("读取小队 {} 状态失败，保守保留 Worktree: {}", tid, e),
                    );
                    let _ = self.db.finish_worktree_cleanup_job(
                        &job.id,
                        WorktreeCleanupJobStatus::Failed,
                        Some(&e.to_string()),
                    );
                    return CleanupJobExecOutcome {
                        tasks_changed: false,
                        teams_changed: false,
                        status: Some(WorktreeCleanupJobStatus::Failed),
                    };
                }
            }
        }

        let group_label = if job.member_labels.is_empty() {
            job.branch_name
                .clone()
                .unwrap_or_else(|| job.workdir.clone())
        } else {
            job.member_labels.join("、")
        };
        let branch_hint = job.branch_name.as_deref().unwrap_or("worktree");

        let Ok(Some(project)) = self.db.get_project(&job.project_id) else {
            let _ = self.db.finish_worktree_cleanup_job(
                &job.id,
                WorktreeCleanupJobStatus::Preserved,
                Some("project_not_found"),
            );
            let teams_changed = self.append_team_preserved_note(
                job.team_id.as_deref(),
                &group_label,
                branch_hint,
                "找不到所属项目记录，已保留其 Worktree",
            );
            return CleanupJobExecOutcome {
                tasks_changed: false,
                teams_changed,
                status: Some(WorktreeCleanupJobStatus::Preserved),
            };
        };

        let group_key = git::normalize_workdir_key(&job.workdir);
        let member_id_set: HashSet<&str> = job.member_task_ids.iter().map(String::as_str).collect();
        let owner_id_set: HashSet<&str> = job.owner_task_ids.iter().map(String::as_str).collect();

        let project_tasks = self
            .db
            .list_tasks_for_project(&job.project_id)
            .unwrap_or_default();

        let proj_key = git::normalize_workdir_key(&project.path);
        let is_main_branch_job = project_tasks
            .iter()
            .any(|t| owner_id_set.contains(t.id.as_str()) && t.is_main_branch_workspace())
            || (!proj_key.is_empty() && group_key == proj_key);

        // 2. Active-task & external-reference safety checks under `project_git_lock`.
        let any_active_in_wt = project_tasks.iter().any(|t| {
            t.is_live()
                && git::task_shares_cleanup_job_workspace(
                    t,
                    is_main_branch_job,
                    &job.project_id,
                    &group_key,
                    job.branch_name.as_deref(),
                    job.team_id.as_deref(),
                    &member_id_set,
                )
        });

        let any_external_ref = if job.team_id.is_some() {
            project_tasks.iter().any(|t| {
                !member_id_set.contains(t.id.as_str())
                    && git::task_shares_cleanup_job_workspace(
                        t,
                        is_main_branch_job,
                        &job.project_id,
                        &group_key,
                        job.branch_name.as_deref(),
                        job.team_id.as_deref(),
                        &member_id_set,
                    )
            })
        } else {
            // For standalone local-merge cleanups, block if any non-terminal peer shares the workspace.
            project_tasks.iter().any(|t| {
                !member_id_set.contains(t.id.as_str())
                    && !t.is_terminal()
                    && git::task_shares_cleanup_job_workspace(
                        t,
                        is_main_branch_job,
                        &job.project_id,
                        &group_key,
                        job.branch_name.as_deref(),
                        job.team_id.as_deref(),
                        &member_id_set,
                    )
            })
        };

        if any_active_in_wt || any_external_ref {
            let _ = self.db.finish_worktree_cleanup_job(
                &job.id,
                WorktreeCleanupJobStatus::Preserved,
                Some("active_or_external_worktree_ref"),
            );
            let preserve_reason = if is_main_branch_job {
                "仍有活跃任务或外部任务引用该工作空间，已保留当前分支现场"
            } else {
                "仍有活跃任务或外部任务引用该目录，已保留其 Worktree"
            };
            let teams_changed = self.append_team_preserved_note(
                job.team_id.as_deref(),
                &group_label,
                branch_hint,
                preserve_reason,
            );
            return CleanupJobExecOutcome {
                tasks_changed: false,
                teams_changed,
                status: Some(WorktreeCleanupJobStatus::Preserved),
            };
        }

        // For standalone (non-team) cleanups, ensure at least one non-error terminal owner task
        // still owns a feature-branch workspace (never silently archive/remove for errored tasks).
        if job.team_id.is_none() {
            let owner_still_active_ws = project_tasks.iter().any(|t| {
                owner_id_set.contains(t.id.as_str())
                    && t.team_id.is_none()
                    && t.owns_feature_branch_workspace()
                    && t.is_terminal()
                    && !t.has_status(TaskStatus::Error)
            });
            if !owner_still_active_ws {
                let _ = self.db.finish_worktree_cleanup_job(
                    &job.id,
                    WorktreeCleanupJobStatus::Cancelled,
                    Some("owner_already_cleaned_or_not_eligible"),
                );
                return CleanupJobExecOutcome {
                    tasks_changed: false,
                    teams_changed: false,
                    status: Some(WorktreeCleanupJobStatus::Cancelled),
                };
            }
        }

        // 3. Look up persisted `merged_pr_head_sha` from the latest DB snapshot of owner tasks.
        let merged_pr_head_sha: Option<String> = project_tasks
            .iter()
            .filter(|t| owner_id_set.contains(t.id.as_str()))
            .find_map(|t| {
                t.merged_pr_head_sha
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });

        // 4. 2ms pre-delete TOCTOU gate (pure local: status --porcelain + is-ancestor / merged_pr_head_sha).
        let job_iso = if is_main_branch_job {
            crate::models::ISOLATION_MAIN_BRANCH
        } else {
            crate::models::ISOLATION_WORKTREE
        };
        if !git::is_workspace_safe_to_clean_local(
            job_iso,
            &job.workdir,
            job.branch_name.as_deref(),
            job.base_branch.as_deref(),
            merged_pr_head_sha.as_deref(),
        ) {
            let _ = self.db.finish_worktree_cleanup_job(
                &job.id,
                WorktreeCleanupJobStatus::Preserved,
                Some("unmerged_or_dirty_worktree"),
            );
            let teams_changed = self.append_team_preserved_note(
                job.team_id.as_deref(),
                &group_label,
                branch_hint,
                "仍有未合并的代码改动，已保留其工作空间，请点开成员详情先验收/合并",
            );
            return CleanupJobExecOutcome {
                tasks_changed: false,
                teams_changed,
                status: Some(WorktreeCleanupJobStatus::Preserved),
            };
        }

        // 5. Execute disk worktree removal or main-branch baseline checkout & branch deletion.
        let cleanup_res = if is_main_branch_job {
            git::cleanup_main_branch_workspace(
                &project.path,
                job.branch_name.as_deref(),
                job.base_branch.as_deref(),
                true,
            )
        } else {
            git::cleanup_worktree(
                &project.path,
                &job.workdir,
                job.branch_name.as_deref(),
                true,
            )
        };
        match cleanup_res {
            Ok(msg) => {
                // Only update genuine workspace peers sharing the exact same workspace lineage
                // (never mutate unrelated historical `worktree_cleaned` or `direct` tasks).
                let peer_ids_to_update: Vec<String> = project_tasks
                    .iter()
                    .filter(|t| {
                        !member_id_set.contains(t.id.as_str())
                            && git::task_shares_cleanup_job_workspace(
                                t,
                                is_main_branch_job,
                                &job.project_id,
                                &group_key,
                                job.branch_name.as_deref(),
                                job.team_id.as_deref(),
                                &member_id_set,
                            )
                    })
                    .map(|t| t.id.clone())
                    .collect();

                let standalone_archive_step = if is_main_branch_job {
                    "本地已合入基线分支，已切回基线分支并归档"
                } else {
                    "本地已合入主分支，已自动清理 Worktree 并归档"
                };
                let team_archive_step = if is_main_branch_job {
                    "已切回基线分支并归档"
                } else {
                    "已清理 Worktree 并归档"
                };

                for tid in &job.member_task_ids {
                    let is_owner = owner_id_set.contains(tid.as_str());
                    let next_iso = if is_owner {
                        ISOLATION_WORKTREE_CLEANED
                    } else {
                        ISOLATION_DIRECT
                    };
                    let _ = self.db.update_task_workdir_and_isolation(
                        tid,
                        next_iso,
                        &project.path,
                        job.base_branch.as_deref(),
                    );
                    let _ = self.db.clear_task_conversation_id(tid);
                    if is_owner {
                        let _ = self.db.update_task_diff_stats(tid, 0, 0, 0);
                    }
                    if job.team_id.is_none() {
                        // Use DISBAND_ARCHIVE_STATUS_STRS (excludes `error`) so errored tasks
                        // are never silently archived.
                        let _ = self.db.update_task_status_if(
                            tid,
                            TaskStatus::DISBAND_ARCHIVE_STATUS_STRS,
                            TaskStatus::Archived.as_str(),
                            Some(standalone_archive_step),
                            None,
                            None,
                            None,
                        );
                    } else {
                        // Keep archived status while updating step text when already archived.
                        let _ = self.db.update_task_status_if(
                            tid,
                            &[TaskStatus::Archived.as_str()],
                            TaskStatus::Archived.as_str(),
                            Some(team_archive_step),
                            None,
                            None,
                            None,
                        );
                    }
                    let _ = self.db.append_task_event(tid, "cleanup", None, None, &msg);
                }

                for pid in &peer_ids_to_update {
                    let peer_is_owner = project_tasks
                        .iter()
                        .find(|t| t.id == *pid)
                        .is_some_and(Task::owns_feature_branch_workspace);
                    let next_iso = if peer_is_owner {
                        ISOLATION_WORKTREE_CLEANED
                    } else {
                        ISOLATION_DIRECT
                    };
                    let _ = self.db.update_task_workdir_and_isolation(
                        pid,
                        next_iso,
                        &project.path,
                        job.base_branch.as_deref(),
                    );
                    let _ = self.db.clear_task_conversation_id(pid);
                }

                let _ = self.db.finish_worktree_cleanup_job(
                    &job.id,
                    WorktreeCleanupJobStatus::Done,
                    None,
                );

                let teams_changed = if let Some(ref tid) = job.team_id {
                    let team_clean_msg = if is_main_branch_job {
                        format!("已自动切回基线分支并释放主目录工作空间：{}。", group_label)
                    } else {
                        format!("已自动清理无改动的临时 Worktree：{}。", group_label)
                    };
                    let _ = self.db.append_team_message(
                        tid,
                        None,
                        "system",
                        &[],
                        &team_clean_msg,
                        "",
                    );
                    true
                } else {
                    false
                };

                CleanupJobExecOutcome {
                    tasks_changed: true,
                    teams_changed,
                    status: Some(WorktreeCleanupJobStatus::Done),
                }
            }
            Err(e) => {
                logging::warn(
                    "worktree-cleanup",
                    &format!("后台清理 Worktree {} 失败（已保留现场）: {}", job.workdir, e),
                );
                let err_str = e.to_string();
                let _ = self.db.finish_worktree_cleanup_job(
                    &job.id,
                    WorktreeCleanupJobStatus::Failed,
                    Some(&err_str),
                );
                let teams_changed = self.append_team_preserved_note(
                    job.team_id.as_deref(),
                    &group_label,
                    branch_hint,
                    "自动清理 Worktree 时出错，已保守保留现场等待人工核查",
                );
                CleanupJobExecOutcome {
                    tasks_changed: false,
                    teams_changed,
                    status: Some(WorktreeCleanupJobStatus::Failed),
                }
            }
        }
    }

    fn append_team_preserved_note(
        &self,
        team_id: Option<&str>,
        group_label: &str,
        branch_hint: &str,
        reason_text: &str,
    ) -> bool {
        let Some(tid) = team_id else {
            return false;
        };
        let _ = self.db.append_team_message(
            tid,
            None,
            "system",
            &[],
            &format!(
                "⚠ 以下成员{}：{} ({})。",
                reason_text, group_label, branch_hint
            ),
            "",
        );
        true
    }
}

/// Builds a standalone [`PendingWorktreeCleanupJob`] for a single terminal worktree task
/// (used by `LocalMergeSyncService` when external local merge is detected).
pub fn build_standalone_worktree_cleanup_job(
    task: &Task,
    effective_base_branch: &str,
) -> PendingWorktreeCleanupJob {
    let now = chrono::Utc::now().timestamp_millis();
    let label = if !task.member_name.trim().is_empty() {
        format!("@{}", task.member_name.trim())
    } else {
        task.title.clone()
    };
    PendingWorktreeCleanupJob {
        id: uuid::Uuid::new_v4().to_string(),
        project_id: task.project_id.clone(),
        team_id: None,
        workdir: task.workdir.clone(),
        branch_name: task.branch_name.clone(),
        base_branch: Some(effective_base_branch.to_string()),
        owner_task_ids: vec![task.id.clone()],
        member_task_ids: vec![task.id.clone()],
        member_labels: vec![label],
        status: WorktreeCleanupJobStatus::Pending,
        reason: Some("local_merge_detected".to_string()),
        attempts: 0,
        created_at: now,
        updated_at: now,
    }
}
