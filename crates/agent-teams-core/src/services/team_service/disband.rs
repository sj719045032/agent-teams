//! Safe two-phase team disbandment: stop all active members first, then clean only clean/unshared
//! worktrees while strictly preserving dirty or externally referenced worktrees.

use super::TeamService;
use crate::git;
use crate::logging;
use crate::models::{Task, TaskStatus, Team, TeamStatus};
use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet};

struct WorktreeGroup {
    project_id: String,
    workdir: String,
    branch_name: Option<String>,
    base_branch: Option<String>,
    pr_url: Option<String>,
    has_worktree_owner: bool,
    owner_task_ids: HashSet<String>,
    member_ids: Vec<String>,
    member_labels: Vec<String>,
}

impl TeamService {
    /// Disbands a collaboration team safely in two phases (see `docs/ARCHITECTURE.md` §4.2):
    /// - Phase 1: Stops & detaches ALL active members (`running | queued | waiting_input`) first
    ///   so no worker can still be executing inside any shared worktree.
    /// - Phase 2: Deduplicates worktree paths (when multiple members share one worktree via
    ///   `share_workdir_with`), checks uncommitted/unmerged changes, and ONLY auto-cleans clean
    ///   worktrees once no member or external task is using them; strictly preserves dirty/unmerged
    ///   worktrees and notifies the user.
    /// - Finally archives non-error members cleanly while retaining error members for inspection.
    pub fn disband_team(&self, team_id: &str) -> Result<Team> {
        let t_lock = self.team_locks.get(team_id);
        let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

        let _ = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        let members = self.db.list_tasks_for_team(team_id)?;
        let team_member_ids: HashSet<String> = members.iter().map(|m| m.id.clone()).collect();
        let error_member_ids: HashSet<String> = members
            .iter()
            .filter(|m| m.has_status(TaskStatus::Error))
            .map(|m| m.id.clone())
            .collect();

        // Phase 1: Stop & detach ALL active members BEFORE inspecting or cleaning any worktree.
        self.stop_active_team_members(&members);

        // Phase 2: Deduplicate worktree paths across members (including `share_workdir_with` peers),
        // check uncommitted/unmerged changes, and only auto-clean clean worktrees with no active users.
        let worktree_groups = group_team_worktrees(&members);
        let (cleaned_members, preserved_members, cleaned_task_ids) =
            self.cleanup_team_worktree_groups(worktree_groups, &team_member_ids);

        // Archive non-error members cleanly while retaining error members for inspection.
        for m in &members {
            if !error_member_ids.contains(&m.id) && !m.has_status(TaskStatus::Archived) {
                let step = if cleaned_task_ids.contains(&m.id) {
                    "已清理 Worktree 并归档"
                } else {
                    "小队已解散并归档"
                };
                let _ = self.db.update_task_status_if(
                    &m.id,
                    TaskStatus::DISBAND_ARCHIVE_STATUS_STRS,
                    TaskStatus::Archived.as_str(),
                    Some(step),
                    None,
                    None,
                    None,
                );
            }
        }

        self.db
            .update_team_status(team_id, TeamStatus::Disbanded.as_str())?;

        let mut note_parts = vec!["小队已解散，所有活跃成员已停止。".to_string()];
        if !cleaned_members.is_empty() {
            note_parts.push(format!(
                "已自动清理无改动的临时 Worktree：{}。",
                cleaned_members.join("、")
            ));
        }
        if !preserved_members.is_empty() {
            note_parts.push(format!(
                "⚠ 以下成员仍有未合并的代码改动，已保留其 Worktree，请点开成员详情先验收/合并：{}。",
                preserved_members.join("、")
            ));
        }
        let _ = self.db.append_team_message(
            team_id,
            None,
            "system",
            &[],
            &note_parts.join("\n"),
            "",
        );
        self.task_service.emit_tasks_changed();
        self.emit_teams_changed();
        self.db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("读取解散后的小队失败"))
    }

    fn stop_active_team_members(&self, members: &[Task]) {
        for m in members {
            self.task_service.clear_worktree_tracking(&m.id);
            if m.is_live() {
                self.approval_service.cancel_for_task(&m.id);
                self.stalled_notified
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&m.id);
                self.task_service.remove_queued_launch(&m.id);
                self.task_service.detach_and_stop_task_worker(&m.id);
                let _ = self.db.update_task_status_if(
                    &m.id,
                    TaskStatus::LIVE_STATUS_STRS,
                    TaskStatus::Stopped.as_str(),
                    Some("小队解散，已停止成员"),
                    None,
                    None,
                    None,
                );
                let _ = self.db.append_task_event(
                    &m.id,
                    TaskStatus::Stopped.as_str(),
                    None,
                    None,
                    "小队解散，进程已中止",
                );
                self.task_service.on_task_terminal_state(
                    Some(m),
                    &m.id,
                    TaskStatus::Stopped.as_str(),
                    None,
                    true,
                );
            }
        }
    }

    fn cleanup_team_worktree_groups(
        &self,
        worktree_groups: Vec<WorktreeGroup>,
        team_member_ids: &HashSet<String>,
    ) -> (Vec<String>, Vec<String>, HashSet<String>) {
        let mut cleaned_members: Vec<String> = Vec::new();
        let mut preserved_members: Vec<String> = Vec::new();
        let mut cleaned_task_ids: HashSet<String> = HashSet::new();

        for group in worktree_groups {
            if !group.has_worktree_owner {
                // Only `shared` references to an externally-owned worktree; never clean it here.
                continue;
            }
            let group_key = git::normalize_workdir_key(&group.workdir);
            let group_label = group.member_labels.join("、");
            let branch_hint = group.branch_name.as_deref().unwrap_or("worktree");

            let Ok(Some(project)) = self.db.get_project(&group.project_id) else {
                preserved_members.push(format!("{} ({})", group_label, branch_hint));
                continue;
            };

            // Pre-evaluate cleanup safety (including optional remote PR merge check) OUTSIDE
            // `project_git_lock` so network `gh` calls never stall concurrent git operations.
            let prechecked_safety = git::evaluate_worktree_cleanup_safety(
                &project.path,
                &group.workdir,
                group.branch_name.as_deref(),
                group.base_branch.as_deref(),
                group.pr_url.as_deref(),
                false,
            );

            // Hold project_git_lock across active-ref check, TOCTOU safety re-check, and cleanup
            // so no concurrent task dispatch/edit can race with worktree removal.
            let git_lock = self.project_git_locks.get(&group.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            let project_tasks = self
                .db
                .list_tasks_for_project(&group.project_id)
                .unwrap_or_default();
            let any_active_in_wt = project_tasks
                .iter()
                .any(|t| git::normalize_workdir_key(&t.workdir) == group_key && t.is_live());
            let any_external_ref = project_tasks.iter().any(|t| {
                !team_member_ids.contains(&t.id)
                    && git::normalize_workdir_key(&t.workdir) == group_key
            });

            if any_active_in_wt || any_external_ref {
                preserved_members.push(format!("{} ({})", group_label, branch_hint));
                continue;
            }

            let locally_unmerged =
                git::worktree_has_unmerged_changes(&group.workdir, group.base_branch.as_deref());
            let safe_via_merged_pr = if locally_unmerged {
                prechecked_safety.safe
                    && prechecked_safety.safe_reason
                        == Some(crate::models::WorktreeCleanupSafeReason::PrMerged)
                    && !git::is_dirty(&group.workdir)
                    && prechecked_safety
                        .verified_head_sha
                        .as_deref()
                        .is_some_and(|expected_head| {
                            git::head_commit_sha(std::path::Path::new(&group.workdir))
                                .ok()
                                .as_deref()
                                == Some(expected_head)
                        })
            } else {
                true
            };
            if locally_unmerged && !safe_via_merged_pr {
                preserved_members.push(format!("{} ({})", group_label, branch_hint));
                continue;
            }

            match git::cleanup_worktree(
                &project.path,
                &group.workdir,
                group.branch_name.as_deref(),
                true,
            ) {
                Ok(msg) => {
                    for tid in &group.member_ids {
                        let next_iso = if group.owner_task_ids.contains(tid) {
                            crate::models::ISOLATION_WORKTREE_CLEANED
                        } else {
                            crate::models::ISOLATION_DIRECT
                        };
                        let _ = self.db.update_task_workdir_and_isolation(
                            tid,
                            next_iso,
                            &project.path,
                            group.base_branch.as_deref(),
                        );
                        let _ = self.db.clear_task_conversation_id(tid);
                        if group.owner_task_ids.contains(tid) {
                            let _ = self.db.update_task_diff_stats(tid, 0, 0, 0);
                        }
                        let _ = self.db.append_task_event(tid, "cleanup", None, None, &msg);
                        cleaned_task_ids.insert(tid.clone());
                    }
                    cleaned_members.push(group_label);
                }
                Err(e) => {
                    logging::warn(
                        "team-disband",
                        &format!("解散小队自动清理 Worktree {} 失败: {}", group.workdir, e),
                    );
                    preserved_members.push(format!("{} ({})", group_label, branch_hint));
                }
            }
        }

        (cleaned_members, preserved_members, cleaned_task_ids)
    }
}

fn group_team_worktrees(members: &[Task]) -> Vec<WorktreeGroup> {
    let mut worktree_groups: Vec<WorktreeGroup> = Vec::new();
    let mut group_idx_by_key: HashMap<String, usize> = HashMap::new();

    for m in members {
        if !matches!(m.isolation_type.as_str(), "worktree" | "shared") {
            continue;
        }
        let key = git::normalize_workdir_key(&m.workdir);
        if key.is_empty() {
            continue;
        }
        let label = if m.member_name.is_empty() {
            m.title.clone()
        } else {
            format!("@{}", m.member_name)
        };
        if let Some(&idx) = group_idx_by_key.get(&key) {
            let g = &mut worktree_groups[idx];
            if m.isolation_type == "worktree" {
                g.has_worktree_owner = true;
                g.owner_task_ids.insert(m.id.clone());
                if g.branch_name.is_none() {
                    g.branch_name = m.branch_name.clone();
                }
                if g.base_branch.is_none() {
                    g.base_branch = m.base_branch.clone();
                }
            }
            if g.pr_url.is_none() {
                g.pr_url = m.pr_url.clone();
            }
            g.member_ids.push(m.id.clone());
            g.member_labels.push(label);
        } else {
            let idx = worktree_groups.len();
            group_idx_by_key.insert(key, idx);
            let mut owner_task_ids = HashSet::new();
            if m.isolation_type == "worktree" {
                owner_task_ids.insert(m.id.clone());
            }
            worktree_groups.push(WorktreeGroup {
                project_id: m.project_id.clone(),
                workdir: m.workdir.clone(),
                branch_name: m.branch_name.clone(),
                base_branch: m.base_branch.clone(),
                pr_url: m.pr_url.clone(),
                has_worktree_owner: m.isolation_type == "worktree",
                owner_task_ids,
                member_ids: vec![m.id.clone()],
                member_labels: vec![label],
            });
        }
    }

    worktree_groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_disband_team_stops_all_members_and_preserves_shared_dirty_worktree() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir =
            std::env::temp_dir().join(format!("agent-teams-disband-repo-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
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
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let db_path = repo_dir.join("test.db");
        let db = Arc::new(Database::open(db_path).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let dirty_wt = git::prepare_workdir_in_root(
            &repo_str,
            "disband-demo",
            "aaaa1111-shared",
            "shared dirty worktree",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let clean_wt = git::prepare_workdir_in_root(
            &repo_str,
            "disband-demo",
            "bbbb2222-clean",
            "clean worktree",
            "worktree",
            1,
            None,
            orch.worktrees_root(),
        )
        .unwrap();

        // Dirty the shared worktree
        let dirty_file = Path::new(&dirty_wt.workdir).join("wip.rs");
        std::fs::write(&dirty_file, "pub fn wip() {}\n").unwrap();

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&crate::models::Project {
            id: "proj-disband".into(),
            name: "disband-demo".into(),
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

        let team = Team {
            id: "team-disband-1".into(),
            title: "解散安全验证小队".into(),
            goal: "验证共享脏 worktree 保护".into(),
            status: "active".into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        let mk_task =
            |id: &str, name: &str, status: &str, iso: &str, wd: &str, br: Option<&str>| Task {
                id: id.into(),
                project_id: "proj-disband".into(),
                project_name: "disband-demo".into(),
                title: name.into(),
                prompt: "work".into(),
                status: status.into(),
                mode: "turbo".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: iso.into(),
                workdir: wd.into(),
                branch_name: br.map(str::to_string),
                base_branch: Some("main".into()),
                pr_url: None,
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
                team_id: Some("team-disband-1".into()),
                member_name: name.into(),
                verify_retries_used: 0,
                inherit_workdir_from: None,
                workflow_run_id: None,
                workflow_step_id: None,
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };

        // Member 1 owns dirty_wt (`worktree`), Member 2 shares dirty_wt (`shared`) and is still running!
        db.insert_task(&mk_task(
            "m-owner",
            "dev-codex",
            "running",
            "worktree",
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
        ))
        .unwrap();
        db.insert_task(&mk_task(
            "m-shared",
            "reviewer-claude",
            "running",
            "shared",
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
        ))
        .unwrap();
        // Member 3 owns a clean worktree (`worktree`) and is running
        db.insert_task(&mk_task(
            "m-clean",
            "helper-agy",
            "running",
            "worktree",
            &clean_wt.workdir,
            clean_wt.branch_name.as_deref(),
        ))
        .unwrap();

        // Register active worker runs & scheduler slots for all three members
        let (tx1, mut rx1) = oneshot::channel();
        let (tx2, mut rx2) = oneshot::channel();
        let (tx3, mut rx3) = oneshot::channel();
        let r1 = orch.workers.start_new_run("m-owner".into(), tx1);
        let r2 = orch.workers.start_new_run("m-shared".into(), tx2);
        let r3 = orch.workers.start_new_run("m-clean".into(), tx3);
        orch.scheduler.mark_running("m-owner", "proj-disband");
        orch.scheduler.mark_running("m-shared", "proj-disband");
        orch.scheduler.mark_running("m-clean", "proj-disband");

        let disbanded = orch.disband_team("team-disband-1").unwrap();
        assert_eq!(disbanded.status, "disbanded");

        // Phase 1 guarantees ALL active members were stopped, detached, and scheduler slots released
        assert!(rx1.try_recv().is_ok(), "m-owner cancel_tx must have fired");
        assert!(rx2.try_recv().is_ok(), "m-shared cancel_tx must have fired");
        assert!(rx3.try_recv().is_ok(), "m-clean cancel_tx must have fired");
        assert!(!orch.workers.is_current_run("m-owner", r1));
        assert!(!orch.workers.is_current_run("m-shared", r2));
        assert!(!orch.workers.is_current_run("m-clean", r3));
        assert_eq!(orch.scheduler.snapshot().running_count, 0);

        // Phase 2 guarantees shared dirty worktree is preserved intact while clean worktree is removed
        assert!(
            dirty_file.exists(),
            "shared dirty worktree must be preserved on disband"
        );
        assert!(
            !Path::new(&clean_wt.workdir).exists(),
            "clean worktree must be auto-cleaned on disband"
        );

        let m_owner_after = db.get_task("m-owner").unwrap().unwrap();
        let m_shared_after = db.get_task("m-shared").unwrap().unwrap();
        let m_clean_after = db.get_task("m-clean").unwrap().unwrap();
        assert_eq!(m_owner_after.status, "archived");
        assert_eq!(m_shared_after.status, "archived");
        assert_eq!(m_clean_after.status, "archived");
        assert_eq!(
            m_clean_after.isolation_type,
            crate::models::ISOLATION_WORKTREE_CLEANED
        );
        assert_eq!(m_owner_after.isolation_type, "worktree");

        let msgs = db.list_team_messages("team-disband-1", None, 20).unwrap();
        let last_msg = &msgs.last().unwrap().content;
        assert!(last_msg.contains("@helper-agy"));
        assert!(last_msg.contains("@dev-codex"));
        assert!(last_msg.contains("@reviewer-claude"));

        let _ = git::cleanup_worktree(
            &repo_str,
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&repo_dir);
    }
}
