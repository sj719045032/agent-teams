//! Coalesced callback batch planning and linked `WorkflowRun` step synchronization.

use super::policy::{
    effective_batch_autonomy_level, CallbackContinuationContext, CallbackDirective,
};
use super::prompt::{
    build_callback_prompt_with_context, format_post_task_outcome_note, format_workflow_run_summary,
    CallbackPromptContext,
};
use super::ContinuationService;
use crate::i18n::{normalize_locale, Locale};
use crate::models::{AutonomyLevel, Project, WorkflowRunStatus, WorkflowStepStatus};
use crate::services::report_batch::SystemCallbackEvent;
use crate::services::workflow_service::WorkflowStepOutcome;
use std::collections::HashSet;

/// Resolved execution plan for a coalesced batch of background callbacks in `run_system_callback_loop`.
#[derive(Debug, Clone)]
pub struct CallbackBatchPlan {
    pub session_id: String,
    pub effective_autonomy: AutonomyLevel,
    pub directive: CallbackDirective,
    pub prompt: String,
    pub continuation_goals: Vec<String>,
    pub post_task_notes: Vec<String>,
}

struct BatchWorkflowInspection {
    active_workflow_summary: Option<String>,
    has_active_workflow_next_stage: bool,
    workflow_requires_human_gate: bool,
    linked_workflow_completed: bool,
}

impl ContinuationService {
    /// Synchronizes any active `WorkflowRun` steps linked to the settled callback batch.
    pub(crate) fn sync_workflow_steps_for_callback_batch(&self, batch: &[SystemCallbackEvent]) {
        let active_runs = match self.db.list_workflow_runs(None) {
            Ok(runs) => runs,
            Err(_) => return,
        };
        if active_runs.is_empty() {
            return;
        }

        for ev in batch {
            let matching_run = if let Some(ref run_id) = ev.workflow_run_id {
                active_runs.iter().find(|r| r.id == *run_id)
            } else {
                active_runs.iter().find(|r| {
                    if !matches!(
                        r.status,
                        WorkflowRunStatus::Running
                            | WorkflowRunStatus::Verifying
                            | WorkflowRunStatus::Delivering
                    ) {
                        return false;
                    }
                    let idx = r.current_step_index.max(0) as usize;
                    r.steps.get(idx).is_some_and(|step| {
                        step.linked_task_id.as_deref() == Some(ev.task_id.as_str())
                            || (ev.team_id.is_some() && step.linked_team_id == ev.team_id)
                    })
                })
            };

            let Some(run) = matching_run else {
                continue;
            };
            if !matches!(
                run.status,
                WorkflowRunStatus::Running
                    | WorkflowRunStatus::Verifying
                    | WorkflowRunStatus::Delivering
            ) {
                continue;
            }
            let step_idx = run.current_step_index.max(0) as usize;
            let Some(step) = run.steps.get(step_idx) else {
                continue;
            };
            if let Some(ref target_step_id) = ev.workflow_step_id {
                if step.id != *target_step_id {
                    continue;
                }
            }
            if step.status != WorkflowStepStatus::Running {
                continue;
            }

            let receipt_id = ev
                .post_task_outcome
                .as_ref()
                .and_then(|o| o.verification_receipt_id.clone());

            match ev.kind.as_str() {
                "done" | "delivered" | "team_completed" => {
                    let brief: String = ev.detail.chars().take(400).collect();
                    let _ = self.workflow_service.advance_workflow_step(
                        &run.id,
                        step_idx,
                        WorkflowStepOutcome::Passed {
                            summary: Some(brief),
                            linked_task_id: ev.team_id.is_none().then(|| ev.task_id.clone()),
                            linked_team_id: ev.team_id.clone(),
                            verification_receipt_id: receipt_id,
                        },
                    );
                }
                "error" | "verification_failed" | "ci_failed" | "team_paused" => {
                    let err_brief: String = ev.detail.chars().take(400).collect();
                    let _ = self.workflow_service.advance_workflow_step(
                        &run.id,
                        step_idx,
                        WorkflowStepOutcome::Failed {
                            error: err_brief,
                            linked_task_id: ev.team_id.is_none().then(|| ev.task_id.clone()),
                            linked_team_id: ev.team_id.clone(),
                            verification_receipt_id: receipt_id,
                        },
                    );
                }
                _ => {}
            }
        }
    }

    /// Evaluates a coalesced callback batch through `MasterContinuationEngine` and builds the
    /// exact transient Master callback prompt (pure decision + hop accounting; does not invoke CLI).
    pub fn resolve_callback_batch_plan(&self, batch: &[SystemCallbackEvent]) -> CallbackBatchPlan {
        self.sync_workflow_steps_for_callback_batch(batch);

        let settings = self.db.load_settings().unwrap_or_default();
        let locale = normalize_locale(&settings.language);
        let session_id = self.active_master_session_key();

        // 1. Collect all unique projects involved across standalone tasks & team members
        let (project_ids, projects) = self.collect_batch_projects(batch);
        let effective_autonomy = effective_batch_autonomy_level(&settings, &projects);

        // 2. Atomically release ONLY exact `in_flight_settlement_refs` carried by events in this
        //    batch, shrink any partial multi-trigger plans, and PEEK ready continuations without
        //    deleting them yet (ready continuations are consumed ONLY if `directive.is_autonomous()`).
        //    `delivery_blocked` counts as a continuation-triggering settlement ONLY in HandsFree
        //    mode (in Milestone/Supervised it requires human intervention and must not consume).
        let in_flight_releases: Vec<(String, usize)> = batch
            .iter()
            .filter(|e| e.in_flight_settlement_refs > 0)
            .map(|e| (e.task_id.clone(), e.in_flight_settlement_refs))
            .collect();
        let completed_trigger_ids: Vec<String> = batch
            .iter()
            .filter(|e| match e.kind.as_str() {
                "done" | "delivered" | "team_completed" => true,
                "delivery_blocked" => effective_autonomy == AutonomyLevel::HandsFree,
                _ => false,
            })
            .map(|e| e.task_id.clone())
            .collect();
        let (matched_continuations, mutated_partial) = self
            .continuation
            .release_in_flight_and_peek_ready_continuations(
                &session_id,
                &completed_trigger_ids,
                &in_flight_releases,
            );
        let ready_continuation_ids: Vec<String> = matched_continuations
            .iter()
            .map(|c| c.id.clone())
            .collect();
        let continuation_goals: Vec<String> = matched_continuations
            .into_iter()
            .map(|c| c.goal)
            .collect();

        // 3. Inspect linked / project active `WorkflowRun`s after step sync
        let wf = self.inspect_batch_workflows(batch, &project_ids);

        // 4. Evaluate human-intervention / DAG-auto-promotion / multi-stage intent signals
        let has_auto_promoted_downstream =
            !batch.is_empty() && batch.iter().all(|e| e.has_auto_promoted_downstream);

        let has_hard_human_gate = batch.iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "error"
                    | "waiting_input"
                    | "stalled"
                    | "team_paused"
                    | "verification_failed"
                    | "ci_failed"
            )
        });
        let has_delivery_blocked = batch.iter().any(|e| e.kind == "delivery_blocked");
        // In HandsFree mode, a merge conflict (`delivery_blocked`) can be handed back to Master
        // within the hop budget to dispatch a `send_to_task` rebase fix; in Milestone/Supervised
        // it requires human intervention immediately.
        let requires_human_intervention = has_hard_human_gate
            || wf.workflow_requires_human_gate
            || (has_delivery_blocked && effective_autonomy != AutonomyLevel::HandsFree);

        let has_session_dispatched_settlement = batch.iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "done" | "delivered" | "team_completed" | "delivery_blocked"
            ) && self
                .continuation
                .is_dispatched_in_session(&session_id, &e.task_id)
        });

        let has_multi_stage_intent = !continuation_goals.is_empty()
            || wf.has_active_workflow_next_stage
            || (effective_autonomy == AutonomyLevel::HandsFree
                && (has_session_dispatched_settlement || has_delivery_blocked));

        let is_terminal_goal = wf.linked_workflow_completed
            && !wf.has_active_workflow_next_stage
            && continuation_goals.is_empty();

        let directive = self.continuation.evaluate_and_consume_callback(
            &session_id,
            CallbackContinuationContext {
                autonomy: effective_autonomy,
                is_terminal_goal,
                has_multi_stage_intent,
                requires_human_intervention,
                paused_by_user: false,
                has_auto_promoted_downstream,
                hops_used: 0,
                max_hops: settings.max_auto_orchestrator_hops,
            },
        );

        // Consume ready continuations ONLY when autonomous execution is actually authorized;
        // on PassiveSummaryOnly (e.g. Supervised, HumanInterventionRequired from another task in
        // the same batch, Milestone delivery_blocked, or HopBudgetExhausted), preserve them so
        // committed follow-up intents are NEVER silently dropped.
        let consumed_ready = if directive.is_autonomous() && !ready_continuation_ids.is_empty() {
            self.continuation
                .consume_ready_continuations_by_id(&session_id, &ready_continuation_ids)
                > 0
        } else {
            false
        };
        if mutated_partial || consumed_ready {
            self.emit_continuations_changed();
        }

        // 5. Assemble transient events summary & post-task receipt notes
        let (events_summary, post_task_notes) = assemble_batch_events_and_notes(batch, locale);

        let prompt = build_callback_prompt_with_context(
            &directive,
            &CallbackPromptContext {
                events_summary: &events_summary,
                batch_len: batch.len(),
                active_workflow_summary: wf.active_workflow_summary.as_deref(),
                continuation_goals: &continuation_goals,
                post_task_notes: &post_task_notes,
                lang: &settings.language,
            },
        );

        CallbackBatchPlan {
            session_id,
            effective_autonomy,
            directive,
            prompt,
            continuation_goals,
            post_task_notes,
        }
    }

    fn collect_batch_projects(
        &self,
        batch: &[SystemCallbackEvent],
    ) -> (HashSet<String>, Vec<Project>) {
        let mut project_ids: HashSet<String> = HashSet::new();
        for ev in batch {
            if let Some(ref pid) = ev.project_id {
                if !pid.trim().is_empty() {
                    project_ids.insert(pid.clone());
                }
            }
            if let Some(ref tid) = ev.team_id {
                if let Ok(members) = self.db.list_tasks_for_team(tid) {
                    for m in members {
                        if !m.project_id.trim().is_empty() {
                            project_ids.insert(m.project_id);
                        }
                    }
                }
            } else if ev.project_id.is_none() {
                if let Ok(Some(task)) = self.db.get_task(&ev.task_id) {
                    if !task.project_id.trim().is_empty() {
                        project_ids.insert(task.project_id);
                    }
                }
            }
        }
        let mut projects: Vec<Project> = Vec::with_capacity(project_ids.len());
        for pid in &project_ids {
            if let Ok(Some(p)) = self.db.get_project(pid) {
                projects.push(p);
            }
        }
        (project_ids, projects)
    }

    fn inspect_batch_workflows(
        &self,
        batch: &[SystemCallbackEvent],
        project_ids: &HashSet<String>,
    ) -> BatchWorkflowInspection {
        let all_runs = self.db.list_workflow_runs(None).unwrap_or_default();
        let linked_run_ids: HashSet<&str> = batch
            .iter()
            .filter_map(|e| e.workflow_run_id.as_deref())
            .collect();
        let mut active_workflow_lines: Vec<String> = Vec::new();
        let mut has_active_workflow_next_stage = false;
        let mut workflow_requires_human_gate = false;
        let mut linked_workflow_completed = false;

        for run in &all_runs {
            let is_linked = linked_run_ids.contains(run.id.as_str())
                || run.steps.iter().any(|s| {
                    batch.iter().any(|ev| {
                        s.linked_task_id.as_deref() == Some(ev.task_id.as_str())
                            || (ev.team_id.is_some() && s.linked_team_id == ev.team_id)
                    })
                });
            let matches_project = project_ids.contains(&run.project_id);

            match run.status {
                WorkflowRunStatus::Running
                | WorkflowRunStatus::Verifying
                | WorkflowRunStatus::Delivering
                    if is_linked || matches_project =>
                {
                    has_active_workflow_next_stage = true;
                    active_workflow_lines.push(format_workflow_run_summary(run));
                }
                WorkflowRunStatus::AwaitingGate | WorkflowRunStatus::Paused if is_linked => {
                    workflow_requires_human_gate = true;
                    active_workflow_lines.push(format_workflow_run_summary(run));
                }
                WorkflowRunStatus::Completed if is_linked => {
                    linked_workflow_completed = true;
                    active_workflow_lines.push(format_workflow_run_summary(run));
                }
                _ => {}
            }
        }

        BatchWorkflowInspection {
            active_workflow_summary: (!active_workflow_lines.is_empty())
                .then(|| active_workflow_lines.join("\n")),
            has_active_workflow_next_stage,
            workflow_requires_human_gate,
            linked_workflow_completed,
        }
    }
}

fn assemble_batch_events_and_notes(
    batch: &[SystemCallbackEvent],
    locale: Locale,
) -> (String, Vec<String>) {
    let mut events_summary = String::new();
    let mut post_task_notes: Vec<String> = Vec::new();
    for (idx, ev) in batch.iter().enumerate() {
        if let Some(note) = format_post_task_outcome_note(ev, locale) {
            post_task_notes.push(note);
        }
        events_summary.push_str(&format!(
            "{}. [{}] 任务《{}》(task_id: {}) — 事件类型: {}\n{}\n\n",
            idx + 1,
            ev.project_name,
            ev.task_title,
            ev.task_id,
            ev.kind,
            ev.detail
        ));
    }
    (events_summary, post_task_notes)
}

#[cfg(test)]
mod tests {
    use super::super::policy::PassiveCallbackReason;
    use super::super::test_support::setup_continuation_test_orch;
    use super::*;
    use crate::models::DeliveryPolicy;
    use chrono::Utc;

    #[tokio::test]
    async fn test_hands_free_send_to_task_continuation_cancel_and_hop_fuse() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let mut settings = db.load_settings().unwrap();
        settings.default_autonomy_level = AutonomyLevel::Milestone;
        settings.max_auto_orchestrator_hops = 3;
        db.save_settings(&settings).unwrap();

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-hf".into(),
            name: "baton".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: now,
        })
        .unwrap();

        let session_key = orch.active_master_session_key();
        // 1. Explicit `continuation_goal` registered on send_to_task (rebase -> merge/cleanup/build)
        orch.continuation.register_continuation_intent(
            &session_key,
            vec!["task-rebase".to_string()],
            "合并主分支、清理 worktree 并派发构建新包".to_string(),
        );
        let ev1 = SystemCallbackEvent::new(
            "task-rebase",
            "baton",
            "Rebase main",
            "done",
            "已完成 rebase main，无冲突",
        )
        .with_project_id("proj-hf");

        let plan1 = orch.resolve_callback_batch_plan(std::slice::from_ref(&ev1));
        assert_eq!(plan1.effective_autonomy, AutonomyLevel::HandsFree);
        assert_eq!(
            plan1.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 1,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );
        assert!(plan1.prompt.contains("[待衔接目标]"));
        assert!(plan1.prompt.contains("合并主分支、清理 worktree 并派发构建新包"));
        assert!(plan1.prompt.contains("HandsFree"));
        assert!(!plan1.prompt.contains("无需调用任何工具"));

        // 2. Implicit HandsFree fallback: even without explicit `continuation_goal`, a session-
        //    dispatched `send_to_task` completion still gets bounded AutonomousContinue review.
        orch.record_turn_dispatched_task("task-build");
        let ev2 = SystemCallbackEvent::new(
            "task-build",
            "baton",
            "Build app",
            "done",
            "构建成功",
        )
        .with_project_id("proj-hf");
        let plan2 = orch.resolve_callback_batch_plan(std::slice::from_ref(&ev2));
        assert_eq!(
            plan2.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 2,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );

        // 3. Hop 3 succeeds, hop 4 trips circuit breaker
        let plan3 = orch.resolve_callback_batch_plan(std::slice::from_ref(&ev2));
        assert_eq!(
            plan3.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 3,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );
        let plan4 = orch.resolve_callback_batch_plan(std::slice::from_ref(&ev2));
        assert_eq!(
            plan4.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HopBudgetExhausted {
                    hops_used: 3,
                    max_hops: 3,
                }
            }
        );
        assert!(plan4.prompt.contains("无需调用任何工具"));

        // 4. New user turn resets hop budget; user cancel immediately pauses autonomous continuation
        orch.continuation.on_new_user_turn(&session_key);
        assert_eq!(orch.continuation.hops_used(&session_key), 0);

        orch.cancel_master_turn();
        let paused_plan = orch.resolve_callback_batch_plan(std::slice::from_ref(&ev2));
        assert_eq!(
            paused_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::PausedByUser
            }
        );
        assert_eq!(orch.continuation.hops_used(&session_key), 0);

        // Next user turn clears pause fence and re-enables hop 1
        orch.continuation.on_new_user_turn(&session_key);
        let resumed_plan = orch.resolve_callback_batch_plan(&[ev2]);
        assert_eq!(
            resumed_plan.directive,
            CallbackDirective::AutonomousContinue {
                hop_number: 1,
                max_hops: 3,
                autonomy: AutonomyLevel::HandsFree,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_supervised_milestone_dag_guard_mixed_batch_and_workflow_gate() {
        let (dir, db, orch) = setup_continuation_test_orch();
        let now = Utc::now().timestamp_millis();
        let sup_dir = dir.join("sup");
        let ms_dir = dir.join("ms");
        let hf_dir = dir.join("hf");
        std::fs::create_dir_all(&sup_dir).unwrap();
        std::fs::create_dir_all(&ms_dir).unwrap();
        std::fs::create_dir_all(&hf_dir).unwrap();

        db.upsert_project(&Project {
            id: "proj-sup".into(),
            name: "sup-repo".into(),
            path: sup_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::Supervised),
            created_at: now,
        })
        .unwrap();
        db.upsert_project(&Project {
            id: "proj-ms".into(),
            name: "ms-repo".into(),
            path: ms_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: now,
        })
        .unwrap();
        db.upsert_project(&Project {
            id: "proj-hf2".into(),
            name: "hf-repo".into(),
            path: hf_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: now,
        })
        .unwrap();

        let session_key = orch.active_master_session_key();

        // 1. Supervised ALWAYS stays passive even with explicit continuation_goal
        orch.continuation.register_continuation_intent(
            &session_key,
            vec!["t-sup".to_string()],
            "尝试续推".to_string(),
        );
        let sup_ev = SystemCallbackEvent::new("t-sup", "sup-repo", "Task", "done", "ok")
            .with_project_id("proj-sup");
        let sup_plan = orch.resolve_callback_batch_plan(std::slice::from_ref(&sup_ev));
        assert_eq!(
            sup_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::SupervisedMode
            }
        );
        assert_eq!(orch.continuation.hops_used(&session_key), 0);

        // 2. Mixed batch (Supervised + HandsFree) conservatively resolves to Supervised
        orch.record_turn_dispatched_task("t-hf");
        let hf_ev = SystemCallbackEvent::new("t-hf", "hf-repo", "HF Task", "done", "ok")
            .with_project_id("proj-hf2");
        let mixed_plan = orch.resolve_callback_batch_plan(&[sup_ev, hf_ev.clone()]);
        assert_eq!(mixed_plan.effective_autonomy, AutonomyLevel::Supervised);
        assert_eq!(
            mixed_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::SupervisedMode
            }
        );

        // 3. Milestone without continuation_goal/workflow stays passive (zero noise)
        orch.record_turn_dispatched_task("t-ms-solo");
        let ms_solo = SystemCallbackEvent::new("t-ms-solo", "ms-repo", "Solo", "done", "ok")
            .with_project_id("proj-ms");
        let ms_solo_plan = orch.resolve_callback_batch_plan(&[ms_solo]);
        assert_eq!(
            ms_solo_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::NoPendingContinuation
            }
        );

        // 4. DAG auto-promoted downstream prevents premature double-dispatch even in HandsFree
        let dag_ev = SystemCallbackEvent::new("t-hf", "hf-repo", "Upstream", "done", "ok")
            .with_project_id("proj-hf2")
            .with_auto_promoted_downstream(true);
        let dag_plan = orch.resolve_callback_batch_plan(&[dag_ev]);
        assert_eq!(
            dag_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::AutoPromotedDownstream
            }
        );

        // 5. WorkflowRun reaching ReleaseCheckpoint (AwaitingGate) ALWAYS halts for human gate
        let run = orch
            .start_workflow_run(
                "proj-hf2",
                Some(&session_key),
                "发布版本",
                vec![
                    crate::services::workflow_service::WorkflowStepSpec {
                        name: "实现".into(),
                        kind: crate::models::WorkflowStepKind::Implement,
                        linked_task_id: Some("t-wf-1".into()),
                        linked_team_id: None,
                        on_failure: crate::models::WorkflowFailurePolicy::Pause,
                        max_retries: None,
                        command: None,
                        irreversible: false,
                        summary: None,
                    },
                    crate::services::workflow_service::WorkflowStepSpec {
                        name: "正式发布".into(),
                        kind: crate::models::WorkflowStepKind::ReleaseCheckpoint,
                        linked_task_id: None,
                        linked_team_id: None,
                        on_failure: crate::models::WorkflowFailurePolicy::Pause,
                        max_retries: None,
                        command: Some("pnpm run release:local".into()),
                        irreversible: true,
                        summary: None,
                    },
                ],
                None,
            )
            .unwrap();

        let wf_ev = SystemCallbackEvent::new("t-wf-1", "hf-repo", "Impl", "done", "coded")
            .with_project_id("proj-hf2")
            .with_workflow(Some(run.id.clone()), Some(run.steps[0].id.clone()));
        let wf_plan = orch.resolve_callback_batch_plan(&[wf_ev]);
        // Step 0 was synced to Passed -> step 1 entered AwaitingGate -> MUST require human intervention
        let updated_run = orch.get_workflow_run(&run.id).unwrap().unwrap();
        assert_eq!(updated_run.status, WorkflowRunStatus::AwaitingGate);
        assert_eq!(
            wf_plan.directive,
            CallbackDirective::PassiveSummaryOnly {
                reason: PassiveCallbackReason::HumanInterventionRequired
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
