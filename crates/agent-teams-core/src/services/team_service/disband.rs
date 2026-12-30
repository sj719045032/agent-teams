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

    /// Restores (undisbands) a `TeamStatus::Disbanded` collaboration team safely:
    /// - Guarded by `team_lock` + atomic CAS (`WHERE status = 'disbanded'`) resetting
    ///   `handoff_rounds_used = 0` so concurrent callers cannot double-restore or race.
    /// - Unarchives every `TaskStatus::Archived` member consistently with `unarchive_task`
    ///   (non-empty `final_summary` -> `TaskStatus::Done`, otherwise `TaskStatus::Stopped`),
    ///   while retaining `TaskStatus::Error` members for inspection.
    /// - Derives the restored `TeamStatus` strictly from member states (`AGENTS.md §1.2`):
    ///   `TeamStatus::Completed` iff ALL members are `Done` (zero `Error`/`Stopped`/`Standby`),
    ///   otherwise `TeamStatus::Paused`. Never auto-spawns workers or bypasses `VerificationReceipt`.
    /// - Preserved dirty/unmerged worktrees remain immediately inspectable & deliverable;
    ///   previously cleaned worktrees (`worktree_cleaned`) auto-recreate cleanly on next wake/resume.
    pub fn restore_team(&self, team_id: &str) -> Result<crate::models::TeamDetail> {
        {
            let t_lock = self.team_locks.get(team_id);
            let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

            let team = self
                .db
                .get_team(team_id)?
                .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
            if !team.is_restorable() {
                return Err(anyhow!("该协作小队未处于已解散状态，无需恢复"));
            }

            let members = self.db.list_tasks_for_team(team_id)?;
            if members.is_empty() {
                return Err(anyhow!("该协作小队没有可恢复的成员"));
            }

            let mut member_restore_plans: Vec<(&Task, TaskStatus, &'static str)> =
                Vec::with_capacity(members.len());
            let mut missing_worktree_members: Vec<&Task> = Vec::new();
            let mut preserved_worktrees: Vec<String> = Vec::new();
            let mut cleaned_worktrees: Vec<String> = Vec::new();
            let mut all_members_done = true;

            for m in &members {
                let label = if m.member_name.trim().is_empty() {
                    m.title.clone()
                } else {
                    format!("@{}", m.member_name)
                };
                let mut needs_worktree_recreate = false;
                if m.isolation_type == crate::models::ISOLATION_WORKTREE {
                    if std::path::Path::new(&m.workdir).exists() {
                        preserved_worktrees.push(label);
                    } else {
                        needs_worktree_recreate = true;
                        missing_worktree_members.push(m);
                        cleaned_worktrees.push(label);
                    }
                } else if m.isolation_type == crate::models::ISOLATION_WORKTREE_CLEANED {
                    needs_worktree_recreate = true;
                    cleaned_worktrees.push(label);
                }

                if m.has_status(TaskStatus::Archived) {
                    let target_status = if m
                        .final_summary
                        .as_deref()
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false)
                    {
                        TaskStatus::Done
                    } else {
                        TaskStatus::Stopped
                    };
                    if target_status != TaskStatus::Done {
                        all_members_done = false;
                    }
                    let step_text = if needs_worktree_recreate {
                        "已撤销解散（原 Worktree 已清理，续跑时将自动重建）"
                    } else {
                        "已撤销解散，可继续协作或验收"
                    };
                    member_restore_plans.push((m, target_status, step_text));
                } else if !m.has_status(TaskStatus::Done) {
                    all_members_done = false;
                }
            }

            let next_team_status = if all_members_done {
                TeamStatus::Completed
            } else {
                TeamStatus::Paused
            };

            // Atomic CAS (`WHERE status = 'disbanded'`) BEFORE unarchiving members so racing
            // callers never leave partially unarchived members.
            if !self
                .db
                .restore_disbanded_team_status(team_id, next_team_status.as_str())?
            {
                return Err(anyhow!("小队状态已发生变化，无法恢复"));
            }

            // Normalize any worktree whose on-disk directory vanished while disbanded (e.g. manual
            // deletion or GC) to `worktree_cleaned` so subsequent `@mention` wake / resume runs
            // `ensure_worktree_for_cleaned_task` and recreates a clean isolated worktree instead
            // of failing on a missing directory.
            for m in &missing_worktree_members {
                let fallback_workdir = self
                    .db
                    .get_project(&m.project_id)
                    .ok()
                    .flatten()
                    .map(|p| p.path)
                    .unwrap_or_else(|| m.workdir.clone());
                let _ = self.db.update_task_workdir_and_isolation(
                    &m.id,
                    crate::models::ISOLATION_WORKTREE_CLEANED,
                    &fallback_workdir,
                    m.base_branch.as_deref(),
                );
                let _ = self.db.clear_task_conversation_id(&m.id);
                let _ = self.db.update_task_diff_stats(&m.id, 0, 0, 0);
            }

            for (m, target_status, step_text) in &member_restore_plans {
                let _ = self.db.update_task_status_if(
                    &m.id,
                    &[TaskStatus::Archived.as_str()],
                    target_status.as_str(),
                    Some(step_text),
                    None,
                    None,
                    None,
                );
            }

            let status_label = if next_team_status == TeamStatus::Completed {
                "已完成"
            } else {
                "已暂停"
            };
            let mut note_parts = vec![format!(
                "已撤销小队解散，状态已恢复为「{}」。可在留言板 @ 成员继续协作，或直接验收/合并代码改动。",
                status_label
            )];
            if !preserved_worktrees.is_empty() {
                note_parts.push(format!(
                    "保留中的 Worktree 可继续验收或交付：{}。",
                    preserved_worktrees.join("、")
                ));
            }
            if !cleaned_worktrees.is_empty() {
                note_parts.push(format!(
                    "以下成员原 Worktree 已被清理，后续 @ 唤醒或续跑时将自动基于最新主分支重建隔离 Worktree：{}。",
                    cleaned_worktrees.join("、")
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
            let _ = self.db.record_audit_log(
                None,
                "team_restore",
                team_id,
                next_team_status.as_str(),
                &format!(
                    "unarchived_members={} preserved_wt={} cleaned_wt={}",
                    member_restore_plans.len(),
                    preserved_worktrees.len(),
                    cleaned_worktrees.len()
                ),
            );
        }

        self.task_service.emit_tasks_changed();
        self.emit_teams_changed();
        self.get_team_detail(team_id)
    }

    fn stop_active_team_members(&self, members: &[Task]) {
        for m in members {
            self.task_service.clear_worktree_tracking(&m.id);
            if m.is_live() {
                self.approval_service.cancel_for_task(&m.id);
                self.stall_alerts.clear(&m.id);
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
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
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
                access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                mounted_task_ids: vec![],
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

    #[tokio::test]
    async fn test_restore_team_state_transitions_worktree_preservation_and_cleaned_wake_recreation() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir =
            std::env::temp_dir().join(format!("agent-teams-restore-repo-{}", Uuid::new_v4()));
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

        let db = Arc::new(Database::open(repo_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();

        db.upsert_project(&crate::models::Project {
            id: "proj-restore".into(),
            name: "restore-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // Team A: all members had final_summary; one dirty worktree preserved + one clean worktree cleaned
        let dirty_wt = git::prepare_workdir_in_root(
            &repo_str,
            "restore-demo",
            "aaaa3333-dirty",
            "dirty restore",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let clean_wt = git::prepare_workdir_in_root(
            &repo_str,
            "restore-demo",
            "bbbb4444-clean",
            "clean restore",
            "worktree",
            1,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let dirty_file = Path::new(&dirty_wt.workdir).join("kept.rs");
        std::fs::write(&dirty_file, "pub fn kept() {}\n").unwrap();

        db.insert_team(&Team {
            id: "team-restore-completed".into(),
            title: "已完成恢复测试小队".into(),
            goal: "测试撤销解散".into(),
            status: TeamStatus::Completed.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 4,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        let mk_member = |id: &str,
                         team_id: &str,
                         name: &str,
                         status: TaskStatus,
                         iso: &str,
                         wd: &str,
                         br: Option<&str>,
                         summary: Option<&str>| Task {
            id: id.into(),
            project_id: "proj-restore".into(),
            project_name: "restore-demo".into(),
            title: name.into(),
            prompt: "work".into(),
            status: status.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "unsupported-cli".into(),
            isolation_type: iso.into(),
            workdir: wd.into(),
            branch_name: br.map(str::to_string),
            base_branch: Some("main".into()),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: summary.map(str::to_string),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some(team_id.into()),
            member_name: name.into(),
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

        db.insert_task(&mk_member(
            "mr-dirty",
            "team-restore-completed",
            "coder",
            TaskStatus::Done,
            "worktree",
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
            Some("implemented"),
        ))
        .unwrap();
        db.insert_task(&mk_member(
            "mr-clean",
            "team-restore-completed",
            "helper",
            TaskStatus::Done,
            "worktree",
            &clean_wt.workdir,
            clean_wt.branch_name.as_deref(),
            Some("checked"),
        ))
        .unwrap();

        // Cannot restore a team that is NOT disbanded
        assert!(orch.restore_team("team-restore-completed").is_err());

        // Disband -> clean_wt removed, dirty_wt preserved, members archived
        orch.disband_team("team-restore-completed").unwrap();
        assert!(!Path::new(&clean_wt.workdir).exists());
        assert!(dirty_file.exists());
        assert_eq!(
            db.get_task("mr-clean").unwrap().unwrap().isolation_type,
            crate::models::ISOLATION_WORKTREE_CLEANED
        );

        // Restore -> team returns to `completed` with handoff_rounds_used reset to 0 and members unarchived to `done`
        let restored = orch.restore_team("team-restore-completed").unwrap();
        assert_eq!(restored.team.status, TeamStatus::Completed.as_str());
        assert_eq!(restored.team.handoff_rounds_used, 0);
        let dirty_after = db.get_task("mr-dirty").unwrap().unwrap();
        let clean_after = db.get_task("mr-clean").unwrap().unwrap();
        assert_eq!(dirty_after.status, TaskStatus::Done.as_str());
        assert_eq!(clean_after.status, TaskStatus::Done.as_str());
        assert!(dirty_file.exists());
        assert_eq!(dirty_after.isolation_type, "worktree");
        assert_eq!(
            clean_after.isolation_type,
            crate::models::ISOLATION_WORKTREE_CLEANED
        );
        assert!(restored
            .messages
            .last()
            .unwrap()
            .content
            .contains("已撤销小队解散"));

        // Second restore attempt rejects cleanly (already restored)
        assert!(orch.restore_team("team-restore-completed").is_err());

        // Waking the `worktree_cleaned` member via `@helper` on the board MUST recreate a fresh
        // isolated worktree rather than falling back to editing the main repository!
        let _ = orch
            .post_team_message(
                "team-restore-completed",
                None,
                "user",
                &[],
                "@helper 请补充回归测试",
                false,
                &[],
            )
            .unwrap();
        let helper_woken = db.get_task("mr-clean").unwrap().unwrap();
        assert_eq!(
            helper_woken.isolation_type,
            crate::models::ISOLATION_WORKTREE,
            "waking a worktree_cleaned restored member must recreate an isolated worktree"
        );
        assert_ne!(helper_woken.workdir, repo_str);
        assert!(Path::new(&helper_woken.workdir).join(".git").exists());

        // Team B: mixed interrupted/error members restore into `paused` (never `completed`)
        db.insert_team(&Team {
            id: "team-restore-paused".into(),
            title: "异常中断恢复测试小队".into(),
            goal: "验证 paused 推导".into(),
            status: TeamStatus::Paused.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 2,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.insert_task(&mk_member(
            "mp-done",
            "team-restore-paused",
            "m1",
            TaskStatus::Done,
            "direct",
            &repo_str,
            None,
            Some("ok"),
        ))
        .unwrap();
        db.insert_task(&mk_member(
            "mp-stopped",
            "team-restore-paused",
            "m2",
            TaskStatus::Stopped,
            "direct",
            &repo_str,
            None,
            None,
        ))
        .unwrap();
        db.insert_task(&mk_member(
            "mp-err",
            "team-restore-paused",
            "m3",
            TaskStatus::Error,
            "direct",
            &repo_str,
            None,
            None,
        ))
        .unwrap();

        orch.disband_team("team-restore-paused").unwrap();
        let restored_paused = orch.restore_team("team-restore-paused").unwrap();
        assert_eq!(restored_paused.team.status, TeamStatus::Paused.as_str());
        assert_eq!(
            db.get_task("mp-done").unwrap().unwrap().status,
            TaskStatus::Done.as_str()
        );
        assert_eq!(
            db.get_task("mp-stopped").unwrap().unwrap().status,
            TaskStatus::Stopped.as_str()
        );
        assert_eq!(
            db.get_task("mp-err").unwrap().unwrap().status,
            TaskStatus::Error.as_str()
        );

        let _ = git::cleanup_worktree(
            &repo_str,
            &helper_woken.workdir,
            helper_woken.branch_name.as_deref(),
            true,
        );
        let _ = git::cleanup_worktree(
            &repo_str,
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&repo_dir);
    }

    #[tokio::test]
    async fn test_restore_team_normalizes_missing_on_disk_worktree_to_cleaned_and_recreates_on_wake(
    ) {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = std::env::temp_dir().join(format!(
            "agent-teams-restore-missing-wt-{}",
            Uuid::new_v4()
        ));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let db = Arc::new(Database::open(repo_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();

        db.upsert_project(&crate::models::Project {
            id: "proj-missing-wt".into(),
            name: "missing-wt-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let wt = git::prepare_workdir_in_root(
            &repo_str,
            "missing-wt-demo",
            "cccc5555-vanished",
            "vanished worktree",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        std::fs::write(Path::new(&wt.workdir).join("wip.txt"), "dirty\n").unwrap();

        db.insert_team(&Team {
            id: "team-missing-wt".into(),
            title: "缺失目录恢复测试小队".into(),
            goal: "验证缺失目录归一重建".into(),
            status: TeamStatus::Completed.as_str().into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 1,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "m-vanished".into(),
            project_id: "proj-missing-wt".into(),
            project_name: "missing-wt-demo".into(),
            title: "coder".into(),
            prompt: "work".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "unsupported-cli".into(),
            isolation_type: crate::models::ISOLATION_WORKTREE.into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: Some("main".into()),
            pr_url: None,
            agy_conversation_id: Some("old-conv".into()),
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
            diff_deletions: 0,
            team_id: Some("team-missing-wt".into()),
            member_name: "coder".into(),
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

        // Disband preserves dirty worktree, then simulate manual deletion / GC removing it from disk.
        orch.disband_team("team-missing-wt").unwrap();
        git::cleanup_worktree(&repo_str, &wt.workdir, wt.branch_name.as_deref(), true).unwrap();
        assert!(!Path::new(&wt.workdir).exists());

        // Restore MUST normalize DB state to `worktree_cleaned` + `project.path` + clear old session/diff.
        let restored = orch.restore_team("team-missing-wt").unwrap();
        assert_eq!(restored.team.status, TeamStatus::Completed.as_str());
        let member_after = db.get_task("m-vanished").unwrap().unwrap();
        assert_eq!(
            member_after.isolation_type,
            crate::models::ISOLATION_WORKTREE_CLEANED
        );
        assert_eq!(member_after.workdir, repo_str);
        assert_eq!(member_after.agy_conversation_id, None);
        assert_eq!(member_after.diff_files_count, 0);
        assert!(member_after.latest_step_text.contains("自动重建"));

        // Subsequent `@coder` board wake cleanly recreates a fresh isolated worktree!
        let _ = orch
            .post_team_message(
                "team-missing-wt",
                None,
                "user",
                &[],
                "@coder 继续完善",
                false,
                &[],
            )
            .unwrap();
        let recreated = db.get_task("m-vanished").unwrap().unwrap();
        assert_eq!(recreated.isolation_type, crate::models::ISOLATION_WORKTREE);
        assert_ne!(recreated.workdir, repo_str);
        assert!(Path::new(&recreated.workdir).join(".git").exists());

        let _ = git::cleanup_worktree(
            &repo_str,
            &recreated.workdir,
            recreated.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(db.worktrees_root());
        let _ = std::fs::remove_dir_all(&repo_dir);
    }
}
