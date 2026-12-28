//! Atomic task delivery (`DeliveryService`) enforcing the Verification Invariant:
//! - Refuses auto-merge or Ready PR when `verify_command` is missing or the latest
//!   `VerificationReceipt` is absent, failed, or stale (working-tree hash mismatch).
//! - Executes atomic `MergeAndCleanup` (merge -> cleanup worktree & branch -> archive ->
//!   safe team disband if no other unmerged team worktrees remain), preserving worktree with
//!   zero data loss on merge conflict or dirty main repo.

use crate::git;
use crate::models::{DeliveryAction, DeliveryOutcome, DeliveryPolicy, Project, VerificationReceipt};
use crate::orchestrator::Orchestrator;

impl Orchestrator {
    /// Checks that `project` has a configured `verify_command` AND `task_id` holds a fresh,
    /// passing `VerificationReceipt` whose `worktree_tree_hash` matches the current on-disk tree.
    fn enforce_verification_gate(
        &self,
        task_id: &str,
        project: &Project,
    ) -> Result<VerificationReceipt, String> {
        let configured_cmd = project
            .verify_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(cmd) = configured_cmd else {
            return Err(format!(
                "项目「{}」未配置确定性验证门禁命令（verify_command），已拒绝自动合并或发布 Ready PR（已保留 Worktree 等待人工验收）。",
                project.name
            ));
        };

        let (is_fresh_and_passed, latest_receipt, _current_tree_hash) =
            self.check_verification_freshness(task_id)?;

        if is_fresh_and_passed {
            if let Some(receipt) = latest_receipt {
                return Ok(receipt);
            }
        }

        match latest_receipt {
            None => Err(
                "该任务尚未运行或通过确定性验证门禁，请先执行验证后再交付。".to_string(),
            ),
            Some(r) if !r.passed => Err(format!(
                "最近一次验证门禁未通过（exit {}），拒绝自动交付，请先修复并重新验证。",
                r.exit_code
            )),
            Some(r) if r.command.trim() != cmd => Err(
                "项目验证门禁命令已变更，旧验证凭证已失效，请重新运行验证门禁。".to_string(),
            ),
            Some(_) => Err(
                "工作区代码在最近一次验证通过后发生了新的改动（tree hash 不匹配），请重新运行验证门禁。"
                    .to_string(),
            ),
        }
    }

    /// Executes an atomic delivery action (`MergeAndCleanup`, `CreateDraftPr`, or `CreateReadyPr`)
    /// for `task_id`.
    ///
    /// When `require_verification` is `true`, strictly enforces the Verification Invariant and
    /// returns `Err(reason)` if no fresh passing `VerificationReceipt` exists for the current
    /// worktree state.
    pub async fn deliver_task(
        &self,
        task_id: &str,
        action: DeliveryAction,
        require_verification: bool,
    ) -> Result<DeliveryOutcome, String> {
        let task = self
            .db
            .get_task(task_id)
            .map_err(|e| format!("读取任务失败: {}", e))?
            .ok_or_else(|| format!("找不到任务: {}", task_id))?;
        let project = self
            .db
            .get_project(&task.project_id)
            .map_err(|e| format!("读取所属项目失败: {}", e))?
            .ok_or_else(|| format!("找不到所属项目: {}", task.project_id))?;

        let receipt_id = if require_verification {
            match self.enforce_verification_gate(task_id, &project) {
                Ok(receipt) => Some(receipt.id),
                Err(reason) => {
                    let _ = self.db.record_audit_log(
                        Some(task_id),
                        "task_delivery",
                        action.as_str(),
                        "rejected",
                        &reason,
                    );
                    return Err(reason);
                }
            }
        } else {
            self.check_verification_freshness(task_id)
                .ok()
                .and_then(|(fresh, r, _)| if fresh { r.map(|x| x.id) } else { None })
        };

        match action {
            DeliveryAction::MergeAndCleanup => {
                let merge_res = self.merge_task_worktree(task_id).map_err(|e| {
                    let msg = e.to_string();
                    let _ = self.db.record_audit_log(
                        Some(task_id),
                        "task_delivery",
                        action.as_str(),
                        "failed",
                        &msg,
                    );
                    msg
                })?;

                if !merge_res.success {
                    let detail = if merge_res.conflicted_files.is_empty() {
                        merge_res.message.clone()
                    } else {
                        format!(
                            "{} 冲突文件：{}",
                            merge_res.message,
                            merge_res.conflicted_files.join(", ")
                        )
                    };
                    if let Ok(ev) = self.db.append_task_event(
                        task_id,
                        "delivery",
                        None,
                        Some("delivery_blocked"),
                        &format!("自动合并未完成（已保留 Worktree 现场）：{}", detail),
                    ) {
                        self.emit_event("task-event", ev);
                    }
                    let _ = self.db.record_audit_log(
                        Some(task_id),
                        "task_delivery",
                        action.as_str(),
                        "merge_failed",
                        &detail,
                    );
                    return Err(detail);
                }

                // Clean merge succeeded -> remove worktree + delete feature branch + archive task.
                let cleanup_msg = self.cleanup_task_worktree(task_id, true).map_err(|e| {
                    let msg = format!("合并已成功，但清理 Worktree 失败: {}", e);
                    let _ = self.db.record_audit_log(
                        Some(task_id),
                        "task_delivery",
                        action.as_str(),
                        "cleanup_failed",
                        &msg,
                    );
                    msg
                })?;

                // Ensure task is archived even if cleanup left an earlier status.
                let archived = match self.db.get_task(task_id).ok().flatten() {
                    Some(t) if t.status == "archived" => true,
                    _ => self.archive_task(task_id).is_ok(),
                };

                // If task belongs to a team, auto-disband the team ONLY when no other member
                // is still active or holds an unmerged worktree.
                let mut team_disbanded = false;
                if let Some(ref team_id) = task.team_id {
                    let should_disband = match (
                        self.db.get_team(team_id).ok().flatten(),
                        self.db.list_tasks_for_team(team_id).ok(),
                    ) {
                        (Some(team), Some(members)) if team.status != "disbanded" => {
                            let any_other_active = members.iter().any(|m| {
                                m.id != task_id
                                    && matches!(
                                        m.status.as_str(),
                                        "running" | "queued" | "waiting_input"
                                    )
                            });
                            let any_other_unmerged_worktree = members.iter().any(|m| {
                                m.id != task_id
                                    && m.isolation_type == "worktree"
                                    && git::worktree_has_unmerged_changes(
                                        &m.workdir,
                                        m.base_branch.as_deref(),
                                    )
                            });
                            !any_other_active && !any_other_unmerged_worktree
                        }
                        _ => false,
                    };

                    if should_disband && self.disband_team(team_id).is_ok() {
                        team_disbanded = true;
                    }
                }

                let summary = format!(
                    "原子交付完成：{} {} {}",
                    merge_res.message,
                    cleanup_msg,
                    if team_disbanded {
                        "已自动解散协作小队并归档任务。"
                    } else {
                        "任务已归档。"
                    }
                );
                if let Ok(ev) = self.db.append_task_event(
                    task_id,
                    "delivery",
                    None,
                    Some("delivery_completed"),
                    &summary,
                ) {
                    self.emit_event("task-event", ev);
                }
                let _ = self.db.record_audit_log(
                    Some(task_id),
                    "task_delivery",
                    action.as_str(),
                    "merged_and_cleaned",
                    &format!(
                        "receipt={:?} team_disbanded={} archived={}",
                        receipt_id, team_disbanded, archived
                    ),
                );
                self.emit_tasks_changed();

                Ok(DeliveryOutcome {
                    action,
                    merged: true,
                    cleaned_up: true,
                    team_disbanded,
                    archived,
                    pr_url: None,
                    downgraded_reason: None,
                    receipt_id,
                })
            }
            DeliveryAction::CreateDraftPr | DeliveryAction::CreateReadyPr => {
                let draft = matches!(action, DeliveryAction::CreateDraftPr);
                let pr_res = self
                    .create_task_pr(task_id, None, None, draft, None)
                    .map_err(|e| {
                        let msg = e.to_string();
                        let _ = self.db.record_audit_log(
                            Some(task_id),
                            "task_delivery",
                            action.as_str(),
                            "failed",
                            &msg,
                        );
                        msg
                    })?;

                let pr_url = if pr_res.pr_url.trim().is_empty() {
                    None
                } else {
                    Some(pr_res.pr_url.clone())
                };
                if let Some(ref url) = pr_url {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        let _ = self.db.update_task_pr_url(task_id, Some(url));
                    }
                }

                let label = if draft { "Draft PR" } else { "Ready PR" };
                let event_text = format!(
                    "已创建 {}：{}",
                    label,
                    pr_url.as_deref().unwrap_or(&pr_res.message)
                );
                if let Ok(ev) = self.db.append_task_event(
                    task_id,
                    "delivery",
                    None,
                    Some("delivery_pr"),
                    &event_text,
                ) {
                    self.emit_event("task-event", ev);
                }
                let _ = self.db.record_audit_log(
                    Some(task_id),
                    "task_delivery",
                    action.as_str(),
                    if draft {
                        "created_draft_pr"
                    } else {
                        "created_ready_pr"
                    },
                    &format!("receipt={:?} pr_url={:?}", receipt_id, pr_url),
                );
                self.emit_tasks_changed();

                Ok(DeliveryOutcome {
                    action,
                    merged: false,
                    cleaned_up: false,
                    team_disbanded: false,
                    archived: false,
                    pr_url,
                    downgraded_reason: None,
                    receipt_id,
                })
            }
        }
    }

    /// Evaluates the project's configured `DeliveryPolicy` and executes automated delivery
    /// safely, downgrading cleanly to `KeepWorktreeForReview` (with `downgraded_reason` and
    /// zero worktree loss) whenever the Verification Invariant is not satisfied.
    pub async fn auto_deliver_task_by_policy(
        &self,
        task_id: &str,
    ) -> Result<DeliveryOutcome, String> {
        let task = self
            .db
            .get_task(task_id)
            .map_err(|e| format!("读取任务失败: {}", e))?
            .ok_or_else(|| format!("找不到任务: {}", task_id))?;
        let project = self
            .db
            .get_project(&task.project_id)
            .map_err(|e| format!("读取所属项目失败: {}", e))?
            .ok_or_else(|| format!("找不到所属项目: {}", task.project_id))?;

        let downgrade = |action: DeliveryAction, reason: String| -> DeliveryOutcome {
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "delivery",
                None,
                Some("delivery_downgraded"),
                &format!("自动交付已安全降级为保留 Worktree 等待验收：{}", reason),
            ) {
                self.emit_event("task-event", ev);
            }
            let _ = self.db.record_audit_log(
                Some(task_id),
                "task_delivery",
                action.as_str(),
                "downgraded",
                &reason,
            );
            DeliveryOutcome {
                action,
                merged: false,
                cleaned_up: false,
                team_disbanded: false,
                archived: false,
                pr_url: None,
                downgraded_reason: Some(reason),
                receipt_id: None,
            }
        };

        match project.delivery_policy {
            DeliveryPolicy::KeepWorktreeForReview => {
                let receipt_id = self
                    .check_verification_freshness(task_id)
                    .ok()
                    .and_then(|(fresh, r, _)| if fresh { r.map(|x| x.id) } else { None });
                Ok(DeliveryOutcome {
                    action: DeliveryAction::MergeAndCleanup,
                    merged: false,
                    cleaned_up: false,
                    team_disbanded: false,
                    archived: false,
                    pr_url: None,
                    downgraded_reason: None,
                    receipt_id,
                })
            }
            DeliveryPolicy::CreateDraftPr => {
                let has_verify_cmd = project
                    .verify_command
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty());
                if has_verify_cmd {
                    if let Err(reason) = self.enforce_verification_gate(task_id, &project) {
                        return Ok(downgrade(DeliveryAction::CreateDraftPr, reason));
                    }
                }
                self.deliver_task(task_id, DeliveryAction::CreateDraftPr, false)
                    .await
            }
            DeliveryPolicy::CreateReadyPr => {
                if let Err(reason) = self.enforce_verification_gate(task_id, &project) {
                    return Ok(downgrade(DeliveryAction::CreateReadyPr, reason));
                }
                self.deliver_task(task_id, DeliveryAction::CreateReadyPr, true)
                    .await
            }
            DeliveryPolicy::LocalMergeAndCleanup => {
                if let Err(reason) = self.enforce_verification_gate(task_id, &project) {
                    return Ok(downgrade(DeliveryAction::MergeAndCleanup, reason));
                }
                self.deliver_task(task_id, DeliveryAction::MergeAndCleanup, true)
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::git;
    use crate::host::HostBridge;
    use crate::models::{DeliveryPolicy, Project, Task, Team};
    use chrono::Utc;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;
    use uuid::Uuid;

    struct NoopHost;
    impl HostBridge for NoopHost {
        fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
        fn notify(&self, _title: &str, _body: &str) {}
    }

    struct DeliveryFixture {
        repo_dir: PathBuf,
        db_dir: PathBuf,
        project_name: String,
        orch: Arc<Orchestrator>,
        db: Arc<Database>,
        worktrees_to_clean: Vec<(String, Option<String>)>,
    }

    impl DeliveryFixture {
        fn new(verify_command: Option<&str>, delivery_policy: DeliveryPolicy) -> Self {
            let suffix = Uuid::new_v4();
            let short_suffix: String = suffix.to_string().chars().take(8).collect();
            let project_name = format!("deliv-demo-{}", short_suffix);
            let repo_dir = std::env::temp_dir().join(format!("baton-deliv-repo-{}", suffix));
            let db_dir = std::env::temp_dir().join(format!("baton-deliv-db-{}", suffix));
            std::fs::create_dir_all(&repo_dir).unwrap();
            std::fs::create_dir_all(&db_dir).unwrap();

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
            std::fs::write(repo_dir.join("app.txt"), "line1\n").unwrap();
            run_git(&["add", "-A"]);
            run_git(&["commit", "-m", "initial"]);

            let db = Arc::new(Database::open(db_dir.join("data.db")).unwrap());
            let orch = Orchestrator::new(
                Arc::clone(&db),
                Arc::new(NoopHost),
                tokio::runtime::Handle::current(),
            );

            let now = Utc::now().timestamp_millis();
            db.upsert_project(&Project {
                id: "proj-deliv".into(),
                name: project_name.clone(),
                path: repo_str,
                description: String::new(),
                default_mode: "turbo".into(),
                init_script: None,
                default_instructions: String::new(),
                kind: "user".into(),
                verify_command: verify_command.map(str::to_string),
                delivery_policy,
                autonomy_override: None,
                created_at: now,
            })
            .unwrap();

            Self {
                repo_dir,
                db_dir,
                project_name,
                orch,
                db,
                worktrees_to_clean: Vec::new(),
            }
        }

        fn create_worktree_task(
            &mut self,
            title: &str,
            team_id: Option<&str>,
            member_name: &str,
        ) -> Task {
            let task_id = Uuid::new_v4().to_string();
            let repo_str = self.repo_dir.to_string_lossy().to_string();
            let wt = git::prepare_workdir(
                &repo_str,
                &self.project_name,
                &task_id,
                title,
                "worktree",
                0,
                None,
            )
            .unwrap();
            self.worktrees_to_clean
                .push((wt.workdir.clone(), wt.branch_name.clone()));

            let now = Utc::now().timestamp_millis();
            let task = Task {
                id: task_id,
                project_id: "proj-deliv".into(),
                project_name: self.project_name.clone(),
                title: title.into(),
                prompt: "implement".into(),
                status: "done".into(),
                mode: "turbo".into(),
                model: String::new(),
                provider: "agy".into(),
                isolation_type: "worktree".into(),
                workdir: wt.workdir,
                branch_name: wt.branch_name,
                base_branch: wt.base_branch,
                pr_url: None,
                agy_conversation_id: None,
                latest_step_text: "done".into(),
                latest_step_kind: crate::models::default_step_kind(),
                final_summary: Some("implemented".into()),
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 1,
                diff_additions: 1,
                diff_deletions: 0,
                team_id: team_id.map(str::to_string),
                member_name: member_name.into(),
                verify_retries_used: 0,
                inherit_workdir_from: None,
                workflow_run_id: None,
                workflow_step_id: None,
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };
            self.db.insert_task(&task).unwrap();
            task
        }
    }

    impl Drop for DeliveryFixture {
        fn drop(&mut self) {
            let repo_str = self.repo_dir.to_string_lossy().to_string();
            for (wt, br) in &self.worktrees_to_clean {
                let _ = git::cleanup_worktree(&repo_str, wt, br.as_deref(), true);
            }
            let wt_parent = crate::models::data_dir()
                .join("worktrees")
                .join(&self.project_name);
            let _ = std::fs::remove_dir_all(&wt_parent);
            let _ = std::fs::remove_dir_all(&self.repo_dir);
            let _ = std::fs::remove_dir_all(&self.db_dir);
        }
    }

    #[tokio::test]
    async fn test_delivery_green_receipt_atomic_merge_cleanup_archive_and_team_disband() {
        let mut fx = DeliveryFixture::new(
            Some("test -f feature.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
        );

        let now = Utc::now().timestamp_millis();
        fx.db
            .insert_team(&Team {
                id: "team-deliv-1".into(),
                title: "交付测试小队".into(),
                goal: "完成特性并交付".into(),
                status: "completed".into(),
                max_handoff_rounds: 6,
                handoff_rounds_used: 1,
                created_at: now,
                updated_at: now,
            })
            .unwrap();

        let coder = fx.create_worktree_task("Add feature", Some("team-deliv-1"), "coder");
        // Add a read-only reviewer sharing the coder's workdir
        let reviewer = Task {
            id: format!("task-rev-{}", Uuid::new_v4()),
            project_id: "proj-deliv".into(),
            project_name: "deliv-demo".into(),
            title: "Review feature".into(),
            prompt: "review".into(),
            status: "done".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "claude".into(),
            isolation_type: "shared".into(),
            workdir: coder.workdir.clone(),
            branch_name: coder.branch_name.clone(),
            base_branch: coder.base_branch.clone(),
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "LGTM".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("LGTM".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some("team-deliv-1".into()),
            member_name: "reviewer".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        fx.db.insert_task(&reviewer).unwrap();

        // Write feature file inside coder's worktree
        std::fs::write(Path::new(&coder.workdir).join("feature.txt"), "ship it\n").unwrap();

        // Run verification -> green receipt
        let receipt = fx.orch.run_task_verification(&coder.id).await.unwrap();
        assert!(receipt.passed);

        // Execute policy-driven atomic delivery
        let outcome = fx
            .orch
            .auto_deliver_task_by_policy(&coder.id)
            .await
            .unwrap();
        assert_eq!(outcome.action, DeliveryAction::MergeAndCleanup);
        assert!(outcome.merged);
        assert!(outcome.cleaned_up);
        assert!(outcome.archived);
        assert!(outcome.team_disbanded);
        assert!(outcome.downgraded_reason.is_none());
        assert_eq!(outcome.receipt_id.as_deref(), Some(receipt.id.as_str()));

        // Verify main repo received the merged file
        assert_eq!(
            std::fs::read_to_string(fx.repo_dir.join("feature.txt")).unwrap(),
            "ship it\n"
        );
        // Verify worktree directory was removed
        assert!(!Path::new(&coder.workdir).exists());
        // Verify feature branch was deleted
        let br_check = Command::new("git")
            .arg("-C")
            .arg(&fx.repo_dir)
            .args(["branch", "--list", coder.branch_name.as_deref().unwrap()])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&br_check.stdout).trim().is_empty());
        // Verify task is archived and team is disbanded
        assert_eq!(
            fx.db.get_task(&coder.id).unwrap().unwrap().status,
            "archived"
        );
        assert_eq!(
            fx.db.get_team("team-deliv-1").unwrap().unwrap().status,
            "disbanded"
        );
    }

    #[tokio::test]
    async fn test_delivery_refuses_missing_or_stale_receipt_and_downgrades_policy() {
        let mut fx = DeliveryFixture::new(None, DeliveryPolicy::LocalMergeAndCleanup);
        let task = fx.create_worktree_task("No verify cmd", None, "");
        std::fs::write(Path::new(&task.workdir).join("app.txt"), "changed\n").unwrap();

        // 1. Missing verify_command -> auto_deliver downgrades cleanly & worktree stays intact
        let downgraded = fx
            .orch
            .auto_deliver_task_by_policy(&task.id)
            .await
            .unwrap();
        assert!(!downgraded.merged);
        assert!(!downgraded.cleaned_up);
        assert!(downgraded.downgraded_reason.is_some());
        assert!(Path::new(&task.workdir).exists());

        // Explicit deliver_task(require_verification = true) returns Err
        assert!(fx
            .orch
            .deliver_task(&task.id, DeliveryAction::MergeAndCleanup, true)
            .await
            .is_err());

        // 2. Configure verify_command and verify, then mutate worktree -> stale receipt rejected!
        fx.db
            .update_project_autonomy_config(
                "proj-deliv",
                Some("echo ok"),
                DeliveryPolicy::LocalMergeAndCleanup,
                None,
            )
            .unwrap();
        let receipt = fx.orch.run_task_verification(&task.id).await.unwrap();
        assert!(receipt.passed);

        // Edit file after verification -> invalidates tree hash!
        std::fs::write(
            Path::new(&task.workdir).join("app.txt"),
            "tampered after verify\n",
        )
        .unwrap();

        let downgraded_stale = fx
            .orch
            .auto_deliver_task_by_policy(&task.id)
            .await
            .unwrap();
        assert!(!downgraded_stale.merged);
        assert!(downgraded_stale
            .downgraded_reason
            .as_deref()
            .unwrap()
            .contains("tree hash"));
        assert!(Path::new(&task.workdir).exists());

        // Explicit deliver_task(CreateReadyPr, true) also rejects stale receipt
        assert!(fx
            .orch
            .deliver_task(&task.id, DeliveryAction::CreateReadyPr, true)
            .await
            .is_err());

        // 3. KeepWorktreeForReview policy is a clean no-op with downgraded_reason = None
        fx.db
            .update_project_autonomy_config(
                "proj-deliv",
                Some("echo ok"),
                DeliveryPolicy::KeepWorktreeForReview,
                None,
            )
            .unwrap();
        let noop = fx
            .orch
            .auto_deliver_task_by_policy(&task.id)
            .await
            .unwrap();
        assert!(!noop.merged);
        assert!(noop.downgraded_reason.is_none());
    }

    #[tokio::test]
    async fn test_delivery_merge_conflict_aborts_cleanly_and_preserves_worktree() {
        let mut fx = DeliveryFixture::new(Some("echo ok"), DeliveryPolicy::LocalMergeAndCleanup);
        let task = fx.create_worktree_task("Conflicting edit", None, "");

        // Mutate app.txt in worktree
        std::fs::write(Path::new(&task.workdir).join("app.txt"), "worktree version\n").unwrap();
        let receipt = fx.orch.run_task_verification(&task.id).await.unwrap();
        assert!(receipt.passed);

        // Also commit a conflicting edit on main branch
        std::fs::write(fx.repo_dir.join("app.txt"), "main branch version\n").unwrap();
        let repo_str = fx.repo_dir.to_string_lossy().to_string();
        for args in [&["add", "-A"][..], &["commit", "-m", "main conflict"][..]] {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }

        // Delivery must fail with conflict, abort merge cleanly, and preserve worktree!
        let err = fx
            .orch
            .deliver_task(&task.id, DeliveryAction::MergeAndCleanup, true)
            .await
            .unwrap_err();
        assert!(err.contains("冲突") || err.contains("合并"));
        // Main repo remains completely clean with main's version
        assert!(!git::is_dirty(&repo_str));
        assert_eq!(
            std::fs::read_to_string(fx.repo_dir.join("app.txt")).unwrap(),
            "main branch version\n"
        );
        // Worktree directory and its code are completely preserved (zero data loss)
        assert!(Path::new(&task.workdir).exists());
        assert_eq!(
            std::fs::read_to_string(Path::new(&task.workdir).join("app.txt")).unwrap(),
            "worktree version\n"
        );
        assert_ne!(
            fx.db.get_task(&task.id).unwrap().unwrap().status,
            "archived"
        );
    }

    #[tokio::test]
    async fn test_delivery_preserves_team_while_sibling_has_unmerged_worktree() {
        let mut fx = DeliveryFixture::new(Some("echo ok"), DeliveryPolicy::LocalMergeAndCleanup);
        let now = Utc::now().timestamp_millis();
        fx.db
            .insert_team(&Team {
                id: "team-deliv-2".into(),
                title: "双成员并行小队".into(),
                goal: "分别合入两个独立特性".into(),
                status: "completed".into(),
                max_handoff_rounds: 6,
                handoff_rounds_used: 0,
                created_at: now,
                updated_at: now,
            })
            .unwrap();

        let coder_a = fx.create_worktree_task("Feature A", Some("team-deliv-2"), "coder-a");
        let coder_b = fx.create_worktree_task("Feature B", Some("team-deliv-2"), "coder-b");

        std::fs::write(Path::new(&coder_a.workdir).join("a.txt"), "feature a\n").unwrap();
        std::fs::write(Path::new(&coder_b.workdir).join("b.txt"), "feature b\n").unwrap();

        assert!(fx.orch.run_task_verification(&coder_a.id).await.unwrap().passed);
        assert!(fx.orch.run_task_verification(&coder_b.id).await.unwrap().passed);

        // Delivering coder_a MUST NOT disband team because coder_b still has an unmerged worktree
        let out_a = fx
            .orch
            .auto_deliver_task_by_policy(&coder_a.id)
            .await
            .unwrap();
        assert!(out_a.merged && out_a.cleaned_up && out_a.archived);
        assert!(!out_a.team_disbanded);
        assert_ne!(
            fx.db.get_team("team-deliv-2").unwrap().unwrap().status,
            "disbanded"
        );
        assert!(Path::new(&coder_b.workdir).exists());

        // Delivering coder_b now leaves zero unmerged worktrees -> team auto-disbands!
        let out_b = fx
            .orch
            .auto_deliver_task_by_policy(&coder_b.id)
            .await
            .unwrap();
        assert!(out_b.merged && out_b.cleaned_up && out_b.archived);
        assert!(out_b.team_disbanded);
        assert_eq!(
            fx.db.get_team("team-deliv-2").unwrap().unwrap().status,
            "disbanded"
        );
        assert_eq!(
            std::fs::read_to_string(fx.repo_dir.join("a.txt")).unwrap(),
            "feature a\n"
        );
        assert_eq!(
            std::fs::read_to_string(fx.repo_dir.join("b.txt")).unwrap(),
            "feature b\n"
        );
    }
}
