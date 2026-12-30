//! Single-source-of-truth Needs Attention inbox aggregation (`AttentionService`).
//!
//! Aggregates all items requiring human intervention directly from backend state machines:
//! 1. `PendingApproval`: live worker permission approvals, interactive questions, and
//!    irreversible `workflow_gate` checkpoints (`ApprovalBroker`).
//! 2. `VerificationExhausted`: completed writable tasks whose latest deterministic
//!    `VerificationReceipt` failed for the project's active `verify_command` and whose
//!    `verify_retries_used` has reached `clamp_auto_verify_retries(max_auto_verify_retries)`.
//! 3. `ReadyForDelivery`: completed writable tasks (excluding disbanded or still-running
//!    teams, cleaned worktrees, shared team reviewers, built-in general workspace, and tasks
//!    that already opened a PR) carrying local code changes awaiting review & delivery.

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{
    clamp_auto_verify_retries, is_builtin_workspace_id, AppSettings, AttentionApprovalKind,
    AttentionCategory, AttentionCounts, AttentionInboxSnapshot, AttentionItem,
    AttentionPrimaryAction, Project, Task, TaskStatus, Team, TeamStatus, VerificationReceipt,
    ISOLATION_WORKTREE,
};
use crate::worker::approval::{ApprovalBroker, PendingApproval};
use anyhow::Result;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Pure input bundle for deterministic attention inbox aggregation.
pub struct AttentionAggregationInput<'a> {
    pub pending_approvals: &'a [PendingApproval],
    pub tasks: &'a [Task],
    pub projects: &'a [Project],
    pub teams: &'a [Team],
    pub latest_receipts: &'a HashMap<String, VerificationReceipt>,
    pub settings: &'a AppSettings,
}

pub struct AttentionService {
    db: Arc<Database>,
    approvals: Arc<ApprovalBroker>,
    host: Arc<dyn HostBridge>,
}

impl AttentionService {
    pub fn new(
        db: Arc<Database>,
        approvals: Arc<ApprovalBroker>,
        host: Arc<dyn HostBridge>,
    ) -> Self {
        Self {
            db,
            approvals,
            host,
        }
    }

    /// Computes the live backend single-source-of-truth Needs Attention snapshot.
    pub fn compute_inbox(&self) -> Result<AttentionInboxSnapshot> {
        let pending_approvals = self.approvals.list_pending();
        let tasks = self.db.list_tasks(false)?;
        let projects = self.db.list_projects()?;
        let teams = self.db.list_teams_tiered(500)?;
        let latest_receipts = self.db.list_latest_verification_receipts()?;
        let settings = self.db.load_settings().unwrap_or_default();

        Ok(build_attention_inbox(AttentionAggregationInput {
            pending_approvals: &pending_approvals,
            tasks: &tasks,
            projects: &projects,
            teams: &teams,
            latest_receipts: &latest_receipts,
            settings: &settings,
        }))
    }

    /// Recomputes and emits `"attention-inbox-updated"` to the host bridge.
    pub fn emit_inbox_updated(&self) {
        if let Ok(snapshot) = self.compute_inbox() {
            emit_serialized(self.host.as_ref(), "attention-inbox-updated", &snapshot);
        }
    }
}

fn classify_approval_kind(approval: &PendingApproval) -> AttentionApprovalKind {
    if approval.interaction_type == "workflow_gate" || approval.kind == "workflow_gate" {
        AttentionApprovalKind::WorkflowGate
    } else if approval.interaction_type == "question" || approval.kind == "question" {
        AttentionApprovalKind::Question
    } else {
        AttentionApprovalKind::Approval
    }
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn task_has_local_diff(task: &Task) -> bool {
    task.diff_files_count > 0 || task.diff_additions > 0 || task.diff_deletions > 0
}

fn task_can_create_pr(task: &Task) -> bool {
    if task.isolation_type != ISOLATION_WORKTREE || !task_has_local_diff(task) {
        return false;
    }
    let Some(branch) = non_empty_trimmed(task.branch_name.as_deref()) else {
        return false;
    };
    let base = non_empty_trimmed(task.base_branch.as_deref());
    base.as_deref() != Some(branch.as_str())
}

fn build_approval_item(
    approval: &PendingApproval,
    task_map: &HashMap<&str, &Task>,
    project_map: &HashMap<&str, &Project>,
    team_map: &HashMap<&str, &Team>,
) -> AttentionItem {
    let linked_task = (!approval.task_id.trim().is_empty())
        .then(|| task_map.get(approval.task_id.as_str()).copied())
        .flatten();
    let linked_project = linked_task
        .and_then(|t| project_map.get(t.project_id.as_str()).copied());
    let linked_team = linked_task
        .and_then(|t| t.team_id.as_deref())
        .and_then(|tid| team_map.get(tid).copied());

    let title = linked_task
        .map(|t| t.title.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| approval.task_title.trim())
        .to_string();
    let summary = approval.title.trim().to_string();
    let detail = non_empty_trimmed(Some(approval.detail.as_str()))
        .filter(|d| d != &summary);

    AttentionItem {
        id: format!("approval:{}", approval.approval_id),
        category: AttentionCategory::PendingApproval,
        priority: AttentionCategory::PendingApproval.priority_rank(),
        primary_action: AttentionPrimaryAction::ResolveApproval,
        approval_id: Some(approval.approval_id.clone()),
        approval_kind: Some(classify_approval_kind(approval)),
        task_id: non_empty_trimmed(Some(approval.task_id.as_str())),
        team_id: linked_task.and_then(|t| t.team_id.clone()),
        team_title: linked_team.map(|tm| tm.title.clone()),
        member_name: linked_task.and_then(|t| non_empty_trimmed(Some(t.member_name.as_str()))),
        workflow_run_id: approval.workflow_run_id.clone(),
        workflow_step_id: approval.workflow_step_id.clone(),
        project_id: linked_task
            .map(|t| t.project_id.clone())
            .unwrap_or_default(),
        project_name: approval.project_name.clone(),
        title,
        summary,
        detail,
        provider: non_empty_trimmed(Some(approval.provider.as_str())),
        branch_name: linked_task.and_then(|t| t.branch_name.clone()),
        pr_url: linked_task.and_then(|t| t.pr_url.clone()),
        diff_files_count: linked_task.map(|t| t.diff_files_count).unwrap_or(0),
        diff_additions: linked_task.map(|t| t.diff_additions).unwrap_or(0),
        diff_deletions: linked_task.map(|t| t.diff_deletions).unwrap_or(0),
        verify_retries_used: linked_task.map(|t| t.verify_retries_used).unwrap_or(0),
        max_auto_verify_retries: 0,
        latest_receipt_passed: None,
        latest_receipt_exit_code: None,
        latest_receipt_command: None,
        has_verify_command: project_verify_command(linked_project).is_some(),
        can_merge_locally: false,
        can_create_pr: false,
        created_at: approval.created_at,
        updated_at: approval.created_at,
    }
}

fn is_team_disbanded(task: &Task, team_map: &HashMap<&str, &Team>) -> bool {
    task.team_id
        .as_deref()
        .and_then(|tid| team_map.get(tid))
        .is_some_and(|team| team.has_status(TeamStatus::Disbanded))
}

fn is_team_still_running(
    task: &Task,
    team_map: &HashMap<&str, &Team>,
    teams_with_live_members: &HashSet<&str>,
) -> bool {
    let Some(tid) = task.team_id.as_deref() else {
        return false;
    };
    let Some(team) = team_map.get(tid) else {
        return false;
    };
    team.has_status(TeamStatus::Active) && teams_with_live_members.contains(tid)
}

fn project_verify_command(project: Option<&Project>) -> Option<&str> {
    project
        .and_then(|p| p.verify_command.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn matching_project_receipt<'a>(
    project: Option<&Project>,
    latest_receipt: Option<&'a VerificationReceipt>,
) -> Option<&'a VerificationReceipt> {
    let configured_cmd = project_verify_command(project)?;
    let receipt = latest_receipt?;
    (receipt.command.trim() == configured_cmd).then_some(receipt)
}

fn is_verification_exhausted(
    task: &Task,
    project: Option<&Project>,
    latest_receipt: Option<&VerificationReceipt>,
    max_retries: u8,
) -> Option<VerificationReceipt> {
    if !task.has_status(TaskStatus::Done) || !task.tracks_code_diff() {
        return None;
    }
    if is_builtin_workspace_id(&task.project_id)
        || project.is_some_and(Project::is_builtin_workspace)
    {
        return None;
    }
    let receipt = matching_project_receipt(project, latest_receipt)?;
    if receipt.passed {
        return None;
    }
    if task.verify_retries_used < i64::from(max_retries) {
        return None;
    }
    Some(receipt.clone())
}

fn is_ready_for_delivery(
    task: &Task,
    project: Option<&Project>,
    team_map: &HashMap<&str, &Team>,
    teams_with_live_members: &HashSet<&str>,
) -> bool {
    if !task.has_status(TaskStatus::Done) || !task.tracks_code_diff() {
        return false;
    }
    if is_builtin_workspace_id(&task.project_id)
        || project.is_some_and(Project::is_builtin_workspace)
    {
        return false;
    }
    if is_team_still_running(task, team_map, teams_with_live_members) {
        return false;
    }
    if non_empty_trimmed(task.pr_url.as_deref()).is_some() {
        return false;
    }
    task_has_local_diff(task)
}

fn build_verification_exhausted_item(
    task: &Task,
    team_map: &HashMap<&str, &Team>,
    receipt: &VerificationReceipt,
    max_retries: u8,
) -> AttentionItem {
    let linked_team = task
        .team_id
        .as_deref()
        .and_then(|tid| team_map.get(tid).copied());
    let detail = non_empty_trimmed(Some(receipt.output_tail.as_str()));

    AttentionItem {
        id: format!("verify:{}", task.id),
        category: AttentionCategory::VerificationExhausted,
        priority: AttentionCategory::VerificationExhausted.priority_rank(),
        primary_action: AttentionPrimaryAction::InspectVerification,
        approval_id: None,
        approval_kind: None,
        task_id: Some(task.id.clone()),
        team_id: task.team_id.clone(),
        team_title: linked_team.map(|tm| tm.title.clone()),
        member_name: non_empty_trimmed(Some(task.member_name.as_str())),
        workflow_run_id: task.workflow_run_id.clone(),
        workflow_step_id: task.workflow_step_id.clone(),
        project_id: task.project_id.clone(),
        project_name: task.project_name.clone(),
        title: task.title.clone(),
        summary: receipt.command.clone(),
        detail,
        provider: non_empty_trimmed(Some(task.provider.as_str())),
        branch_name: task.branch_name.clone(),
        pr_url: task.pr_url.clone(),
        diff_files_count: task.diff_files_count,
        diff_additions: task.diff_additions,
        diff_deletions: task.diff_deletions,
        verify_retries_used: task.verify_retries_used,
        max_auto_verify_retries: max_retries,
        latest_receipt_passed: Some(false),
        latest_receipt_exit_code: Some(receipt.exit_code),
        latest_receipt_command: Some(receipt.command.clone()),
        has_verify_command: true,
        can_merge_locally: false,
        can_create_pr: false,
        created_at: receipt.created_at,
        updated_at: task.updated_at.max(receipt.created_at),
    }
}

fn build_ready_for_delivery_item(
    task: &Task,
    project: Option<&Project>,
    team_map: &HashMap<&str, &Team>,
    latest_receipt: Option<&VerificationReceipt>,
    max_retries: u8,
) -> AttentionItem {
    let linked_team = task
        .team_id
        .as_deref()
        .and_then(|tid| team_map.get(tid).copied());
    let summary = non_empty_trimmed(task.final_summary.as_deref())
        .or_else(|| non_empty_trimmed(Some(task.latest_step_text.as_str())))
        .unwrap_or_default();
    let has_verify_command = project_verify_command(project).is_some();
    let effective_receipt = matching_project_receipt(project, latest_receipt);

    AttentionItem {
        id: format!("deliver:{}", task.id),
        category: AttentionCategory::ReadyForDelivery,
        priority: AttentionCategory::ReadyForDelivery.priority_rank(),
        primary_action: AttentionPrimaryAction::ReviewAndDeliver,
        approval_id: None,
        approval_kind: None,
        task_id: Some(task.id.clone()),
        team_id: task.team_id.clone(),
        team_title: linked_team.map(|tm| tm.title.clone()),
        member_name: non_empty_trimmed(Some(task.member_name.as_str())),
        workflow_run_id: task.workflow_run_id.clone(),
        workflow_step_id: task.workflow_step_id.clone(),
        project_id: task.project_id.clone(),
        project_name: task.project_name.clone(),
        title: task.title.clone(),
        summary,
        detail: None,
        provider: non_empty_trimmed(Some(task.provider.as_str())),
        branch_name: task.branch_name.clone(),
        pr_url: task.pr_url.clone(),
        diff_files_count: task.diff_files_count,
        diff_additions: task.diff_additions,
        diff_deletions: task.diff_deletions,
        verify_retries_used: task.verify_retries_used,
        max_auto_verify_retries: max_retries,
        latest_receipt_passed: effective_receipt.map(|r| r.passed),
        latest_receipt_exit_code: effective_receipt.map(|r| r.exit_code),
        latest_receipt_command: effective_receipt.map(|r| r.command.clone()),
        has_verify_command,
        can_merge_locally: task.isolation_type == ISOLATION_WORKTREE && task_has_local_diff(task),
        can_create_pr: task_can_create_pr(task),
        created_at: task.created_at,
        updated_at: task.updated_at,
    }
}

fn compare_attention_items(a: &AttentionItem, b: &AttentionItem) -> Ordering {
    a.priority
        .cmp(&b.priority)
        .then_with(|| match a.category {
            AttentionCategory::PendingApproval => a.created_at.cmp(&b.created_at),
            AttentionCategory::VerificationExhausted | AttentionCategory::ReadyForDelivery => {
                b.updated_at.cmp(&a.updated_at)
            }
        })
        .then_with(|| a.id.cmp(&b.id))
}

/// Pure, deterministic aggregation function mapping backend state machines to `AttentionInboxSnapshot`.
pub fn build_attention_inbox(input: AttentionAggregationInput<'_>) -> AttentionInboxSnapshot {
    let project_map: HashMap<&str, &Project> = input
        .projects
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();
    let team_map: HashMap<&str, &Team> = input
        .teams
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let task_map: HashMap<&str, &Task> = input
        .tasks
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();

    let mut teams_with_live_members: HashSet<&str> = HashSet::new();
    for task in input.tasks {
        if task.is_live() {
            if let Some(tid) = task.team_id.as_deref() {
                teams_with_live_members.insert(tid);
            }
        }
    }

    let max_retries = clamp_auto_verify_retries(input.settings.max_auto_verify_retries);
    let mut items = Vec::new();
    let mut counts = AttentionCounts::default();

    for approval in input.pending_approvals {
        items.push(build_approval_item(approval, &task_map, &project_map, &team_map));
        counts.pending_approvals += 1;
    }

    for task in input.tasks {
        if is_team_disbanded(task, &team_map) {
            continue;
        }
        let project = project_map.get(task.project_id.as_str()).copied();
        let latest_receipt = input.latest_receipts.get(&task.id);

        if let Some(failed_receipt) =
            is_verification_exhausted(task, project, latest_receipt, max_retries)
        {
            items.push(build_verification_exhausted_item(
                task,
                &team_map,
                &failed_receipt,
                max_retries,
            ));
            counts.verification_exhausted += 1;
            continue;
        }

        if is_ready_for_delivery(task, project, &team_map, &teams_with_live_members) {
            items.push(build_ready_for_delivery_item(
                task,
                project,
                &team_map,
                latest_receipt,
                max_retries,
            ));
            counts.ready_for_delivery += 1;
        }
    }

    items.sort_by(compare_attention_items);
    counts.total = items.len();

    AttentionInboxSnapshot { counts, items }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        default_step_kind, DeliveryPolicy, BUILTIN_WORKSPACE_PROJECT_ID, ISOLATION_DIRECT,
        ISOLATION_SHARED, ISOLATION_WORKTREE_CLEANED, PROJECT_KIND_WORKSPACE,
    };
    use crate::worker::approval::{InteractionQuestion, QuestionOption, WorkflowGateRequest};
    use std::sync::Mutex;
    use uuid::Uuid;

    #[derive(Default)]
    struct RecordingHost {
        events: Mutex<Vec<(String, serde_json::Value)>>,
    }

    impl HostBridge for RecordingHost {
        fn emit_event(&self, event: &str, payload: serde_json::Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }

        fn notify(&self, _title: &str, _body: &str) {}
    }

    fn make_project(id: &str, verify_command: Option<&str>) -> Project {
        Project {
            id: id.to_string(),
            name: format!("repo-{}", id),
            path: "/tmp/repo".to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: verify_command.map(str::to_string),
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        }
    }

    fn make_task(id: &str, project_id: &str, status: TaskStatus) -> Task {
        Task {
            id: id.to_string(),
            project_id: project_id.to_string(),
            project_name: format!("repo-{}", project_id),
            title: format!("Task {}", id),
            prompt: "implement".to_string(),
            status: status.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: ISOLATION_WORKTREE.to_string(),
            workdir: format!("/tmp/wt-{}", id),
            branch_name: Some(format!("feat/{}", id)),
            base_branch: Some("main".to_string()),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".to_string(),
            latest_step_kind: default_step_kind(),
            final_summary: Some("Implemented feature".to_string()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 2,
            diff_additions: 40,
            diff_deletions: 5,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: 5000,
            created_at: 1000,
            updated_at: 5000,
        }
    }

    fn make_receipt(task_id: &str, command: &str, passed: bool, created_at: i64) -> VerificationReceipt {
        VerificationReceipt {
            id: format!("rcpt-{}", task_id),
            task_id: task_id.to_string(),
            workdir: format!("/tmp/wt-{}", task_id),
            head_commit_sha: "abc12345".to_string(),
            worktree_tree_hash: "tree12345".to_string(),
            command: command.to_string(),
            passed,
            exit_code: if passed { 0 } else { 1 },
            duration_ms: 1200,
            output_tail: if passed {
                String::new()
            } else {
                "FAILED: assertion failed".to_string()
            },
            created_at,
        }
    }

    #[test]
    fn test_build_attention_inbox_aggregates_all_three_categories_with_priority_order() {
        let proj = make_project("p1", Some("pnpm test"));

        // 1. Live approval, question, and workflow gate
        let mut waiting_task = make_task("t-wait", "p1", TaskStatus::WaitingInput);
        waiting_task.title = "Live Renamed Waiting Task".to_string();

        let approval = PendingApproval {
            approval_id: "apr-1".to_string(),
            task_id: "t-wait".to_string(),
            project_name: "repo-p1".to_string(),
            task_title: "Old Title".to_string(),
            provider: "claude".to_string(),
            task_mode: "auto".to_string(),
            tool_name: "Bash".to_string(),
            kind: "command".to_string(),
            interaction_type: "approval".to_string(),
            workflow_run_id: None,
            workflow_step_id: None,
            gate_metadata: None,
            title: "Run cargo test".to_string(),
            detail: "cargo test --workspace".to_string(),
            questions: Vec::new(),
            created_at: 2000,
        };
        let question = PendingApproval {
            approval_id: "apr-2".to_string(),
            task_id: "t-wait".to_string(),
            project_name: "repo-p1".to_string(),
            task_title: "Old Title".to_string(),
            provider: "agy".to_string(),
            task_mode: "turbo".to_string(),
            tool_name: "ask_question".to_string(),
            kind: "question".to_string(),
            interaction_type: "question".to_string(),
            workflow_run_id: None,
            workflow_step_id: None,
            gate_metadata: None,
            title: "Pick deployment region".to_string(),
            detail: "Choose region".to_string(),
            questions: vec![InteractionQuestion {
                id: "q1".to_string(),
                header: "Region".to_string(),
                question: "Which region?".to_string(),
                options: vec![QuestionOption {
                    id: "us".to_string(),
                    label: "US".to_string(),
                    description: String::new(),
                }],
                multi_select: false,
                allow_other: false,
                is_secret: false,
            }],
            created_at: 1500,
        };
        let gate = PendingApproval {
            approval_id: "apr-3".to_string(),
            task_id: "t-release".to_string(),
            project_name: "repo-p1".to_string(),
            task_title: "Release v0.2.0".to_string(),
            provider: "agy".to_string(),
            task_mode: String::new(),
            tool_name: "workflow_gate".to_string(),
            kind: "workflow_gate".to_string(),
            interaction_type: "workflow_gate".to_string(),
            workflow_run_id: Some("wf-1".to_string()),
            workflow_step_id: Some("step-3".to_string()),
            gate_metadata: Some(serde_json::json!({ "irreversible": true })),
            title: "Publish release tag".to_string(),
            detail: "Irreversible release".to_string(),
            questions: Vec::new(),
            created_at: 2500,
        };

        // 2. Verification exhausted task (verify_retries_used == max_auto_verify_retries)
        let mut exhausted_task = make_task("t-verify-fail", "p1", TaskStatus::Done);
        exhausted_task.verify_retries_used = 2;
        exhausted_task.updated_at = 6000;

        // 3. Ready for delivery task (verified passed, no PR yet)
        let mut ready_task = make_task("t-ready", "p1", TaskStatus::Done);
        ready_task.updated_at = 7000;

        let mut receipts = HashMap::new();
        receipts.insert(
            "t-verify-fail".to_string(),
            make_receipt("t-verify-fail", "pnpm test", false, 5900),
        );
        receipts.insert(
            "t-ready".to_string(),
            make_receipt("t-ready", "pnpm test", true, 6900),
        );

        let settings = AppSettings {
            max_auto_verify_retries: 2,
            ..Default::default()
        };

        let snapshot = build_attention_inbox(AttentionAggregationInput {
            pending_approvals: &[approval, question, gate],
            tasks: &[waiting_task, exhausted_task, ready_task],
            projects: &[proj],
            teams: &[],
            latest_receipts: &receipts,
            settings: &settings,
        });

        assert_eq!(
            snapshot.counts,
            AttentionCounts {
                total: 5,
                pending_approvals: 3,
                verification_exhausted: 1,
                ready_for_delivery: 1,
            }
        );

        // Priority order: approvals FIFO (1500, 2000, 2500) -> verification_exhausted -> ready_for_delivery
        let ids: Vec<&str> = snapshot.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "approval:apr-2",
                "approval:apr-1",
                "approval:apr-3",
                "verify:t-verify-fail",
                "deliver:t-ready",
            ]
        );

        assert_eq!(
            snapshot.items[0].approval_kind,
            Some(AttentionApprovalKind::Question)
        );
        assert_eq!(snapshot.items[0].title, "Live Renamed Waiting Task");
        assert_eq!(
            snapshot.items[1].approval_kind,
            Some(AttentionApprovalKind::Approval)
        );
        assert_eq!(
            snapshot.items[2].approval_kind,
            Some(AttentionApprovalKind::WorkflowGate)
        );
        assert_eq!(snapshot.items[2].workflow_run_id.as_deref(), Some("wf-1"));

        assert_eq!(
            snapshot.items[3].category,
            AttentionCategory::VerificationExhausted
        );
        assert_eq!(snapshot.items[3].verify_retries_used, 2);
        assert_eq!(snapshot.items[3].max_auto_verify_retries, 2);
        assert_eq!(snapshot.items[3].latest_receipt_passed, Some(false));
        assert_eq!(snapshot.items[3].latest_receipt_exit_code, Some(1));

        assert_eq!(
            snapshot.items[4].category,
            AttentionCategory::ReadyForDelivery
        );
        assert_eq!(snapshot.items[4].latest_receipt_passed, Some(true));
        assert!(snapshot.items[4].can_merge_locally);
        assert!(snapshot.items[4].can_create_pr);
    }

    #[test]
    fn test_verification_exhausted_boundaries_and_delivery_exclusions() {
        let proj = make_project("p1", Some("cargo test"));
        let ws_proj = Project {
            kind: PROJECT_KIND_WORKSPACE.to_string(),
            ..make_project(BUILTIN_WORKSPACE_PROJECT_ID, None)
        };

        // Failed receipt with retries still remaining (1 < 2) -> NOT verification_exhausted,
        // still has local diffs so appears under ready_for_delivery with latest_receipt_passed=false
        let mut retries_left = make_task("t-retries-left", "p1", TaskStatus::Done);
        retries_left.verify_retries_used = 1;

        // Failed receipt for an outdated command -> NOT verification_exhausted
        let mut stale_cmd = make_task("t-stale-cmd", "p1", TaskStatus::Done);
        stale_cmd.verify_retries_used = 2;

        // Already opened PR -> excluded from ready_for_delivery
        let mut has_pr = make_task("t-has-pr", "p1", TaskStatus::Done);
        has_pr.pr_url = Some("https://github.com/org/repo/pull/42".to_string());

        // Cleaned worktree -> excluded
        let mut cleaned = make_task("t-cleaned", "p1", TaskStatus::Done);
        cleaned.isolation_type = ISOLATION_WORKTREE_CLEANED.to_string();

        // Built-in general workspace -> excluded
        let ws_task = make_task("t-ws", BUILTIN_WORKSPACE_PROJECT_ID, TaskStatus::Done);

        // Done with zero code changes -> excluded
        let mut no_diff = make_task("t-no-diff", "p1", TaskStatus::Done);
        no_diff.diff_files_count = 0;
        no_diff.diff_additions = 0;
        no_diff.diff_deletions = 0;

        // Direct isolation with diffs -> included in ready_for_delivery, can_merge_locally=false
        let mut direct_done = make_task("t-direct", "p1", TaskStatus::Done);
        direct_done.isolation_type = ISOLATION_DIRECT.to_string();
        direct_done.updated_at = 9000;

        let mut receipts = HashMap::new();
        receipts.insert(
            "t-retries-left".to_string(),
            make_receipt("t-retries-left", "cargo test", false, 4000),
        );
        receipts.insert(
            "t-stale-cmd".to_string(),
            make_receipt("t-stale-cmd", "old-command", false, 4000),
        );

        let settings = AppSettings {
            max_auto_verify_retries: 2,
            ..Default::default()
        };

        let snapshot = build_attention_inbox(AttentionAggregationInput {
            pending_approvals: &[],
            tasks: &[
                retries_left,
                stale_cmd,
                has_pr,
                cleaned,
                ws_task,
                no_diff,
                direct_done,
            ],
            projects: &[proj, ws_proj],
            teams: &[],
            latest_receipts: &receipts,
            settings: &settings,
        });

        assert_eq!(snapshot.counts.verification_exhausted, 0);
        assert_eq!(snapshot.counts.ready_for_delivery, 3);
        let ids: Vec<&str> = snapshot.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "deliver:t-direct",
                "deliver:t-retries-left",
                "deliver:t-stale-cmd"
            ]
        );
        assert!(!snapshot.items[0].can_merge_locally);
        assert!(!snapshot.items[0].can_create_pr);
    }

    #[test]
    fn test_zero_retry_ceiling_marks_first_failed_verification_as_exhausted() {
        let proj = make_project("p1", Some("pnpm test"));
        let task = make_task("t-zero-budget", "p1", TaskStatus::Done);
        let mut receipts = HashMap::new();
        receipts.insert(
            "t-zero-budget".to_string(),
            make_receipt("t-zero-budget", "pnpm test", false, 5000),
        );
        let settings = AppSettings {
            max_auto_verify_retries: 0,
            ..Default::default()
        };

        let snapshot = build_attention_inbox(AttentionAggregationInput {
            pending_approvals: &[],
            tasks: &[task],
            projects: &[proj],
            teams: &[],
            latest_receipts: &receipts,
            settings: &settings,
        });

        assert_eq!(snapshot.counts.verification_exhausted, 1);
        assert_eq!(snapshot.counts.ready_for_delivery, 0);
        assert_eq!(snapshot.items[0].id, "verify:t-zero-budget");
    }

    #[test]
    fn test_team_lifecycle_suppresses_in_flight_active_team_and_shared_reviewer_duplicates() {
        let proj = make_project("p1", Some("pnpm test"));

        let active_team = Team {
            id: "team-active".to_string(),
            title: "Active Review Team".to_string(),
            goal: "Build & review".to_string(),
            status: TeamStatus::Active.as_str().to_string(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 1,
            created_at: 1000,
            updated_at: 2000,
        };
        let completed_team = Team {
            id: "team-done".to_string(),
            title: "Completed Team".to_string(),
            goal: "Ship".to_string(),
            status: TeamStatus::Completed.as_str().to_string(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 2,
            created_at: 1000,
            updated_at: 3000,
        };
        let disbanded_team = Team {
            id: "team-disbanded".to_string(),
            title: "Old Team".to_string(),
            goal: "Done".to_string(),
            status: TeamStatus::Disbanded.as_str().to_string(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 2,
            created_at: 1000,
            updated_at: 4000,
        };

        // Active team: coder is Done, reviewer is still Running -> coder must NOT show as ReadyForDelivery yet
        let mut active_coder = make_task("m-active-coder", "p1", TaskStatus::Done);
        active_coder.team_id = Some("team-active".to_string());
        active_coder.member_name = "coder".to_string();

        let mut active_reviewer = make_task("m-active-reviewer", "p1", TaskStatus::Running);
        active_reviewer.team_id = Some("team-active".to_string());
        active_reviewer.member_name = "reviewer".to_string();
        active_reviewer.isolation_type = ISOLATION_SHARED.to_string();

        // Completed team: coder (worktree) shows once, reviewer (shared) does NOT duplicate
        let mut done_coder = make_task("m-done-coder", "p1", TaskStatus::Done);
        done_coder.team_id = Some("team-done".to_string());
        done_coder.member_name = "coder".to_string();

        let mut done_reviewer = make_task("m-done-reviewer", "p1", TaskStatus::Done);
        done_reviewer.team_id = Some("team-done".to_string());
        done_reviewer.member_name = "reviewer".to_string();
        done_reviewer.isolation_type = ISOLATION_SHARED.to_string();

        // Disbanded team: never appears
        let mut disbanded_coder = make_task("m-disbanded-coder", "p1", TaskStatus::Done);
        disbanded_coder.team_id = Some("team-disbanded".to_string());
        disbanded_coder.member_name = "coder".to_string();

        let snapshot = build_attention_inbox(AttentionAggregationInput {
            pending_approvals: &[],
            tasks: &[
                active_coder,
                active_reviewer,
                done_coder,
                done_reviewer,
                disbanded_coder,
            ],
            projects: &[proj],
            teams: &[active_team, completed_team, disbanded_team],
            latest_receipts: &HashMap::new(),
            settings: &AppSettings::default(),
        });

        assert_eq!(snapshot.counts.total, 1);
        assert_eq!(snapshot.items[0].id, "deliver:m-done-coder");
        assert_eq!(snapshot.items[0].team_id.as_deref(), Some("team-done"));
        assert_eq!(
            snapshot.items[0].team_title.as_deref(),
            Some("Completed Team")
        );
        assert_eq!(snapshot.items[0].member_name.as_deref(), Some("coder"));
    }

    #[test]
    fn test_attention_service_compute_and_emit_with_sqlite_and_broker() {
        let db_path =
            std::env::temp_dir().join(format!("baton-attention-svc-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let approvals = Arc::new(ApprovalBroker::new());
        let host = Arc::new(RecordingHost::default());

        let proj = make_project("p1", Some("pnpm test"));
        db.upsert_project(&proj).unwrap();

        let mut exhausted = make_task("t-ex", "p1", TaskStatus::Done);
        exhausted.verify_retries_used = 2;
        db.insert_task(&exhausted).unwrap();
        db.insert_verification_receipt(&make_receipt("t-ex", "pnpm test", false, 2000))
            .unwrap();

        let ready = make_task("t-ok", "p1", TaskStatus::Done);
        db.insert_task(&ready).unwrap();
        db.insert_verification_receipt(&make_receipt("t-ok", "pnpm test", true, 3000))
            .unwrap();

        let _ = approvals.register_workflow_gate(
            "t-gate".to_string(),
            "repo-p1".to_string(),
            "Release v0.2.0".to_string(),
            "agy".to_string(),
            "Confirm tag".to_string(),
            "Irreversible tag push".to_string(),
            WorkflowGateRequest {
                workflow_run_id: "wf-1".to_string(),
                workflow_step_id: "step-1".to_string(),
                project_id: "p1".to_string(),
                command: Some("pnpm run release".to_string()),
                irreversible: true,
                metadata: serde_json::json!({}),
            },
        );

        let svc = AttentionService::new(Arc::clone(&db), Arc::clone(&approvals), host.clone());
        let snap = svc.compute_inbox().unwrap();
        assert_eq!(snap.counts.total, 3);
        assert_eq!(snap.counts.pending_approvals, 1);
        assert_eq!(snap.counts.verification_exhausted, 1);
        assert_eq!(snap.counts.ready_for_delivery, 1);

        svc.emit_inbox_updated();
        let events = host.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "attention-inbox-updated");
        assert_eq!(events[0].1["counts"]["total"], 3);

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_ready_for_delivery_clears_stale_or_unconfigured_receipt_metadata() {
        let proj_changed = make_project("p-changed", Some("pnpm test && cargo test"));
        let proj_none = make_project("p-none", None);
        let proj_match = make_project("p-match", Some("pnpm test"));

        let mut t_changed = make_task("t-changed", "p-changed", TaskStatus::Done);
        t_changed.updated_at = 3000;
        let mut t_none = make_task("t-none", "p-none", TaskStatus::Done);
        t_none.updated_at = 2000;
        let mut t_match = make_task("t-match", "p-match", TaskStatus::Done);
        t_match.updated_at = 4000;

        let mut receipts = HashMap::new();
        receipts.insert(
            "t-changed".to_string(),
            make_receipt("t-changed", "pnpm test", true, 2500),
        );
        receipts.insert(
            "t-none".to_string(),
            make_receipt("t-none", "pnpm test", true, 1500),
        );
        receipts.insert(
            "t-match".to_string(),
            make_receipt("t-match", "pnpm test", true, 3500),
        );

        let snapshot = build_attention_inbox(AttentionAggregationInput {
            pending_approvals: &[],
            tasks: &[t_changed, t_none, t_match],
            projects: &[proj_changed, proj_none, proj_match],
            teams: &[],
            latest_receipts: &receipts,
            settings: &AppSettings::default(),
        });

        assert_eq!(snapshot.counts.ready_for_delivery, 3);
        let by_id: HashMap<&str, &AttentionItem> = snapshot
            .items
            .iter()
            .map(|i| (i.id.as_str(), i))
            .collect();

        // Matching verify_command preserves passed receipt metadata
        let matched = by_id["deliver:t-match"];
        assert!(matched.has_verify_command);
        assert_eq!(matched.latest_receipt_passed, Some(true));
        assert_eq!(matched.latest_receipt_command.as_deref(), Some("pnpm test"));

        // Modified verify_command invalidates stale receipt metadata
        let changed = by_id["deliver:t-changed"];
        assert!(changed.has_verify_command);
        assert_eq!(changed.latest_receipt_passed, None);
        assert_eq!(changed.latest_receipt_exit_code, None);
        assert_eq!(changed.latest_receipt_command, None);

        // Cleared/unconfigured verify_command sets has_verify_command=false and drops receipt metadata
        let unconfigured = by_id["deliver:t-none"];
        assert!(!unconfigured.has_verify_command);
        assert_eq!(unconfigured.latest_receipt_passed, None);
        assert_eq!(unconfigured.latest_receipt_exit_code, None);
        assert_eq!(unconfigured.latest_receipt_command, None);
    }
}
