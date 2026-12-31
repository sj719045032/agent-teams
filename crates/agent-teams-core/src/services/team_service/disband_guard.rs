//! Orthogonal team closure & safe disbandment preflight guard (`AGENTS.md §1.2`).
//!
//! Evaluates whether a collaboration team still has active long-horizon workflows,
//! unconsumed continuation goals, active/waiting/standby members, or unmerged worktrees /
//! open PRs / unreviewed changes before disbanding or batch-cleaning completed teams.

use super::TeamService;
use crate::models::{
    ArchiveRiskLevel, BatchDisbandTeamsReport, DisbandTeamOutcome, SkippedDisbandTeamItem, Task,
    TaskArchiveRiskReason, Team, TeamClosureStage, TeamDisbandMemberRisk, TeamDisbandPreflight,
    TeamDisbandRiskReason, TeamStatus,
};
use crate::services::task_service::{evaluate_task_archive_preflight, TaskArchiveEvalContext};
use anyhow::{anyhow, Result};
use std::collections::HashSet;

fn push_unique_reason(reasons: &mut Vec<TeamDisbandRiskReason>, reason: TeamDisbandRiskReason) {
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

/// Pure single-source-of-truth evaluator for orthogonal team closure stage and disband safety.
pub fn evaluate_team_disband_preflight(
    team: &Team,
    members: &[Task],
    ctx: &TaskArchiveEvalContext<'_>,
) -> TeamDisbandPreflight {
    if team.is_disbanded() {
        return TeamDisbandPreflight {
            team_id: team.id.clone(),
            team_title: team.title.clone(),
            status: team.status.clone(),
            closure_stage: TeamClosureStage::Disbanded,
            risk_level: ArchiveRiskLevel::Safe,
            safe_for_batch_cleanup: false,
            requires_high_risk_confirmation: false,
            reasons: Vec::new(),
            active_workflow_ids: Vec::new(),
            pending_continuation_ids: Vec::new(),
            affected_members: Vec::new(),
            detail: "协作小队已解散".to_string(),
        };
    }

    let mut reasons: Vec<TeamDisbandRiskReason> = Vec::new();
    let mut active_workflow_ids: Vec<String> = Vec::new();
    let mut pending_continuation_ids: Vec<String> = Vec::new();
    let mut affected_members: Vec<TeamDisbandMemberRisk> = Vec::new();

    // 1. Team-level active long-horizon workflows linked directly via `step.linked_team_id`.
    for run in ctx.active_workflows {
        if run.status.is_terminal() {
            continue;
        }
        if run
            .steps
            .iter()
            .any(|s| s.linked_team_id.as_deref() == Some(team.id.as_str()))
            && !active_workflow_ids.contains(&run.id)
        {
            active_workflow_ids.push(run.id.clone());
        }
    }

    // 2. Team-level pending continuation goals (`team:<team_id>`).
    let team_trigger_key = format!("team:{}", team.id);
    for cont in ctx.pending_continuations {
        if cont.trigger_ids.iter().any(|tr| tr == &team_trigger_key)
            && !pending_continuation_ids.contains(&cont.id)
        {
            pending_continuation_ids.push(cont.id.clone());
        }
    }

    // 3. Evaluate each member using the single-source-of-truth task preflight evaluator.
    let mut any_non_terminal_member = false;
    let mut any_stopped_or_error_member = false;

    for member in members {
        if member.is_non_terminal() || ctx.pending_approval_task_ids.contains(&member.id) {
            any_non_terminal_member = true;
        }
        if member
            .status_enum()
            .is_some_and(crate::models::TaskStatus::is_stopped_or_error)
        {
            any_stopped_or_error_member = true;
        }

        let mp = evaluate_task_archive_preflight(member, ctx);
        for wf_id in &mp.active_workflow_ids {
            if !active_workflow_ids.contains(wf_id) {
                active_workflow_ids.push(wf_id.clone());
            }
        }
        for cont_id in &mp.pending_continuation_ids {
            if !pending_continuation_ids.contains(cont_id) {
                pending_continuation_ids.push(cont_id.clone());
            }
        }

        if !mp.reasons.is_empty() {
            let member_name = if member.member_name.trim().is_empty() {
                member.title.clone()
            } else {
                member.member_name.clone()
            };
            for r in &mp.reasons {
                match r {
                    TaskArchiveRiskReason::ActiveWorkflow => {
                        push_unique_reason(&mut reasons, TeamDisbandRiskReason::ActiveWorkflow);
                    }
                    TaskArchiveRiskReason::PendingContinuation => {
                        push_unique_reason(
                            &mut reasons,
                            TeamDisbandRiskReason::PendingContinuation,
                        );
                    }
                    TaskArchiveRiskReason::RunningOrQueued => {
                        push_unique_reason(&mut reasons, TeamDisbandRiskReason::ActiveMembers);
                    }
                    TaskArchiveRiskReason::WaitingInput => {
                        push_unique_reason(
                            &mut reasons,
                            TeamDisbandRiskReason::WaitingInputMembers,
                        );
                    }
                    TaskArchiveRiskReason::Standby => {
                        push_unique_reason(&mut reasons, TeamDisbandRiskReason::StandbyMembers);
                    }
                    TaskArchiveRiskReason::UnmergedWorktree => {
                        push_unique_reason(&mut reasons, TeamDisbandRiskReason::UnmergedWorktree);
                    }
                    TaskArchiveRiskReason::OpenPr => {
                        push_unique_reason(&mut reasons, TeamDisbandRiskReason::OpenPr);
                    }
                    TaskArchiveRiskReason::UnreviewedChanges => {
                        push_unique_reason(&mut reasons, TeamDisbandRiskReason::UnreviewedChanges);
                    }
                }
            }
            affected_members.push(TeamDisbandMemberRisk {
                task_id: member.id.clone(),
                member_name,
                status: member.status.clone(),
                branch_name: member.branch_name.clone(),
                pr_url: member.pr_url.clone(),
                reasons: mp.reasons,
            });
        }
    }

    if !active_workflow_ids.is_empty() {
        push_unique_reason(&mut reasons, TeamDisbandRiskReason::ActiveWorkflow);
    }
    if !pending_continuation_ids.is_empty() {
        push_unique_reason(&mut reasons, TeamDisbandRiskReason::PendingContinuation);
    }

    let has_hard_protection = reasons.iter().any(|r| r.is_hard_protected());
    let has_delivery_pending = reasons.iter().any(|r| r.is_delivery_pending());

    let closure_stage = if !active_workflow_ids.is_empty() || !pending_continuation_ids.is_empty() {
        TeamClosureStage::OrchestrationActive
    } else if any_non_terminal_member {
        TeamClosureStage::InProgress
    } else if team.has_status(TeamStatus::Paused) || any_stopped_or_error_member {
        TeamClosureStage::NeedsAttention
    } else if has_delivery_pending {
        TeamClosureStage::PendingAcceptance
    } else if team.has_status(TeamStatus::Completed) {
        TeamClosureStage::Closed
    } else {
        TeamClosureStage::InProgress
    };

    let risk_level = if has_hard_protection {
        ArchiveRiskLevel::Protected
    } else if has_delivery_pending {
        ArchiveRiskLevel::HighRisk
    } else {
        ArchiveRiskLevel::Safe
    };

    let safe_for_batch_cleanup =
        team.has_status(TeamStatus::Completed) && risk_level == ArchiveRiskLevel::Safe;
    let requires_high_risk_confirmation = risk_level != ArchiveRiskLevel::Safe;
    let detail = format_team_risk_detail(&reasons, &affected_members);

    TeamDisbandPreflight {
        team_id: team.id.clone(),
        team_title: team.title.clone(),
        status: team.status.clone(),
        closure_stage,
        risk_level,
        safe_for_batch_cleanup,
        requires_high_risk_confirmation,
        reasons,
        active_workflow_ids,
        pending_continuation_ids,
        affected_members,
        detail,
    }
}

pub fn format_team_risk_reason_label(reason: TeamDisbandRiskReason) -> &'static str {
    match reason {
        TeamDisbandRiskReason::ActiveWorkflow => "仍关联活跃长程工作流",
        TeamDisbandRiskReason::PendingContinuation => "仍绑定待衔接后续目标",
        TeamDisbandRiskReason::ActiveMembers => "仍有成员正在运行或排队中",
        TeamDisbandRiskReason::WaitingInputMembers => "仍有成员等待审批或用户输入",
        TeamDisbandRiskReason::StandbyMembers => "仍有成员处于待命状态",
        TeamDisbandRiskReason::UnmergedWorktree => "成员仍有未合入/未清理的 Worktree 分支改动",
        TeamDisbandRiskReason::OpenPr => "成员关联 PR 尚未合并清理",
        TeamDisbandRiskReason::UnreviewedChanges => "成员仍有待验收的代码改动",
    }
}

fn format_team_risk_detail(
    reasons: &[TeamDisbandRiskReason],
    affected_members: &[TeamDisbandMemberRisk],
) -> String {
    if reasons.is_empty() {
        return "小队无活跃规划或未合入 Worktree 改动，可安全解散".to_string();
    }
    let labels: Vec<&'static str> = reasons
        .iter()
        .map(|r| format_team_risk_reason_label(*r))
        .collect();
    let member_hints: Vec<String> = affected_members
        .iter()
        .take(4)
        .map(|m| {
            if let Some(ref br) = m.branch_name {
                format!("@{} ({})", m.member_name, br)
            } else {
                format!("@{}", m.member_name)
            }
        })
        .collect();
    if member_hints.is_empty() {
        format!("高风险解散：{}", labels.join("；"))
    } else {
        format!(
            "高风险解散：{}（涉及成员：{}）",
            labels.join("；"),
            member_hints.join("、")
        )
    }
}

fn team_matches_project_filter(members: &[Task], filter: &str) -> bool {
    let needle = filter.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    members.iter().any(|m| {
        m.project_id.to_ascii_lowercase() == needle || m.project_name.to_ascii_lowercase() == needle
    })
}

impl TeamService {
    /// Runs a read-only disband safety preflight check for a collaboration team.
    pub fn preflight_disband_team(&self, team_id: &str) -> Result<TeamDisbandPreflight> {
        self.preflight_disband_team_internal(team_id, true)
    }

    fn preflight_disband_team_internal(
        &self,
        team_id: &str,
        check_git_worktree: bool,
    ) -> Result<TeamDisbandPreflight> {
        let team = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        let members = self.db.list_tasks_for_team(team_id)?;
        let (active_workflows, pending_continuations, pending_approval_task_ids) =
            self.task_service.collect_archive_eval_snapshot();
        let ctx = TaskArchiveEvalContext {
            active_workflows: &active_workflows,
            pending_continuations: &pending_continuations,
            pending_approval_task_ids: &pending_approval_task_ids,
            check_git_worktree,
        };
        Ok(evaluate_team_disband_preflight(&team, &members, &ctx))
    }

    /// Disbands a team with preflight safety enforcement:
    /// - When `force == false` and the team has unmerged worktrees, open PRs, unreviewed changes,
    ///   active workflows, pending continuations, or live/waiting/standby members, blocks silent
    ///   disbandment and returns `DisbandTeamOutcome { disbanded: false, preflight, .. }`.
    /// - When `force == true`, skips redundant disk Git scanning during preflight (DB snapshot
    ///   only) and executes fast-path disbandment directly.
    pub fn disband_team_safe(&self, team_id: &str, force: bool) -> Result<DisbandTeamOutcome> {
        let preflight = self.preflight_disband_team_internal(team_id, !force)?;
        if preflight.closure_stage == TeamClosureStage::Disbanded {
            let team = self.db.get_team(team_id)?;
            return Ok(DisbandTeamOutcome {
                disbanded: true,
                forced: false,
                team,
                preflight,
            });
        }
        if !force && preflight.requires_high_risk_confirmation {
            return Ok(DisbandTeamOutcome {
                disbanded: false,
                forced: false,
                team: None,
                preflight,
            });
        }
        let team = self.disband_team(team_id)?;
        Ok(DisbandTeamOutcome {
            disbanded: true,
            forced: force,
            team: Some(team),
            preflight,
        })
    }

    /// Safely batch-cleans completed teams:
    /// - ONLY disbands `TeamStatus::Completed` teams with `ArchiveRiskLevel::Safe` (no unmerged
    ///   worktrees, no open PRs, no unreviewed diffs, no active workflow/continuation, no live/waiting/standby members).
    /// - Automatically skips and reports every team that still has unmerged deliverables or active planning links.
    /// - Emits a single coalesced `tasks-updated` + `teams-updated` broadcast after all teams finish.
    pub fn disband_completed_teams(
        &self,
        team_ids: Option<&[String]>,
        project_filter: Option<&str>,
    ) -> Result<BatchDisbandTeamsReport> {
        let teams = self.db.list_active_teams()?;
        let (active_workflows, pending_continuations, pending_approval_task_ids) =
            self.task_service.collect_archive_eval_snapshot();
        let ctx = TaskArchiveEvalContext {
            active_workflows: &active_workflows,
            pending_continuations: &pending_continuations,
            pending_approval_task_ids: &pending_approval_task_ids,
            check_git_worktree: true,
        };

        let target_id_set: Option<HashSet<&str>> = team_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| ids.iter().map(String::as_str).collect());

        let candidate_teams: Vec<Team> = teams
            .into_iter()
            .filter(|team| {
                if team.is_disbanded() {
                    return false;
                }
                let explicitly_requested = target_id_set
                    .as_ref()
                    .map(|set| set.contains(team.id.as_str()));
                if explicitly_requested == Some(false) {
                    return false;
                }
                explicitly_requested.is_some() || team.has_status(TeamStatus::Completed)
            })
            .collect();

        // Batch-fetch members for all candidate teams in a single SQLite query (zero N+1, Fail-Closed).
        let candidate_team_ids: Vec<String> =
            candidate_teams.iter().map(|t| t.id.clone()).collect();
        let mut members_by_team = self.db.list_tasks_for_teams(&candidate_team_ids)?;

        let mut disbanded_ids = Vec::new();
        let mut skipped = Vec::new();
        let mut protected_skipped_count = 0usize;
        let mut unmerged_skipped_count = 0usize;

        for team in candidate_teams {
            let members = members_by_team.remove(&team.id).unwrap_or_default();
            if let Some(pf) = project_filter {
                if !team_matches_project_filter(&members, pf) {
                    continue;
                }
            }

            let preflight = evaluate_team_disband_preflight(&team, &members, &ctx);
            if !preflight.safe_for_batch_cleanup {
                if preflight.risk_level == ArchiveRiskLevel::Protected
                    || !team.has_status(TeamStatus::Completed)
                {
                    protected_skipped_count += 1;
                } else {
                    unmerged_skipped_count += 1;
                }
                skipped.push(SkippedDisbandTeamItem {
                    team_id: team.id,
                    title: team.title,
                    status: team.status,
                    closure_stage: preflight.closure_stage,
                    risk_level: preflight.risk_level,
                    reasons: preflight.reasons,
                    detail: preflight.detail,
                });
                continue;
            }

            if self.disband_team_internal(&team.id, false).is_ok() {
                disbanded_ids.push(team.id);
            }
        }

        if !disbanded_ids.is_empty() {
            self.task_service.emit_tasks_changed();
            self.emit_teams_changed();
        }

        Ok(BatchDisbandTeamsReport {
            disbanded_count: disbanded_ids.len(),
            skipped_count: skipped.len(),
            protected_skipped_count,
            unmerged_skipped_count,
            disbanded_ids,
            skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::NoopHostBridge;
    use crate::mcp::master_tools::execute_tool;
    use crate::models::{
        AutonomyLevel, DeliveryPolicy, Project, TaskStatus, WorkflowFailurePolicy, WorkflowRun,
        WorkflowRunStatus, WorkflowStep, WorkflowStepKind, WorkflowStepStatus, ISOLATION_DIRECT,
        ISOLATION_WORKTREE, ISOLATION_WORKTREE_CLEANED,
    };
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use serde_json::{json, Value};
    use std::process::Command;
    use std::sync::Arc;
    use uuid::Uuid;

    fn make_team(id: &str, status: TeamStatus) -> Team {
        let now = Utc::now().timestamp_millis();
        Team {
            id: id.to_string(),
            title: format!("Team {}", id),
            goal: "team goal".to_string(),
            status: status.as_str().to_string(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 1,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn make_member(
        id: &str,
        team_id: &str,
        member_name: &str,
        project_id: &str,
        status: TaskStatus,
        isolation: &str,
        workdir: &str,
    ) -> Task {
        let now = Utc::now().timestamp_millis();
        Task {
            id: id.to_string(),
            project_id: project_id.to_string(),
            project_name: "demo".to_string(),
            title: format!("@{} task", member_name),
            prompt: "work".to_string(),
            status: status.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: isolation.to_string(),
            workdir: workdir.to_string(),
            branch_name: if isolation == ISOLATION_WORKTREE {
                Some(format!("feat/{}", id))
            } else {
                None
            },
            base_branch: Some("main".to_string()),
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
            team_id: Some(team_id.to_string()),
            member_name: member_name.to_string(),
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

    #[tokio::test]
    async fn test_team_disband_preflight_and_batch_cleanup_block_unmerged_worktree_and_active_plans() {
        let root = std::env::temp_dir().join(format!("baton-team-guard-{}", Uuid::new_v4()));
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
        std::fs::write(repo_dir.join("README.md"), "base\n").unwrap();
        run_git(&repo_dir, &["add", "."]);
        run_git(&repo_dir, &["commit", "-m", "init"]);

        let wt_unmerged = root.join("wt-team-unmerged");
        run_git(
            &repo_dir,
            &[
                "worktree",
                "add",
                "-b",
                "feat/m-unmerged",
                wt_unmerged.to_str().unwrap(),
            ],
        );
        std::fs::write(wt_unmerged.join("change.rs"), "fn main() {}\n").unwrap();

        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let proj_id = "proj-team".to_string();
        db.upsert_project(&Project {
            id: proj_id.clone(),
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
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        // Team 1: Completed & fully cleaned -> safe for batch cleanup
        let t_safe = make_team("team-safe", TeamStatus::Completed);
        db.insert_team(&t_safe).unwrap();
        let m_safe = make_member(
            "m-safe",
            "team-safe",
            "coder",
            &proj_id,
            TaskStatus::Done,
            ISOLATION_WORKTREE_CLEANED,
            repo_dir.to_str().unwrap(),
        );
        db.insert_task(&m_safe).unwrap();

        // Team 2: Completed, but member still has unmerged worktree on disk -> HighRisk (blocked!)
        let t_unmerged = make_team("team-unmerged", TeamStatus::Completed);
        db.insert_team(&t_unmerged).unwrap();
        let m_unmerged = make_member(
            "m-unmerged",
            "team-unmerged",
            "coder",
            &proj_id,
            TaskStatus::Done,
            ISOLATION_WORKTREE,
            wt_unmerged.to_str().unwrap(),
        );
        db.insert_task(&m_unmerged).unwrap();

        // Team 3: Completed, but linked to active WorkflowRun & continuation_goal -> Protected (blocked!)
        let t_plan = make_team("team-plan", TeamStatus::Completed);
        db.insert_team(&t_plan).unwrap();
        let m_plan = make_member(
            "m-plan",
            "team-plan",
            "coder",
            &proj_id,
            TaskStatus::Done,
            ISOLATION_DIRECT,
            repo_dir.to_str().unwrap(),
        );
        db.insert_task(&m_plan).unwrap();
        let now = Utc::now().timestamp_millis();
        db.create_workflow_run(&WorkflowRun {
            id: "wf-team".to_string(),
            project_id: proj_id.clone(),
            session_id: None,
            goal: "team workflow".to_string(),
            autonomy_level: AutonomyLevel::Milestone,
            status: WorkflowRunStatus::Running,
            current_step_index: 0,
            max_hops: 5,
            hops_used: 0,
            checkpoint_policy: "milestone".to_string(),
            runbook_id: None,
            created_at: now,
            updated_at: now,
            steps: vec![WorkflowStep {
                id: "wf-team-s0".to_string(),
                workflow_run_id: "wf-team".to_string(),
                step_index: 0,
                name: "Review".to_string(),
                kind: WorkflowStepKind::TeamReview,
                status: WorkflowStepStatus::Running,
                linked_task_id: None,
                linked_team_id: Some("team-plan".to_string()),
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
        })
        .unwrap();
        orch.continuation.register_continuation_intent(
            "__global__",
            vec!["team:team-plan".to_string()],
            "合并并发布".to_string(),
        );

        // Preflight checks
        let pf_safe = orch.preflight_disband_team("team-safe").unwrap();
        assert_eq!(pf_safe.closure_stage, TeamClosureStage::Closed);
        assert_eq!(pf_safe.risk_level, ArchiveRiskLevel::Safe);
        assert!(pf_safe.safe_for_batch_cleanup);

        let pf_unmerged = orch.preflight_disband_team("team-unmerged").unwrap();
        assert_eq!(pf_unmerged.closure_stage, TeamClosureStage::PendingAcceptance);
        assert_eq!(pf_unmerged.risk_level, ArchiveRiskLevel::HighRisk);
        assert!(!pf_unmerged.safe_for_batch_cleanup);
        assert!(pf_unmerged
            .reasons
            .contains(&TeamDisbandRiskReason::UnmergedWorktree));

        let pf_plan = orch.preflight_disband_team("team-plan").unwrap();
        assert_eq!(pf_plan.closure_stage, TeamClosureStage::OrchestrationActive);
        assert_eq!(pf_plan.risk_level, ArchiveRiskLevel::Protected);
        assert!(pf_plan
            .reasons
            .contains(&TeamDisbandRiskReason::ActiveWorkflow));
        assert!(pf_plan
            .reasons
            .contains(&TeamDisbandRiskReason::PendingContinuation));

        // Batch cleanup of completed teams disbands ONLY team-safe, skips team-unmerged & team-plan
        let report = orch.disband_completed_teams(None, None).unwrap();
        assert_eq!(report.disbanded_ids, vec!["team-safe".to_string()]);
        assert_eq!(report.skipped_count, 2);
        assert_eq!(report.unmerged_skipped_count, 1);
        assert_eq!(report.protected_skipped_count, 1);
        assert!(db.get_team("team-safe").unwrap().unwrap().is_disbanded());
        assert!(!db.get_team("team-unmerged").unwrap().unwrap().is_disbanded());
        assert!(!db.get_team("team-plan").unwrap().unwrap().is_disbanded());

        // Single disband via Master MCP blocks unmerged team without force, succeeds with force: true
        // while still preserving the dirty worktree on disk
        let mcp_blocked_raw =
            execute_tool(&orch, "disband_team", &json!({ "team_id": "team-unmerged" })).unwrap();
        let mcp_blocked: Value = serde_json::from_str(&mcp_blocked_raw).unwrap();
        assert_eq!(mcp_blocked["disbanded"], json!(false));
        assert_eq!(mcp_blocked["blocked"], json!(true));
        assert!(!db.get_team("team-unmerged").unwrap().unwrap().is_disbanded());

        let mcp_forced_raw = execute_tool(
            &orch,
            "disband_team",
            &json!({ "team_id": "team-unmerged", "force": true }),
        )
        .unwrap();
        let mcp_forced: Value = serde_json::from_str(&mcp_forced_raw).unwrap();
        assert_eq!(mcp_forced["disbanded"], json!(true));
        assert_eq!(mcp_forced["forced"], json!(true));
        assert!(db.get_team("team-unmerged").unwrap().unwrap().is_disbanded());
        assert!(
            wt_unmerged.exists(),
            "forced disband must still preserve dirty worktree on disk"
        );

        // User-facing team risk reason labels must not leak internal identifiers
        for reason in [
            TeamDisbandRiskReason::ActiveWorkflow,
            TeamDisbandRiskReason::PendingContinuation,
            TeamDisbandRiskReason::ActiveMembers,
            TeamDisbandRiskReason::WaitingInputMembers,
            TeamDisbandRiskReason::StandbyMembers,
            TeamDisbandRiskReason::UnmergedWorktree,
            TeamDisbandRiskReason::OpenPr,
            TeamDisbandRiskReason::UnreviewedChanges,
        ] {
            let label = format_team_risk_reason_label(reason);
            assert!(!label.contains("continuation_goal"));
            assert!(!label.contains("standby"));
        }

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn test_batch_disband_completed_teams_coalesces_events_to_single_broadcast() {
        struct CountingHost {
            events: std::sync::Mutex<Vec<String>>,
        }
        impl crate::host::HostBridge for CountingHost {
            fn emit_event(&self, event: &str, _payload: serde_json::Value) {
                self.events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(event.to_string());
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let root = std::env::temp_dir().join(format!("baton-batch-emit-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let host = Arc::new(CountingHost {
            events: std::sync::Mutex::new(Vec::new()),
        });
        let proj_id = "proj-batch".to_string();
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
            Arc::clone(&host) as Arc<dyn crate::host::HostBridge>,
            tokio::runtime::Handle::current(),
        );

        for i in 0..5 {
            let tid = format!("batch-team-{}", i);
            db.insert_team(&make_team(&tid, TeamStatus::Completed))
                .unwrap();
            db.insert_task(&make_member(
                &format!("batch-m-{}", i),
                &tid,
                "coder",
                &proj_id,
                TaskStatus::Done,
                ISOLATION_WORKTREE_CLEANED,
                root.to_str().unwrap(),
            ))
            .unwrap();
        }

        // Clear any startup events before measuring batch disband broadcasts
        host.events.lock().unwrap().clear();

        let report = orch.disband_completed_teams(None, None).unwrap();
        assert_eq!(report.disbanded_count, 5);

        let emitted = host.events.lock().unwrap().clone();
        let teams_updated_count = emitted.iter().filter(|e| e.as_str() == "teams-updated").count();
        let tasks_updated_count = emitted.iter().filter(|e| e.as_str() == "tasks-updated").count();
        assert_eq!(
            teams_updated_count, 1,
            "batch disbanding 5 teams must emit teams-updated exactly ONCE, got: {:?}",
            emitted
        );
        assert_eq!(
            tasks_updated_count, 1,
            "batch disbanding 5 teams must emit tasks-updated exactly ONCE, got: {:?}",
            emitted
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
