//! Dynamic continuation goal attachment, trigger resolution, live-state classification, and clearing.

use super::ContinuationService;
use crate::db::Database;
use crate::models::{
    AttachContinuationOutcome, AttachContinuationResult, ContinuationUpdateMode, Task, TaskStatus,
    TeamStatus,
};
use crate::services::report_batch::SystemCallbackEvent;
use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;

/// Resolves a raw continuation target string (`task_id`, >=6-char task prefix, `"team:<id>"`,
/// or bare `team_id` / prefix) to its canonical trigger key (`"<task_id>"` or `"team:<team_id>"`).
/// Rejects team-member task IDs because member completions never emit standalone Master callbacks
/// (callers must target `"team:<team_id>"` instead).
pub fn resolve_continuation_trigger(db: &Database, raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("续推目标载体 ID 不能为空");
    }

    let validate_standalone_task = |task: &Task| -> Result<String> {
        if let Some(ref tid) = task.team_id {
            if !tid.trim().is_empty() {
                bail!(
                    "任务《{}》属于协作小队（team:{}），小队成员单独结束不会触发独立总控回调；请改用小队触发器 team:{} 挂载续推目标。",
                    task.title,
                    tid,
                    tid
                );
            }
        }
        Ok(task.id.clone())
    };

    if let Some(team_raw) = trimmed.strip_prefix("team:") {
        let tid = team_raw.trim();
        if tid.is_empty() {
            bail!("无效的小队触发器: {}", trimmed);
        }
        if let Some(team) = db.get_team(tid)? {
            return Ok(format!("team:{}", team.id));
        }
        if tid.len() >= 6 {
            let teams = db.list_teams_tiered(200)?;
            let matches: Vec<String> = teams
                .into_iter()
                .filter(|t| t.id.starts_with(tid))
                .map(|t| t.id)
                .collect();
            if matches.len() == 1 {
                return Ok(format!("team:{}", matches[0]));
            }
            if matches.len() > 1 {
                bail!("小队前缀「{}」匹配到多个小队，请提供更长前缀", tid);
            }
        }
        bail!("找不到小队「{}」", tid);
    }

    // 1. Exact task ID match (must be a standalone task, never a team member)
    if let Some(task) = db.get_task(trimmed)? {
        return validate_standalone_task(&task);
    }
    // 2. Exact team ID match (caller omitted "team:" prefix)
    if let Some(team) = db.get_team(trimmed)? {
        return Ok(format!("team:{}", team.id));
    }
    // 3. Unique >=6-char prefix across tasks, then teams
    if trimmed.len() >= 6 {
        let tasks = db.list_tasks(true)?;
        let task_matches: Vec<Task> = tasks
            .into_iter()
            .filter(|t| t.id.starts_with(trimmed))
            .collect();
        if task_matches.len() == 1 {
            return validate_standalone_task(&task_matches[0]);
        }
        if task_matches.len() > 1 {
            bail!("任务前缀「{}」匹配到多个任务，请提供更长前缀", trimmed);
        }

        let teams = db.list_teams_tiered(200)?;
        let team_matches: Vec<String> = teams
            .into_iter()
            .filter(|t| t.id.starts_with(trimmed))
            .map(|t| t.id)
            .collect();
        if team_matches.len() == 1 {
            return Ok(format!("team:{}", team_matches[0]));
        }
        if team_matches.len() > 1 {
            bail!("小队前缀「{}」匹配到多个小队，请提供更长前缀", trimmed);
        }
    }

    Err(anyhow!("找不到任务或小队「{}」", trimmed))
}

/// Classifies canonical trigger IDs against live DB state, running worker handles, and
/// `in_flight_settlements` (called while holding `MasterContinuationEngine`'s write lock).
fn classify_continuation_targets(
    db: &Database,
    workers: &crate::worker::WorkerPool,
    in_flight_settlements: &HashMap<String, usize>,
    resolved_triggers: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let mut active_triggers: Vec<String> = Vec::new();
    let mut already_settled_triggers: Vec<String> = Vec::new();

    for trigger in resolved_triggers {
        let is_in_flight = in_flight_settlements.get(trigger).copied().unwrap_or(0) > 0;
        if let Some(team_id) = trigger.strip_prefix("team:") {
            let team = db
                .get_team(team_id)?
                .ok_or_else(|| anyhow!("找不到小队「{}」", team_id))?;
            let status = TeamStatus::from_str_opt(&team.status).unwrap_or(TeamStatus::Paused);
            match status {
                TeamStatus::Active => active_triggers.push(trigger.clone()),
                TeamStatus::Completed => {
                    if is_in_flight {
                        active_triggers.push(trigger.clone());
                    } else {
                        already_settled_triggers.push(trigger.clone());
                    }
                }
                TeamStatus::Paused | TeamStatus::Disbanded => {
                    bail!(
                        "小队「{}」当前处于 {} 状态，无法挂载自动续推目标；请先唤醒或新建小队。",
                        team.title,
                        team.status
                    );
                }
            }
        } else {
            let task = db
                .get_task(trigger)?
                .ok_or_else(|| anyhow!("找不到任务「{}」", trigger))?;
            let status = TaskStatus::from_str_opt(&task.status).unwrap_or(TaskStatus::Stopped);
            let has_live_worker = workers.runtime_activity(&task.id).is_some();
            match status {
                TaskStatus::Queued
                | TaskStatus::Running
                | TaskStatus::WaitingInput
                | TaskStatus::Standby => active_triggers.push(trigger.clone()),
                TaskStatus::Done | TaskStatus::Archived => {
                    if has_live_worker || is_in_flight {
                        active_triggers.push(trigger.clone());
                    } else {
                        already_settled_triggers.push(trigger.clone());
                    }
                }
                TaskStatus::Error | TaskStatus::Stopped => {
                    if has_live_worker {
                        active_triggers.push(trigger.clone());
                    } else {
                        bail!(
                            "任务《{}》当前处于 {} 状态，无法挂载自动续推目标；请先续跑或修复该任务。",
                            task.title,
                            task.status
                        );
                    }
                }
            }
        }
    }

    Ok((active_triggers, already_settled_triggers))
}

impl ContinuationService {
    /// Dynamically attaches or updates (`Append` / `Replace`) a continuation goal on one or more
    /// running / settling tasks or teams with strict race-condition elimination:
    /// - Targets still running, queued, standby, waiting_input, or holding an in-flight
    ///   settlement callback are registered atomically under the continuation lock.
    /// - Targets that already finished cleanly are classified as `already_settled`:
    ///   - In Master MCP calls (`wake_if_already_settled = false`), returns `AlreadySettled` so
    ///     Master can immediately continue in the current turn with zero lost wakeup.
    ///   - In direct User UI calls (`wake_if_already_settled = true`), registers the goal and
    ///     enqueues a synthetic completion callback so Master immediately wakes up and executes it.
    pub fn attach_continuation_goal(
        &self,
        raw_targets: Vec<String>,
        goal: String,
        mode: ContinuationUpdateMode,
        backlog_item_id: Option<String>,
        wake_if_already_settled: bool,
    ) -> Result<AttachContinuationResult> {
        if raw_targets.is_empty() {
            bail!("请至少指定一个任务或小队作为续推触发目标");
        }
        let mut resolved_targets: Vec<String> = Vec::new();
        for raw in raw_targets {
            let canonical = resolve_continuation_trigger(&self.db, &raw)?;
            if !resolved_targets.iter().any(|existing| existing == &canonical) {
                resolved_targets.push(canonical);
            }
        }

        let resolved_backlog_id = match backlog_item_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw_bl) => Some(self.backlog_service.resolve_item_id(raw_bl)?),
            None => None,
        };

        let session_key = self.active_master_session_key();
        let mut result = self.continuation.atomic_attach_with_live_check(
            &session_key,
            goal.clone(),
            mode,
            resolved_backlog_id.clone(),
            wake_if_already_settled,
            |in_flight| {
                classify_continuation_targets(&self.db, &self.workers, in_flight, &resolved_targets)
            },
        )?;

        if result.outcome == AttachContinuationOutcome::AlreadySettled && wake_if_already_settled {
            // `atomic_attach_with_live_check` already atomically persisted the continuation and
            // reserved 1 `in_flight_settlements` ref per settled trigger under its write lock.
            // Now send each synthetic completion callback (rolling back any ref whose entity
            // vanished or whose channel send failed so refcounts can never leak).
            let mut dispatched_any = false;
            for trigger in &result.already_settled_triggers {
                let maybe_ev = if let Some(team_id) = trigger.strip_prefix("team:") {
                    self.db.get_team(team_id).ok().flatten().map(|team| {
                        SystemCallbackEvent::new(
                            trigger.clone(),
                            "协作小队",
                            team.title,
                            "team_completed",
                            format!("小队已收敛，触发用户动态补挂续推目标：{}", result.goal),
                        )
                        .with_team_id(team.id)
                    })
                } else {
                    self.db.get_task(trigger).ok().flatten().map(|task| {
                        SystemCallbackEvent::new(
                            task.id,
                            task.project_name,
                            task.title,
                            TaskStatus::Done.as_str(),
                            format!("任务已完成，触发用户动态补挂续推目标：{}", result.goal),
                        )
                        .with_project_id(task.project_id)
                        .with_workflow(task.workflow_run_id, task.workflow_step_id)
                    })
                };

                match maybe_ev {
                    Some(ev) => {
                        if self.send_in_flight_callback(trigger, ev) {
                            dispatched_any = true;
                        }
                    }
                    None => {
                        self.continuation.end_settlement_in_flight(trigger);
                    }
                }
            }
            result.immediate_wakeup_dispatched = dispatched_any;
        }

        self.emit_continuations_changed();
        Ok(result)
    }

    /// Cancels/clears pending continuation(s) by continuation ID or target trigger ID.
    pub fn clear_continuation_goal(
        &self,
        continuation_id: Option<&str>,
        target: Option<&str>,
    ) -> Result<usize> {
        let session_key = self.active_master_session_key();
        let removed = if let Some(cid) = continuation_id.map(str::trim).filter(|s| !s.is_empty()) {
            usize::from(
                self.continuation
                    .remove_continuation_by_id(&session_key, cid),
            )
        } else if let Some(raw_target) = target.map(str::trim).filter(|s| !s.is_empty()) {
            let canonical = resolve_continuation_trigger(&self.db, raw_target)
                .unwrap_or_else(|_| raw_target.to_string());
            self.continuation
                .remove_continuations_for_trigger(&session_key, &canonical)
        } else {
            bail!("请提供 continuation_id 或 target（任务/小队 ID）以取消待衔接目标");
        };
        if removed > 0 {
            self.emit_continuations_changed();
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::super::engine::MasterContinuationEngine;
    use super::super::policy::{CallbackDirective, PassiveCallbackReason};
    use super::super::test_support::setup_continuation_test_orch;
    use super::*;
    use crate::models::{AutonomyLevel, DeliveryPolicy, Project, Team};
    use chrono::Utc;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_dynamic_continuation_append_replace_clear_and_db_persistence_across_restart() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-dyn".into(),
            name: "dyn-repo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-dyn-run".into(),
            project_id: "proj-dyn".into(),
            project_name: "dyn-repo".into(),
            title: "Running Feature".into(),
            prompt: "implement".into(),
            status: TaskStatus::Running.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "coding".into(),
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
        })
        .unwrap();

        // 1. Attach initial goal while task is running
        let first = orch
            .attach_continuation_goal(
                vec!["task-dyn-run".into()],
                "验证并合入主分支".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap();
        assert_eq!(first.outcome, AttachContinuationOutcome::Attached);
        assert_eq!(first.active_triggers, vec!["task-dyn-run".to_string()]);
        assert_eq!(first.goal, "验证并合入主分支");
        let cid = first.continuation_id.clone().unwrap();

        // 2. Append a second goal dynamically mid-flight (merges cleanly without overwriting)
        let appended = orch
            .attach_continuation_goal(
                vec!["task-dyn-run".into()],
                "接着推进下一项待办".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap();
        assert_eq!(appended.outcome, AttachContinuationOutcome::Updated);
        assert_eq!(appended.continuation_id.as_deref(), Some(cid.as_str()));
        assert!(appended.goal.contains("验证并合入主分支"));
        assert!(appended.goal.contains("接着推进下一项待办"));

        // 3. Simulate restart: a fresh DB-backed engine hydrates the persisted continuation!
        let restarted = MasterContinuationEngine::with_db(Arc::clone(&db));
        let session_key = orch.active_master_session_key();
        let hydrated = restarted.peek_pending_continuations(&session_key);
        assert_eq!(hydrated.len(), 1);
        assert_eq!(hydrated[0].id, cid);
        assert_eq!(hydrated[0].goal, appended.goal);

        // 4. Replace mode overwrites cleanly
        let replaced = orch
            .attach_continuation_goal(
                vec!["task-dyn-run".into()],
                "改为推送分支并提 Draft PR".into(),
                ContinuationUpdateMode::Replace,
                None,
                false,
            )
            .unwrap();
        assert_eq!(replaced.outcome, AttachContinuationOutcome::Updated);
        assert_eq!(replaced.goal, "改为推送分支并提 Draft PR");

        // 5. Clear removes from both memory and SQLite
        let removed = orch.clear_continuation_goal(Some(&cid), None).unwrap();
        assert_eq!(removed, 1);
        assert!(orch.list_pending_continuations().is_empty());
        assert!(db.list_pending_continuations(None).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_dynamic_continuation_race_free_in_flight_vs_already_settled_and_multi_trigger() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-race".into(),
            name: "race-repo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();

        let seed_task = |id: &str, status: TaskStatus| {
            db.insert_task(&Task {
                id: id.into(),
                project_id: "proj-race".into(),
                project_name: "race-repo".into(),
                title: format!("Task {}", id),
                prompt: "work".into(),
                status: status.as_str().into(),
                mode: "auto".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "direct".into(),
                workdir: dir.to_string_lossy().to_string(),
                branch_name: None,
                base_branch: None,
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
            })
            .unwrap();
        };

        seed_task("task-inflight-1", TaskStatus::Done);
        seed_task("task-settled-2", TaskStatus::Done);
        seed_task("task-running-3", TaskStatus::Running);
        seed_task("task-errored-4", TaskStatus::Error);

        // 1. Race window: task-inflight-1 is already `done` in DB, BUT its settlement callback is
        //    still in flight (governance or 1200ms coalescing). Attaching MUST succeed and be
        //    consumed when `resolve_callback_batch_plan` runs!
        orch.continuation.begin_settlement_in_flight("task-inflight-1");
        let attached_inflight = orch
            .attach_continuation_goal(
                vec!["task-inflight-1".into()],
                "合并并通知我".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap();
        assert_eq!(attached_inflight.outcome, AttachContinuationOutcome::Attached);
        assert_eq!(attached_inflight.active_triggers, vec!["task-inflight-1"]);

        // Regression test (P1-1A): a non-settlement `stalled` callback (0 in-flight refs)
        // MUST NOT prematurely decrement an active in-flight settlement refcount!
        let stalled_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-inflight-1",
            "race-repo",
            "Task task-inflight-1",
            "stalled",
            "stalled earlier",
        )
        .with_project_id("proj-race")]);
        assert!(!stalled_plan.directive.is_autonomous());
        assert!(
            orch.continuation.is_settlement_in_flight("task-inflight-1"),
            "stalled event with 0 refs must NOT decrement active in-flight settlement ref"
        );

        let plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-inflight-1",
            "race-repo",
            "Task task-inflight-1",
            "done",
            "finished",
        )
        .with_project_id("proj-race")
        .with_in_flight_settlement_refs(1)]);
        assert!(plan.directive.is_autonomous());
        assert_eq!(plan.continuation_goals, vec!["合并并通知我"]);
        assert!(!orch.continuation.is_settlement_in_flight("task-inflight-1"));

        // 2. Post-settlement (no in-flight callback): Master MCP call MUST get AlreadySettled
        //    instead of silently registering an orphaned continuation.
        let already = orch
            .attach_continuation_goal(
                vec!["task-settled-2".into()],
                "立刻打包验证".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap();
        assert_eq!(already.outcome, AttachContinuationOutcome::AlreadySettled);
        assert!(already.active_triggers.is_empty());
        assert_eq!(already.already_settled_triggers, vec!["task-settled-2"]);
        assert!(!already.immediate_wakeup_dispatched);
        assert!(orch.list_pending_continuations().is_empty());

        // 3. Partial multi-trigger: task-settled-2 already done + task-running-3 still running ->
        //    attaches ONLY to task-running-3 and records task-settled-2 in already_settled_triggers.
        let partial = orch
            .attach_continuation_goal(
                vec!["task-settled-2".into(), "task-running-3".into()],
                "两边都完成后一起做回归".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap();
        assert_eq!(partial.outcome, AttachContinuationOutcome::Attached);
        assert_eq!(partial.active_triggers, vec!["task-running-3"]);
        assert_eq!(partial.already_settled_triggers, vec!["task-settled-2"]);

        // 4. Transient `waiting_input` / `stalled` / `verification_failed` callbacks MUST NOT
        //    destroy the pending continuation on task-running-3!
        for transient_kind in ["waiting_input", "stalled", "verification_failed"] {
            let transient_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
                "task-running-3",
                "race-repo",
                "Task task-running-3",
                transient_kind,
                "needs attention",
            )
            .with_project_id("proj-race")]);
            assert!(!transient_plan.directive.is_autonomous());
            assert!(
                !orch.list_pending_continuations().is_empty(),
                "{} callback must NOT drop pending continuation",
                transient_kind
            );
        }

        // When task-running-3 finally completes (`done`), the preserved continuation fires!
        let final_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-running-3",
            "race-repo",
            "Task task-running-3",
            "done",
            "all green",
        )
        .with_project_id("proj-race")]);
        assert!(final_plan.directive.is_autonomous());
        assert_eq!(final_plan.continuation_goals, vec!["两边都完成后一起做回归"]);
        assert!(orch.list_pending_continuations().is_empty());

        // 5. Dead/errored task is rejected cleanly
        let err = orch.attach_continuation_goal(
            vec!["task-errored-4".into()],
            "继续".into(),
            ContinuationUpdateMode::Append,
            None,
            false,
        );
        assert!(err.is_err());

        // 6. UI attach (`wake_if_already_settled = true`) on an already-settled task dispatches wakeup
        let ui_wake = orch
            .attach_continuation_goal(
                vec!["task-settled-2".into()],
                "立即执行收尾".into(),
                ContinuationUpdateMode::Replace,
                None,
                true,
            )
            .unwrap();
        assert_eq!(ui_wake.outcome, AttachContinuationOutcome::AlreadySettled);
        assert!(ui_wake.immediate_wakeup_dispatched);
        assert!(ui_wake.continuation_id.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_review_regressions_coalesced_refs_team_member_rejection_and_passive_preservation() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-reg".into(),
            name: "reg-repo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();

        let seed_task = |id: &str, status: TaskStatus, team_id: Option<&str>| {
            db.insert_task(&Task {
                id: id.into(),
                project_id: "proj-reg".into(),
                project_name: "reg-repo".into(),
                title: format!("Task {}", id),
                prompt: "work".into(),
                status: status.as_str().into(),
                mode: "auto".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "direct".into(),
                workdir: dir.to_string_lossy().to_string(),
                branch_name: None,
                base_branch: None,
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
                team_id: team_id.map(str::to_string),
                member_name: team_id.map(|_| "coder".to_string()).unwrap_or_default(),
                verify_retries_used: 0,
                inherit_workdir_from: None,
                workflow_run_id: None,
                workflow_step_id: None,
                access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                mounted_task_ids: vec![],
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        };

        // 1. P1-1B: Coalescing 2 settlement events for the same task accumulates refs (1+1=2)
        //    so resolving the single coalesced batch drains in_flight_settlements cleanly to 0.
        seed_task("task-dup-ref", TaskStatus::Done, None);
        orch.continuation.begin_settlement_in_flight("task-dup-ref");
        orch.continuation.begin_settlement_in_flight("task-dup-ref");
        let coalesced = orch.callback_service.coalesce_ready_batch(
            vec![
                SystemCallbackEvent::new("task-dup-ref", "reg-repo", "T", "done", "first")
                    .with_project_id("proj-reg")
                    .with_in_flight_settlement_refs(1),
                SystemCallbackEvent::new("task-dup-ref", "reg-repo", "T", "done", "second")
                    .with_project_id("proj-reg")
                    .with_in_flight_settlement_refs(1),
            ],
            false,
        );
        assert_eq!(coalesced.len(), 1);
        assert_eq!(coalesced[0].in_flight_settlement_refs, 2);
        let _ = orch.resolve_callback_batch_plan(&coalesced);
        assert!(
            !orch.continuation.is_settlement_in_flight("task-dup-ref"),
            "coalesced duplicate settlement events must drain refcount to 0 without leaking"
        );

        // 2. P1-2: Attaching to a team member's task_id MUST be rejected with guidance to use team:<id>
        db.insert_team(&Team {
            id: "team-reg-1".into(),
            title: "写审小队".into(),
            goal: "review".into(),
            status: TeamStatus::Active.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        seed_task("task-team-member-1", TaskStatus::Running, Some("team-reg-1"));
        let member_err = orch
            .attach_continuation_goal(
                vec!["task-team-member-1".into()],
                "合入主分支".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap_err();
        assert!(
            member_err.to_string().contains("team:team-reg-1"),
            "expected guidance to use team:team-reg-1, got: {}",
            member_err
        );

        // Attaching directly to team:team-reg-1 succeeds cleanly
        let team_attach = orch
            .attach_continuation_goal(
                vec!["team:team-reg-1".into()],
                "小队完成后合入主分支".into(),
                ContinuationUpdateMode::Append,
                None,
                false,
            )
            .unwrap();
        assert_eq!(team_attach.outcome, AttachContinuationOutcome::Attached);
        assert_eq!(team_attach.active_triggers, vec!["team:team-reg-1"]);
        let _ = orch.clear_continuation_goal(None, Some("team:team-reg-1"));

        // 3. P1-3: `delivery_blocked` in Milestone mode AND mixed batch `[T1(done), T2(error)]`
        //    MUST NOT silently destroy the pending continuation!
        seed_task("task-ms-block", TaskStatus::Running, None);
        seed_task("task-ms-err", TaskStatus::Running, None);
        orch.attach_continuation_goal(
            vec!["task-ms-block".into()],
            "冲突解决后打包发布".into(),
            ContinuationUpdateMode::Append,
            None,
            false,
        )
        .unwrap();

        let blocked_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-ms-block",
            "reg-repo",
            "Task task-ms-block",
            "delivery_blocked",
            "merge conflict",
        )
        .with_project_id("proj-reg")]);
        assert!(!blocked_plan.directive.is_autonomous());
        assert_eq!(
            orch.list_pending_continuations().len(),
            1,
            "Milestone delivery_blocked must preserve pending continuation"
        );

        // Mixed batch: task-ms-block finishes `done`, sibling task-ms-err hits `error` ->
        // PassiveSummaryOnly(HumanInterventionRequired), continuation MUST remain preserved!
        let mixed_err_plan = orch.resolve_callback_batch_plan(&[
            SystemCallbackEvent::new("task-ms-block", "reg-repo", "T1", "done", "ok")
                .with_project_id("proj-reg"),
            SystemCallbackEvent::new("task-ms-err", "reg-repo", "T2", "error", "boom")
                .with_project_id("proj-reg"),
        ]);
        assert_eq!(
            mixed_err_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HumanInterventionRequired
            }
        );
        assert_eq!(
            orch.list_pending_continuations().len(),
            1,
            "PassiveSummaryOnly mixed batch must NOT silently destroy pending continuation"
        );

        // Once authorized (`done` alone in Milestone), it consumes cleanly
        let auth_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-ms-block",
            "reg-repo",
            "T1",
            "done",
            "ok",
        )
        .with_project_id("proj-reg")]);
        assert!(auth_plan.directive.is_autonomous());
        assert_eq!(auth_plan.continuation_goals, vec!["冲突解决后打包发布"]);
        assert!(orch.list_pending_continuations().is_empty());

        // 4. Multi-trigger partial completion shrinks `[t-a, t-b] -> [t-b]` even on passive turn,
        //    then fires cleanly when `t-b` finishes!
        seed_task("task-mt-a", TaskStatus::Running, None);
        seed_task("task-mt-b", TaskStatus::Running, None);
        orch.attach_continuation_goal(
            vec!["task-mt-a".into(), "task-mt-b".into()],
            "两者全部完成后执行全量回归".into(),
            ContinuationUpdateMode::Append,
            None,
            false,
        )
        .unwrap();

        let partial_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-mt-a",
            "reg-repo",
            "TA",
            "done",
            "a done",
        )
        .with_project_id("proj-reg")]);
        assert!(!partial_plan.directive.is_autonomous());
        let remaining = orch.list_pending_continuations();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].trigger_ids, vec!["task-mt-b"]);

        let final_mt_plan = orch.resolve_callback_batch_plan(&[SystemCallbackEvent::new(
            "task-mt-b",
            "reg-repo",
            "TB",
            "done",
            "b done",
        )
        .with_project_id("proj-reg")]);
        assert!(final_mt_plan.directive.is_autonomous());
        assert_eq!(final_mt_plan.continuation_goals, vec!["两者全部完成后执行全量回归"]);
        assert!(orch.list_pending_continuations().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
