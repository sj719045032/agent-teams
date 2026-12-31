//! Workspace deliverable aggregation & authoritative owner resolution (`AGENTS.md §1.1, §1.8`).
//!
//! Decouples execution members (`Task`) from concrete Git delivery workspaces
//! (`WorkspaceDeliverable`), providing a single backend source of truth for:
//! - Resolving the authoritative writable owner task for a `shared` or read-only team member;
//! - Deduplicating team members by `(project_id, normalized_workdir)` into concrete deliverables;
//! - Hydrating each deliverable with live Git context, verification receipt, CI state, and diff stats.

use crate::db::Database;
use crate::git;
use crate::models::{
    Task, WorkspaceDeliverable, WorkspaceParticipant, WorkspaceParticipantAccess, ISOLATION_DIRECT,
    ISOLATION_SHARED,
};
use crate::services::git_service::GitService;
use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Ranks candidate tasks sharing a workspace so owner election is deterministic:
/// 1. `worktree` + `read_write`
/// 2. `direct` + `read_write`
/// 3. any other `read_write`
/// 4. fallback by earliest `created_at`
fn owner_priority_key(task: &Task) -> (u8, i64, String) {
    let rank = if !task.access_mode.is_read_only() && task.owns_feature_branch_workspace() {
        0
    } else if !task.access_mode.is_read_only() && task.isolation_type == ISOLATION_DIRECT {
        1
    } else if !task.access_mode.is_read_only() {
        2
    } else {
        3
    };
    (rank, task.created_at, task.id.clone())
}

/// Resolves the authoritative workspace owner task for `task` in `db`.
///
/// - For writable `worktree` / `direct` tasks, returns `task.clone()`.
/// - For `shared` team members or `read_only` members sharing/mounting a workdir, locates the
///   canonical writable owner task in the same team (or project) so read-only Diff / Git Context /
///   Verification / CI queries transparently reflect the underlying workspace.
pub fn resolve_workspace_owner_task_in_db(db: &Database, task: &Task) -> Task {
    if !task.access_mode.is_read_only() && task.isolation_type != ISOLATION_SHARED {
        return task.clone();
    }

    let target_key = git::normalize_workdir_key(&task.workdir);
    let is_standalone_direct =
        task.team_id.is_none() && task.isolation_type == ISOLATION_DIRECT;
    let candidates: Vec<Task> = if let Some(ref tid) = task.team_id {
        db.list_tasks_for_team(tid).unwrap_or_default()
    } else if is_standalone_direct {
        Vec::new()
    } else {
        db.list_tasks_for_project(&task.project_id)
            .unwrap_or_default()
    };

    if !target_key.is_empty() && !candidates.is_empty() {
        let mut same_dir_writable: Vec<Task> = candidates
            .iter()
            .filter(|other| {
                other.id != task.id
                    && !other.access_mode.is_read_only()
                    && !other.is_workspace_cleaned()
                    && other.project_id == task.project_id
                    && git::normalize_workdir_key(&other.workdir) == target_key
                    && (!other.is_main_branch_workspace()
                        || git::tasks_share_workspace(task, other)
                        || (task.team_id.is_some() && task.team_id == other.team_id))
            })
            .cloned()
            .collect();
        if !same_dir_writable.is_empty() {
            same_dir_writable.sort_by_key(owner_priority_key);
            return same_dir_writable.remove(0);
        }
    }

    // If a read-only member explicitly mounts a single task, fall back to that mounted owner.
    if task.access_mode.is_read_only() && task.mounted_task_ids.len() == 1 {
        if let Ok(Some(mounted)) = db.get_task(&task.mounted_task_ids[0]) {
            if !mounted.access_mode.is_read_only() {
                return mounted;
            }
        }
    }

    task.clone()
}

/// Independent service assembling [`WorkspaceDeliverable`] snapshots for single tasks and teams.
pub struct WorkspaceDeliverableService {
    db: Arc<Database>,
    git_service: Arc<GitService>,
}

impl WorkspaceDeliverableService {
    pub fn new(db: Arc<Database>, git_service: Arc<GitService>) -> Self {
        Self { db, git_service }
    }

    /// Returns the workspace deliverable(s) associated with a single task.
    /// If the task belongs to a team and shares/mounts a single workspace, resolves its authoritative
    /// owner; if it is a cross-repo read-only member mounting multiple workspaces, returns all
    /// mounted workspaces in order.
    pub fn build_task_deliverables(&self, task_id: &str) -> Result<Vec<WorkspaceDeliverable>> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;

        if let Some(ref tid) = task.team_id {
            let team_deliverables = self.build_team_deliverables(tid)?;
            if !team_deliverables.is_empty() {
                let matching: Vec<WorkspaceDeliverable> = team_deliverables
                    .iter()
                    .filter(|w| {
                        w.owner_task_id == task.id
                            || w.participants.iter().any(|p| p.task_id == task.id)
                    })
                    .cloned()
                    .collect();
                if !matching.is_empty() {
                    return Ok(matching);
                }
            }
        }

        let owner = resolve_workspace_owner_task_in_db(&self.db, &task);
        let mut group = vec![owner.clone()];
        if owner.id != task.id {
            group.push(task);
        }
        Ok(vec![self.hydrate_deliverable(&owner, &group, &[])])
    }

    /// Builds deduplicated [`WorkspaceDeliverable`] units for all concrete workspaces in a team.
    ///
    /// Grouping & election rules:
    /// - Writable members are grouped by `(project_id, normalize_workdir_key(workdir))` in creation order.
    /// - Pure `read_only` members that do not own an independent workspace are attached as
    ///   `MountedRo` participants to their mounted/shared deliverables rather than creating
    ///   duplicate workspace entries.
    /// - If ALL members in a team are `read_only`, falls back to grouping all members so the UI
    ///   still surfaces workspace context cleanly.
    pub fn build_team_deliverables(&self, team_id: &str) -> Result<Vec<WorkspaceDeliverable>> {
        let _ = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        let members = self.db.list_tasks_for_team(team_id)?;
        if members.is_empty() {
            return Ok(Vec::new());
        }

        let has_writable = members.iter().any(|m| !m.access_mode.is_read_only());
        let primary_members: Vec<&Task> = if has_writable {
            members
                .iter()
                .filter(|m| !m.access_mode.is_read_only())
                .collect()
        } else {
            members.iter().collect()
        };
        let ro_only_members: Vec<&Task> = if has_writable {
            members
                .iter()
                .filter(|m| m.access_mode.is_read_only())
                .collect()
        } else {
            Vec::new()
        };

        let mut group_order: Vec<String> = Vec::new();
        let mut groups: HashMap<String, Vec<Task>> = HashMap::new();
        for m in primary_members {
            let norm_dir = git::normalize_workdir_key(&m.workdir);
            let key = format!("{}::{}", m.project_id, norm_dir);
            if !groups.contains_key(&key) {
                group_order.push(key.clone());
            }
            groups.entry(key).or_default().push(m.clone());
        }

        let mut deliverables = Vec::with_capacity(group_order.len());
        for key in group_order {
            let Some(mut group_tasks) = groups.remove(&key) else {
                continue;
            };
            group_tasks.sort_by_key(owner_priority_key);
            let owner = group_tasks[0].clone();
            let group_ids: HashSet<String> = group_tasks.iter().map(|t| t.id.clone()).collect();
            let owner_dir_key = git::normalize_workdir_key(&owner.workdir);

            // Find all read-only members associated with this workspace:
            // - explicitly mounting any task in this group (`mounted_task_ids`), OR
            // - sharing the same workdir, OR
            // - team-wide read-only member with no explicit `mounted_task_ids` (peers auto-mounted)
            let mounted_ro: Vec<Task> = ro_only_members
                .iter()
                .filter(|ro| {
                    if !ro.mounted_task_ids.is_empty() {
                        ro.mounted_task_ids.iter().any(|id| group_ids.contains(id))
                    } else {
                        let ro_dir_key = git::normalize_workdir_key(&ro.workdir);
                        (!owner_dir_key.is_empty() && ro_dir_key == owner_dir_key)
                            || !ro.owns_feature_branch_workspace()
                    }
                })
                .map(|t| (*t).clone())
                .collect();

            deliverables.push(self.hydrate_deliverable(&owner, &group_tasks, &mounted_ro));
        }

        Ok(deliverables)
    }

    fn hydrate_deliverable(
        &self,
        owner: &Task,
        group_tasks: &[Task],
        mounted_ro: &[Task],
    ) -> WorkspaceDeliverable {
        let project_path = self
            .db
            .get_project(&owner.project_id)
            .ok()
            .flatten()
            .map(|p| p.path)
            .unwrap_or_else(|| owner.workdir.clone());

        let git_context = self.git_service.get_task_git_context(&owner.id).ok();
        let resolved_pr_url = owner
            .pr_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.db
                    .get_task(&owner.id)
                    .ok()
                    .flatten()
                    .and_then(|t| t.pr_url)
                    .map(|u| u.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
        let latest_verification = self
            .db
            .get_latest_verification_receipt(&owner.id)
            .ok()
            .flatten();
        let ci_state = self.db.get_task_ci_state(&owner.id).ok().flatten();

        let (mut diff_files_count, mut diff_additions, mut diff_deletions) = (
            owner.diff_files_count,
            owner.diff_additions,
            owner.diff_deletions,
        );
        // Refresh live/committed diff summary when persisted counts are zero so committed
        // worktree branches still surface accurate `+add -del` badges in the unified drawer.
        if owner.tracks_code_diff() {
            if let Ok(live_diff) = self.git_service.get_task_diff(&owner.id) {
                let live_files = live_diff.files.len() as i64;
                if live_files > 0
                    || live_diff.total_additions > 0
                    || live_diff.total_deletions > 0
                    || diff_files_count == 0
                {
                    diff_files_count = live_files;
                    diff_additions = live_diff.total_additions;
                    diff_deletions = live_diff.total_deletions;
                }
            }
        }

        let mut seen_participants: HashSet<String> = HashSet::new();
        let mut participants: Vec<WorkspaceParticipant> = Vec::new();
        for t in group_tasks {
            if !seen_participants.insert(t.id.clone()) {
                continue;
            }
            let access = if t.access_mode.is_read_only() {
                WorkspaceParticipantAccess::MountedRo
            } else if t.id == owner.id {
                WorkspaceParticipantAccess::OwnerRw
            } else {
                WorkspaceParticipantAccess::SharedRw
            };
            participants.push(WorkspaceParticipant {
                task_id: t.id.clone(),
                member_name: if t.member_name.trim().is_empty() {
                    t.title.clone()
                } else {
                    t.member_name.clone()
                },
                provider: t.provider.clone(),
                status: t.status.clone(),
                access,
            });
        }
        for ro in mounted_ro {
            if !seen_participants.insert(ro.id.clone()) {
                continue;
            }
            participants.push(WorkspaceParticipant {
                task_id: ro.id.clone(),
                member_name: if ro.member_name.trim().is_empty() {
                    ro.title.clone()
                } else {
                    ro.member_name.clone()
                },
                provider: ro.provider.clone(),
                status: ro.status.clone(),
                access: WorkspaceParticipantAccess::MountedRo,
            });
        }

        let norm_dir = git::normalize_workdir_key(&owner.workdir);
        let workspace_key = format!("{}::{}", owner.project_id, norm_dir);

        WorkspaceDeliverable {
            workspace_key,
            project_id: owner.project_id.clone(),
            project_name: owner.project_name.clone(),
            project_path,
            owner_task_id: owner.id.clone(),
            owner_member_name: if owner.member_name.trim().is_empty() {
                owner.title.clone()
            } else {
                owner.member_name.clone()
            },
            owner_status: owner.status.clone(),
            isolation_type: owner.isolation_type.clone(),
            workdir: owner.workdir.clone(),
            branch_name: owner.branch_name.clone(),
            base_branch: owner.base_branch.clone(),
            pr_url: resolved_pr_url,
            diff_files_count,
            diff_additions,
            diff_deletions,
            git_context,
            latest_verification,
            ci_state,
            participants,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoopHostBridge;
    use crate::models::{DeliveryPolicy, Project, Team, TeamConclusionSource, WorkspaceAccessMode};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use uuid::Uuid;

    fn make_task(
        id: &str,
        project_id: &str,
        project_name: &str,
        team_id: Option<&str>,
        member_name: &str,
        isolation_type: &str,
        workdir: &str,
        access_mode: WorkspaceAccessMode,
        mounted_task_ids: Vec<String>,
        created_at: i64,
    ) -> Task {
        Task {
            id: id.to_string(),
            project_id: project_id.to_string(),
            project_name: project_name.to_string(),
            title: format!("Task {}", id),
            prompt: "work".to_string(),
            status: "done".to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: isolation_type.to_string(),
            workdir: workdir.to_string(),
            branch_name: Some(format!("feat/{}", id)),
            base_branch: Some("main".to_string()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".to_string(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ok".to_string()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 2,
            diff_additions: 30,
            diff_deletions: 5,
            team_id: team_id.map(str::to_string),
            member_name: member_name.to_string(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode,
            mounted_task_ids,
            last_activity_at: created_at,
            created_at,
            updated_at: created_at,
        }
    }

    #[tokio::test]
    async fn test_deliverables_dedup_single_repo_and_cross_repo_with_ro_reviewer() {
        let dir = std::env::temp_dir().join(format!("agent-teams-wd-svc-{}", Uuid::new_v4()));
        let fe_dir = dir.join("frontend");
        let be_dir = dir.join("backend");
        let fe_wt = dir.join("wt-fe");
        let be_wt = dir.join("wt-be");
        std::fs::create_dir_all(&fe_dir).unwrap();
        std::fs::create_dir_all(&be_dir).unwrap();
        std::fs::create_dir_all(&fe_wt).unwrap();
        std::fs::create_dir_all(&be_wt).unwrap();

        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        for (pid, name, path) in [
            ("p-fe", "frontend", &fe_dir),
            ("p-be", "backend", &be_dir),
        ] {
            db.upsert_project(&Project {
                id: pid.to_string(),
                name: name.to_string(),
                path: path.to_string_lossy().to_string(),
                description: String::new(),
                default_mode: "auto".to_string(),
                init_script: None,
                default_instructions: String::new(),
                kind: "user".to_string(),
                verify_command: None,
                delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
                autonomy_override: None,
                created_at: now,
            })
            .unwrap();
        }

        // 1. Single-repo write-review team: @dev (worktree RW) + @reviewer (shared RO)
        db.insert_team(&Team {
            id: "team-single".to_string(),
            title: "单仓写审".to_string(),
            goal: "写审".to_string(),
            status: "active".to_string(),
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
        let dev = make_task(
            "t-dev",
            "p-fe",
            "frontend",
            Some("team-single"),
            "dev",
            "worktree",
            &fe_wt.to_string_lossy(),
            WorkspaceAccessMode::ReadWrite,
            vec![],
            now,
        );
        let rev = make_task(
            "t-rev",
            "p-fe",
            "frontend",
            Some("team-single"),
            "reviewer",
            "shared",
            &fe_wt.to_string_lossy(),
            WorkspaceAccessMode::ReadOnly,
            vec!["t-dev".to_string()],
            now + 1,
        );
        db.insert_task(&dev).unwrap();
        db.insert_task(&rev).unwrap();

        let single_ws = orch.get_team_workspaces("team-single").unwrap();
        assert_eq!(single_ws.len(), 1);
        assert_eq!(single_ws[0].owner_task_id, "t-dev");
        assert_eq!(single_ws[0].participants.len(), 2);
        assert_eq!(
            single_ws[0].participants[0].access,
            WorkspaceParticipantAccess::OwnerRw
        );
        assert_eq!(
            single_ws[0].participants[1].access,
            WorkspaceParticipantAccess::MountedRo
        );
        // Querying via shared reviewer task_id transparently resolves to owner
        let via_rev = orch.get_task_workspaces("t-rev").unwrap();
        assert_eq!(via_rev.len(), 1);
        assert_eq!(via_rev[0].owner_task_id, "t-dev");

        // 2. Cross-repo team: @fe-dev (worktree RW) + @be-dev (worktree RW) + @cross-rev (RO mounting both)
        db.insert_team(&Team {
            id: "team-cross".to_string(),
            title: "跨仓联动".to_string(),
            goal: "联调".to_string(),
            status: "active".to_string(),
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
        let fe_dev = make_task(
            "t-fe",
            "p-fe",
            "frontend",
            Some("team-cross"),
            "fe-dev",
            "worktree",
            &fe_wt.to_string_lossy(),
            WorkspaceAccessMode::ReadWrite,
            vec![],
            now + 10,
        );
        let be_dev = make_task(
            "t-be",
            "p-be",
            "backend",
            Some("team-cross"),
            "be-dev",
            "worktree",
            &be_wt.to_string_lossy(),
            WorkspaceAccessMode::ReadWrite,
            vec![],
            now + 11,
        );
        let cross_rev = make_task(
            "t-cross-rev",
            "p-fe",
            "frontend",
            Some("team-cross"),
            "cross-rev",
            "direct",
            &fe_dir.to_string_lossy(),
            WorkspaceAccessMode::ReadOnly,
            vec!["t-fe".to_string(), "t-be".to_string()],
            now + 12,
        );
        db.insert_task(&fe_dev).unwrap();
        db.insert_task(&be_dev).unwrap();
        db.insert_task(&cross_rev).unwrap();

        let cross_ws = orch.get_team_workspaces("team-cross").unwrap();
        assert_eq!(cross_ws.len(), 2);
        assert_eq!(cross_ws[0].owner_task_id, "t-fe");
        assert_eq!(cross_ws[1].owner_task_id, "t-be");
        for ws in &cross_ws {
            assert!(ws
                .participants
                .iter()
                .any(|p| p.task_id == "t-cross-rev"
                    && p.access == WorkspaceParticipantAccess::MountedRo));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
