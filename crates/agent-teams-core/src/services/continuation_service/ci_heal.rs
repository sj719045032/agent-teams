//! Bounded remote PR CI failure self-healing inside [`ContinuationService`].
//!
//! Enforces strict safety & governance invariants:
//! - Dirty worktrees, shared worktrees, non-worktree tasks, non-`Done` tasks, `Paused`/`Disbanded`
//!   team members, and `HEAD`-mismatched worktrees remain strictly read-only (`TaskCiState`
//!   persisted & emitted to UI; auto-heal blocked).
//! - Re-verifies disk cleanliness, live `HEAD` commit SHA, shared worktree peers, team status,
//!   and worker activity immediately before dispatch (TOCTOU protection across slow network log
//!   fetches).
//! - Retry count shares the project/global `max_auto_verify_retries` ceiling via
//!   `Task.verify_retries_used` and `TaskService::send_to_task_for_verify_retry` (never resets
//!   budget, never persists transient repair prompts as `user_input`, and rolls back
//!   `verify_retries_used` cleanly if dispatch fails).
//! - NEVER bypasses `VerificationReceipt` tree-hash gating (`AGENTS.md §1.10`): once the worker
//!   finishes its fix, normal post-task governance re-runs `verify_command` and binds a fresh
//!   `VerificationReceipt` to the new working-tree snapshot before any delivery/merge/PR action.

use super::policy::{
    decide_ci_failure_action, effective_autonomy_level, CiFailureContext, CiFailureDirective,
    CiSelfHealBlockReason,
};
use super::prompt::build_ci_self_heal_prompt;
use super::ContinuationService;
use crate::git;
use crate::i18n;
use crate::logging;
use crate::models::{Project, Task, TaskCiState, TaskStatus, TeamStatus, ISOLATION_WORKTREE};
use crate::services::report_batch::SystemCallbackEvent;
use crate::services::send_native_notification_if_enabled;
use chrono::Utc;
use std::path::Path;

/// Structured outcome returned by [`ContinuationService::handle_ci_failure_for_task`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiSelfHealOutcome {
    Triggered { attempt: u8, max_retries: u8 },
    Blocked(CiSelfHealBlockReason),
}

/// Compares semantic fields of two `TaskCiState` snapshots (ignoring `checked_at`/`updated_at`)
/// so steady-state blocked/passing PRs avoid redundant SQLite writes and 120s IPC re-renders.
pub(crate) fn ci_state_materially_changed(
    prev: Option<&TaskCiState>,
    next: &TaskCiState,
) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    prev.pr_url != next.pr_url
        || !prev.head_sha.eq_ignore_ascii_case(&next.head_sha)
        || prev.status != next.status
        || prev.total_checks != next.total_checks
        || prev.passed_checks != next.passed_checks
        || prev.failed_checks != next.failed_checks
        || prev.pending_checks != next.pending_checks
        || prev.failed_check_names != next.failed_check_names
        || prev.failure_summary != next.failure_summary
        || prev.run_id != next.run_id
        || prev.heal_blocked_reason != next.heal_blocked_reason
        || prev.heal_attempts_for_sha != next.heal_attempts_for_sha
        || prev.last_healed_sha != next.last_healed_sha
}

impl ContinuationService {
    pub(crate) fn emit_task_ci_updated(&self, ci_state: &TaskCiState) {
        self.emit_event(
            "task-ci-updated",
            serde_json::json!({
                "taskId": &ci_state.task_id,
                "ciState": ci_state,
            }),
        );
    }

    /// Removes any persisted `task_ci_states` row for `task_id` (e.g. once its PR merges or
    /// closes) and notifies the frontend with `ciState: null` if a row existed.
    pub(crate) fn clear_task_ci_state(&self, task_id: &str) {
        if let Ok(true) = self.db.delete_task_ci_state(task_id) {
            self.emit_event(
                "task-ci-updated",
                serde_json::json!({
                    "taskId": task_id,
                    "ciState": serde_json::Value::Null,
                }),
            );
        }
    }

    /// Persists `ci_state` and emits `task-ci-updated` ONLY when semantic fields changed
    /// compared to `previous` (avoids redundant 120s SQLite writes & IPC broadcasts).
    pub(crate) fn persist_ci_state_if_changed(
        &self,
        previous: Option<&TaskCiState>,
        ci_state: &TaskCiState,
    ) {
        if ci_state_materially_changed(previous, ci_state) {
            let _ = self.db.upsert_task_ci_state(ci_state);
            self.emit_task_ci_updated(ci_state);
        }
    }

    /// Evaluates a failing open-PR CI snapshot for `task`, persists updated `TaskCiState`,
    /// emits `task-ci-updated` on change, and triggers a bounded self-heal retry ONLY for clean,
    /// non-shared isolated worktrees within `max_auto_verify_retries`.
    pub fn handle_ci_failure_for_task(
        &self,
        task: &Task,
        project: &Project,
        ci_state: &mut TaskCiState,
        is_worktree_dirty: bool,
        is_shared_worktree: bool,
        head_sha_matches_local: bool,
    ) -> CiSelfHealOutcome {
        self.handle_ci_failure_for_task_with_dispatcher(
            task,
            project,
            ci_state,
            is_worktree_dirty,
            is_shared_worktree,
            head_sha_matches_local,
            |task_id, retry_prompt| {
                self.task_service
                    .send_to_task_for_verify_retry(task_id, retry_prompt)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_ci_failure_for_task_with_dispatcher<D>(
        &self,
        task: &Task,
        project: &Project,
        ci_state: &mut TaskCiState,
        is_worktree_dirty: bool,
        is_shared_worktree: bool,
        head_sha_matches_local: bool,
        dispatcher: D,
    ) -> CiSelfHealOutcome
    where
        D: FnOnce(&str, String) -> Result<(), String>,
    {
        let settings = self.db.load_settings().unwrap_or_default();
        let autonomy = effective_autonomy_level(&settings, Some(project));
        let previous_state = self.db.get_task_ci_state(&task.id).ok().flatten();

        // Re-fetch live task & worker runtime state right before deciding (TOCTOU protection).
        let latest_task = match self.db.get_task(&task.id) {
            Ok(Some(t)) => t,
            _ => {
                ci_state.heal_blocked_reason =
                    Some(CiSelfHealBlockReason::TaskNotDone.as_str().to_string());
                self.persist_ci_state_if_changed(previous_state.as_ref(), ci_state);
                return CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::TaskNotDone);
            }
        };

        let has_live_worker = self.workers.runtime_activity(&latest_task.id).is_some();
        let effective_status = if has_live_worker {
            Some(TaskStatus::Running)
        } else {
            latest_task.status_enum()
        };

        // Re-verify team status (Fail-Closed: never auto-wake members of Paused or Disbanded teams).
        let team_allows_self_heal = match latest_task.team_id.as_deref() {
            None => true,
            Some(tid) => self
                .db
                .get_team(tid)
                .ok()
                .flatten()
                .and_then(|team| team.status_enum())
                .is_some_and(|st| matches!(st, TeamStatus::Active | TeamStatus::Completed)),
        };

        let workdir_exists = Path::new(&latest_task.workdir).exists();
        let is_isolated_worktree =
            latest_task.isolation_type == ISOLATION_WORKTREE && workdir_exists;
        // Re-verify cleanliness, live HEAD SHA, and shared peers right before dispatch (closes
        // TOCTOU window across slow Stage-2 `gh run view --log-failed` network requests).
        let effective_dirty =
            is_worktree_dirty || (workdir_exists && git::is_dirty(&latest_task.workdir));
        let target_key = git::normalize_workdir_key(&latest_task.workdir);
        let live_shared_peer = !target_key.is_empty()
            && self
                .db
                .list_tasks(true)
                .ok()
                .is_some_and(|all| {
                    all.iter().any(|other| {
                        other.id != latest_task.id
                            && other.project_id == latest_task.project_id
                            && git::normalize_workdir_key(&other.workdir) == target_key
                            && !other.has_status(TaskStatus::Archived)
                    })
                });
        let effective_shared =
            is_shared_worktree || live_shared_peer || latest_task.inherit_workdir_from.is_some();

        let live_head_matches = workdir_exists
            && !ci_state.head_sha.trim().is_empty()
            && git::head_commit_sha(Path::new(&latest_task.workdir))
                .ok()
                .is_some_and(|local_sha| local_sha.eq_ignore_ascii_case(ci_state.head_sha.trim()));
        let effective_head_match = head_sha_matches_local && live_head_matches;

        let already_healed_for_sha = !ci_state.head_sha.is_empty()
            && ci_state
                .last_healed_sha
                .as_deref()
                .is_some_and(|sha| sha.eq_ignore_ascii_case(&ci_state.head_sha));

        let ctx = CiFailureContext {
            autonomy,
            ci_status: ci_state.status,
            task_status: effective_status,
            team_allows_self_heal,
            is_isolated_worktree,
            is_worktree_dirty: effective_dirty,
            is_shared_worktree: effective_shared,
            head_sha_matches_local: effective_head_match,
            already_healed_for_sha,
            verify_retries_used: latest_task.verify_retries_used.clamp(0, u8::MAX as i64) as u8,
            max_auto_verify_retries: settings.max_auto_verify_retries,
            failure_summary: ci_state.failure_summary.clone(),
        };

        match decide_ci_failure_action(&ctx) {
            CiFailureDirective::BlockReadOnly {
                reason,
                escalate_to_user,
            } => {
                ci_state.heal_blocked_reason = if reason == CiSelfHealBlockReason::NotFailing {
                    None
                } else {
                    Some(reason.as_str().to_string())
                };
                ci_state.updated_at = Utc::now().timestamp_millis();
                self.persist_ci_state_if_changed(previous_state.as_ref(), ci_state);

                let already_notified_exhausted = previous_state.as_ref().is_some_and(|prev| {
                    prev.head_sha.eq_ignore_ascii_case(&ci_state.head_sha)
                        && prev.heal_blocked_reason.as_deref()
                            == Some(CiSelfHealBlockReason::RetryBudgetExhausted.as_str())
                });

                if escalate_to_user && !already_notified_exhausted {
                    self.escalate_ci_heal_exhausted(&latest_task, ci_state);
                }
                CiSelfHealOutcome::Blocked(reason)
            }
            CiFailureDirective::TriggerSelfHeal {
                attempt,
                max_retries,
                failure_summary,
            } => {
                let verify_cmd = project
                    .verify_command
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                let retry_prompt = build_ci_self_heal_prompt(
                    ci_state.pr_url.as_deref().or(latest_task.pr_url.as_deref()),
                    &ci_state.head_sha,
                    &ci_state.failed_check_names,
                    attempt,
                    max_retries,
                    &failure_summary,
                    verify_cmd,
                );

                // Reserve retry budget BEFORE dispatch, and roll back cleanly if dispatch fails.
                let _ = self.db.increment_task_verify_retries(&latest_task.id);

                match dispatcher(&latest_task.id, retry_prompt) {
                    Ok(()) => {
                        // Only reactivate Completed team & post board message AFTER dispatch succeeds
                        // so a failed dispatch never leaves a team dangling in `Active`.
                        if let Some(ref team_id) = latest_task.team_id {
                            let reactivated = {
                                let t_lock = self.team_locks.get(team_id);
                                let _g = t_lock.lock().unwrap_or_else(|e| e.into_inner());
                                self.db
                                    .update_team_status_if(
                                        team_id,
                                        TeamStatus::Completed.as_str(),
                                        TeamStatus::Active.as_str(),
                                    )
                                    .unwrap_or(false)
                            };
                            let _ = self.db.append_team_message(
                                team_id,
                                None,
                                "system",
                                std::slice::from_ref(&latest_task.member_name),
                                &format!(
                                    "远端 PR CI 检查未通过，已自动唤醒 @{} 修复（第 {}/{} 次重试）。",
                                    latest_task.member_name, attempt, max_retries
                                ),
                                "",
                            );
                            if reactivated {
                                self.emit_teams_changed();
                            }
                        }

                        let now = Utc::now().timestamp_millis();
                        ci_state.heal_blocked_reason = None;
                        ci_state.last_healed_sha = if ci_state.head_sha.is_empty() {
                            None
                        } else {
                            Some(ci_state.head_sha.clone())
                        };
                        ci_state.heal_attempts_for_sha =
                            ci_state.heal_attempts_for_sha.saturating_add(1);
                        ci_state.updated_at = now;
                        let _ = self.db.upsert_task_ci_state(ci_state);
                        self.emit_task_ci_updated(ci_state);

                        let short_sha: String = ci_state.head_sha.chars().take(8).collect();
                        let checks_desc = if ci_state.failed_check_names.is_empty() {
                            "CI 检查".to_string()
                        } else {
                            ci_state.failed_check_names.join("、")
                        };
                        let event_text = format!(
                            "检测到 PR CI 失败（{}，commit `{}`），已自动触发有界自愈修复（第 {}/{} 次重试）。",
                            checks_desc, short_sha, attempt, max_retries
                        );
                        if let Ok(ev) = self.db.append_task_event(
                            &latest_task.id,
                            "ci",
                            None,
                            Some("ci_self_heal"),
                            &event_text,
                        ) {
                            self.emit_event("task-event", ev);
                        }
                        let _ = self.db.record_audit_log(
                            Some(&latest_task.id),
                            "ci_self_heal",
                            &latest_task.workdir,
                            "triggered",
                            &format!(
                                "attempt={}/{} head_sha={} failed_checks={}",
                                attempt,
                                max_retries,
                                short_sha,
                                ci_state.failed_check_names.join(",")
                            ),
                        );
                        let attempt_str = format!("{}/{}", attempt, max_retries);
                        logging::info_fields(
                            "ci-self-heal",
                            "ci_self_heal_triggered",
                            &[
                                ("task_id", &latest_task.id),
                                ("project_id", &project.id),
                                ("head_sha", &short_sha),
                                ("attempt", &attempt_str),
                            ],
                        );
                        CiSelfHealOutcome::Triggered {
                            attempt,
                            max_retries,
                        }
                    }
                    Err(err_msg) => {
                        // Roll back retry budget so transient dispatch errors never burn user retries,
                        // and record `last_healed_sha` so identical failing SHAs cool down cleanly.
                        let _ = self.db.decrement_task_verify_retries(&latest_task.id);
                        logging::warn(
                            "ci-self-heal",
                            &format!(
                                "触发任务 {} CI 自动自愈派发失败: {}",
                                latest_task.id, err_msg
                            ),
                        );
                        let now = Utc::now().timestamp_millis();
                        ci_state.heal_blocked_reason =
                            Some(CiSelfHealBlockReason::DispatchFailed.as_str().to_string());
                        if !ci_state.head_sha.is_empty() {
                            ci_state.last_healed_sha = Some(ci_state.head_sha.clone());
                        }
                        ci_state.updated_at = now;
                        self.persist_ci_state_if_changed(previous_state.as_ref(), ci_state);
                        let _ = self.db.record_audit_log(
                            Some(&latest_task.id),
                            "ci_self_heal",
                            &latest_task.workdir,
                            "dispatch_failed",
                            &err_msg,
                        );
                        CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::DispatchFailed)
                    }
                }
            }
        }
    }

    fn escalate_ci_heal_exhausted(&self, task: &Task, ci_state: &TaskCiState) {
        let _ = self.db.update_task_status_if(
            &task.id,
            &[TaskStatus::Done.as_str()],
            TaskStatus::Done.as_str(),
            Some("PR CI 失败（自动自愈重试耗尽，待人工处理）"),
            None,
            None,
            None,
        );
        self.emit_task_updated(&task.id);

        let short_sha: String = ci_state.head_sha.chars().take(8).collect();
        let preview: String = ci_state.failure_summary.chars().take(1200).collect();
        let event_text = format!(
            "PR CI 失败（commit `{}`），自动自愈重试已达上限，已保留 Worktree 等待人工处理。\n\n```\n{}\n```",
            short_sha, preview
        );
        if let Ok(ev) = self.db.append_task_event(
            &task.id,
            "ci",
            None,
            Some("ci_heal_exhausted"),
            &event_text,
        ) {
            self.emit_event("task-event", ev);
        }
        let _ = self.db.record_audit_log(
            Some(&task.id),
            "ci_self_heal",
            &task.workdir,
            "retry_exhausted",
            &format!(
                "head_sha={} failed_checks={}",
                short_sha,
                ci_state.failed_check_names.join(",")
            ),
        );

        let loc = self
            .db
            .load_settings()
            .map(|s| i18n::normalize_locale(&s.language))
            .unwrap_or_default();
        let notif_detail = match loc {
            i18n::Locale::ZhCn => "远端 PR CI 失败且自动自愈重试已达上限，请人工排查",
            i18n::Locale::EnUs => {
                "Remote PR CI failed and auto-heal retry budget is exhausted; please inspect"
            }
        };
        let notif = i18n::notification_text_with_detail(
            "ci_failed",
            &task.project_name,
            &task.title,
            Some(notif_detail),
            loc,
        );
        send_native_notification_if_enabled(
            &self.db,
            self.host.as_ref(),
            &notif.title,
            &notif.body,
        );

        let mut cb_event = SystemCallbackEvent::new(
            task.id.clone(),
            task.project_name.clone(),
            task.title.clone(),
            "ci_failed",
            event_text,
        )
        .with_project_id(task.project_id.clone())
        .with_workflow(task.workflow_run_id.clone(), task.workflow_step_id.clone());
        if let Some(ref team_id) = task.team_id {
            cb_event = cb_event.with_team_id(team_id.clone());
        }
        let _ = self
            .system_callback_tx
            .send(crate::services::report_batch::CallbackSignal::Event(
                cb_event,
            ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        AutonomyLevel, CiStatus, DeliveryAction, DeliveryPolicy, Project, Team,
        ISOLATION_SHARED,
    };
    use crate::orchestrator::Orchestrator;
    use std::cell::RefCell;
    use std::process::Command;
    use std::sync::Arc;
    use uuid::Uuid;

    fn run_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[tokio::test]
    async fn test_ci_self_heal_bounded_retries_dirty_shared_block_and_receipt_gate_intact() {
        let suffix = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("baton-ci-heal-{}", suffix));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "ci-test@local"]);
        run_git(&repo_dir, &["config", "user.name", "CI Test"]);
        std::fs::write(repo_dir.join("app.txt"), "v1\n").unwrap();
        run_git(&repo_dir, &["add", "-A"]);
        run_git(&repo_dir, &["commit", "-m", "initial"]);

        let db = Arc::new(crate::db::Database::open(root.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let mut settings = db.load_settings().unwrap();
        settings.max_auto_verify_retries = 1;
        settings.default_autonomy_level = AutonomyLevel::Milestone;
        db.save_settings(&settings).unwrap();

        let now = Utc::now().timestamp_millis();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let project = Project {
            id: "proj-ci".into(),
            name: "ci-repo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("true".into()),
            delivery_policy: DeliveryPolicy::CreateReadyPr,
            autonomy_override: None,
            created_at: now,
        };
        db.upsert_project(&project).unwrap();

        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "ci-repo",
            "task-ci-1",
            "Fix CI",
            ISOLATION_WORKTREE,
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let wt_path = Path::new(&wt.workdir);
        std::fs::write(wt_path.join("feat.txt"), "change\n").unwrap();
        run_git(wt_path, &["add", "-A"]);
        run_git(wt_path, &["commit", "-m", "feat: add change"]);
        let head_sha = git::head_commit_sha(wt_path).unwrap();

        let task = Task {
            id: "task-ci-1".into(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: "Fix CI".into(),
            prompt: "implement".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: ISOLATION_WORKTREE.into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: Some("https://github.com/acme/repo/pull/42".into()),
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&task).unwrap();

        let mut ci_state = TaskCiState {
            task_id: task.id.clone(),
            pr_url: task.pr_url.clone(),
            head_sha: head_sha.clone(),
            status: CiStatus::Failing,
            total_checks: 2,
            passed_checks: 1,
            failed_checks: 1,
            pending_checks: 0,
            failed_check_names: vec!["cargo-test".into()],
            failure_summary: "test_a FAILED".into(),
            run_id: Some("1001".into()),
            heal_blocked_reason: None,
            heal_attempts_for_sha: 0,
            last_healed_sha: None,
            checked_at: now,
            updated_at: now,
        };
        let dispatched_prompts = RefCell::new(Vec::<String>::new());

        // 1. Shared worktree is strictly blocked (read-only persisted)
        let shared_res = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                true,
                true,
                |_tid, p| {
                    dispatched_prompts.borrow_mut().push(p);
                    Ok(())
                },
            );
        assert_eq!(
            shared_res,
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::SharedWorktree)
        );
        assert!(dispatched_prompts.borrow().is_empty());
        assert_eq!(
            db.get_task_ci_state(&task.id)
                .unwrap()
                .unwrap()
                .heal_blocked_reason
                .as_deref(),
            Some("shared_worktree")
        );

        // 2. Dirty worktree is strictly blocked on disk (even if caller passed false!)
        std::fs::write(wt_path.join("wip.txt"), "dirty\n").unwrap();
        let dirty_res = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                false,
                true,
                |_tid, p| {
                    dispatched_prompts.borrow_mut().push(p);
                    Ok(())
                },
            );
        assert_eq!(
            dirty_res,
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::WorktreeDirty)
        );
        assert!(dispatched_prompts.borrow().is_empty());
        std::fs::remove_file(wt_path.join("wip.txt")).unwrap();

        // 3. Dispatch failure rolls back `verify_retries_used` and cools down same SHA cleanly
        let fail_dispatch = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                false,
                true,
                |_tid, _| Err("cli spawn failed".into()),
            );
        assert_eq!(
            fail_dispatch,
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::DispatchFailed)
        );
        assert_eq!(
            db.get_task(&task.id).unwrap().unwrap().verify_retries_used,
            0,
            "dispatch failure must roll back verify_retries_used"
        );
        assert_eq!(
            ci_state.last_healed_sha.as_deref(),
            Some(head_sha.as_str()),
            "dispatch failure must record SHA cooldown"
        );

        // Reset cooldown to test successful bounded self-heal
        ci_state.last_healed_sha = None;
        ci_state.heal_blocked_reason = None;

        // 4. Clean isolated worktree triggers bounded self-heal (1/1)
        let heal_res = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                false,
                true,
                |_tid, p| {
                    dispatched_prompts.borrow_mut().push(p);
                    Ok(())
                },
            );
        assert_eq!(
            heal_res,
            CiSelfHealOutcome::Triggered {
                attempt: 1,
                max_retries: 1
            }
        );
        assert_eq!(dispatched_prompts.borrow().len(), 1);
        assert!(dispatched_prompts.borrow()[0].contains("test_a FAILED"));
        assert_eq!(
            db.get_task(&task.id).unwrap().unwrap().verify_retries_used,
            1
        );

        // 5. Same SHA on next tick -> idempotent AlreadyHealedForSha
        let repeat_res = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                false,
                true,
                |_tid, _| panic!("must not re-trigger for same failing head_sha"),
            );
        assert_eq!(
            repeat_res,
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::AlreadyHealedForSha)
        );

        // 6. TOCTOU HEAD mismatch on disk: even if caller passed `head_sha_matches_local = true`,
        //    if local HEAD advanced during slow network fetch, live check blocks with HeadShaMismatch!
        std::fs::write(wt_path.join("feat.txt"), "change2\n").unwrap();
        run_git(wt_path, &["add", "-A"]);
        run_git(wt_path, &["commit", "-m", "fix: attempt 1"]);
        let head_sha_2 = git::head_commit_sha(wt_path).unwrap();
        ci_state.last_healed_sha = None;
        let toctou_head_res = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                false,
                true,
                |_tid, _| panic!("stale HEAD must be blocked by live TOCTOU check"),
            );
        assert_eq!(
            toctou_head_res,
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::HeadShaMismatch)
        );

        // 7. New commit SHA matches disk, but verify_retries_used == max_auto_verify_retries (1/1) -> RetryBudgetExhausted
        ci_state.head_sha = head_sha_2.clone();
        let exhausted_res = orch
            .continuation_service
            .handle_ci_failure_for_task_with_dispatcher(
                &task,
                &project,
                &mut ci_state,
                false,
                false,
                true,
                |_tid, _| panic!("must not exceed max_auto_verify_retries"),
            );
        assert_eq!(
            exhausted_res,
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::RetryBudgetExhausted)
        );

        // 8. Live DB shared-peer TOCTOU check & Paused/Disbanded team guard
        let paused_team = Team {
            id: "team-paused".into(),
            title: "Paused Team".into(),
            goal: "goal".into(),
            status: TeamStatus::Paused.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&paused_team).unwrap();
        let wt_team = git::prepare_workdir_in_root(
            &repo_str,
            "ci-repo",
            "task-team-paused",
            "Team CI",
            ISOLATION_WORKTREE,
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let head_team = git::head_commit_sha(Path::new(&wt_team.workdir)).unwrap();
        let paused_member = Task {
            id: "task-team-paused".into(),
            workdir: wt_team.workdir.clone(),
            branch_name: wt_team.branch_name.clone(),
            base_branch: wt_team.base_branch.clone(),
            team_id: Some("team-paused".into()),
            member_name: "coder".into(),
            ..task.clone()
        };
        db.insert_task(&paused_member).unwrap();
        let mut paused_ci = TaskCiState {
            task_id: paused_member.id.clone(),
            head_sha: head_team,
            last_healed_sha: None,
            heal_blocked_reason: None,
            ..ci_state.clone()
        };
        assert_eq!(
            orch.continuation_service
                .handle_ci_failure_for_task_with_dispatcher(
                    &paused_member,
                    &project,
                    &mut paused_ci,
                    false,
                    false,
                    true,
                    |_, _| panic!("paused team member must never auto-heal"),
                ),
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::TeamNotResumable)
        );
        assert_eq!(
            db.get_team("team-paused").unwrap().unwrap().status_enum(),
            Some(TeamStatus::Paused)
        );

        // Live shared peer inserted in DB while `is_shared_worktree = false` -> blocked!
        let peer_task = Task {
            id: "task-ci-peer-live".into(),
            isolation_type: ISOLATION_SHARED.into(),
            workdir: wt.workdir.clone(),
            pr_url: None,
            ..task.clone()
        };
        db.insert_task(&peer_task).unwrap();
        assert_eq!(
            orch.continuation_service
                .handle_ci_failure_for_task_with_dispatcher(
                    &task,
                    &project,
                    &mut ci_state,
                    false,
                    false,
                    true,
                    |_, _| panic!("live DB shared peer must block auto-heal"),
                ),
            CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::SharedWorktree)
        );

        // 9. VerificationReceipt tree-hash invariant MUST remain intact after CI self-heal edits!
        let deliver_err = orch
            .deliver_task(&task.id, DeliveryAction::MergeAndCleanup, false)
            .await
            .expect_err("delivery must NEVER bypass VerificationReceipt tree-hash gate after CI self-heal");
        assert!(
            deliver_err.contains("验证") || deliver_err.contains("Verification"),
            "unexpected error: {}",
            deliver_err
        );

        let _ = git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true);
        let _ = git::cleanup_worktree(
            &repo_str,
            &wt_team.workdir,
            wt_team.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
