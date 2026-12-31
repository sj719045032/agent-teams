//! Atomic task delivery (`DeliveryService`) enforcing the Verification Invariant:
//! - Refuses auto-merge or Ready PR when `verify_command` is missing or the latest
//!   `VerificationReceipt` is absent, failed, or stale (working-tree hash mismatch).
//! - Executes atomic `MergeAndCleanup` (merge -> cleanup worktree & branch -> archive ->
//!   safe team disband if no other unmerged team worktrees remain), preserving worktree with
//!   zero data loss on merge conflict or dirty main repo.

use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::models::{
    CreatePrResult, DeliveryAction, DeliveryOutcome, DeliveryPolicy, MergeResult, Project,
    TaskStatus, VerificationReceipt,
};
use std::sync::Arc;
use std::time::Instant;

/// Thin runtime operations injected into [`DeliveryService`] for git worktree, PR,
/// verification gate, archive, and team-disband side effects.
pub trait DeliveryRuntime: Send + Sync {
    fn enforce_verification_gate(
        &self,
        task_id: &str,
        project: &Project,
    ) -> Result<VerificationReceipt, String>;

    fn check_verification_freshness(
        &self,
        task_id: &str,
    ) -> Result<(bool, Option<VerificationReceipt>, Option<String>), String>;

    fn merge_task_worktree(&self, task_id: &str) -> anyhow::Result<MergeResult>;

    fn cleanup_task_worktree(&self, task_id: &str, delete_branch: bool) -> anyhow::Result<String>;

    fn archive_task(&self, task_id: &str) -> anyhow::Result<()>;

    fn disband_team(&self, team_id: &str) -> anyhow::Result<()>;

    fn create_task_pr(&self, task_id: &str, draft: bool) -> anyhow::Result<CreatePrResult>;
}

pub struct DeliveryService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
}

impl DeliveryService {
    pub fn new(db: Arc<Database>, host: Arc<dyn HostBridge>) -> Self {
        Self { db, host }
    }

    fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            emit_serialized(self.host.as_ref(), "tasks-updated", &tasks);
        }
    }

    /// Executes an atomic delivery action (`MergeAndCleanup`, `CreateDraftPr`, or `CreateReadyPr`)
    /// for `task_id`.
    ///
    /// Security invariant (`AGENTS.md §1.10`):
    /// - `MergeAndCleanup` and `CreateReadyPr` ALWAYS enforce the Verification Invariant
    ///   (a fresh, passing `VerificationReceipt` bound to the current worktree tree hash),
    ///   even if `require_verification` is `false`.
    /// - `CreateDraftPr` enforces verification whenever `require_verification` is `true`.
    pub async fn deliver_task(
        &self,
        runtime: &dyn DeliveryRuntime,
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

        let must_verify = require_verification
            || matches!(
                action,
                DeliveryAction::MergeAndCleanup | DeliveryAction::CreateReadyPr
            );

        logging::info_fields(
            "delivery",
            "deliver_start",
            &[
                ("task_id", task_id),
                ("project_id", &project.id),
                ("action", action.as_str()),
                ("must_verify", if must_verify { "true" } else { "false" }),
            ],
        );

        let receipt_id = if must_verify {
            match runtime.enforce_verification_gate(task_id, &project) {
                Ok(receipt) => Some(receipt.id),
                Err(reason) => {
                    logging::warn_fields(
                        "delivery",
                        "deliver_gate_rejected",
                        &[
                            ("task_id", task_id),
                            ("project_id", &project.id),
                            ("action", action.as_str()),
                            ("reason", &reason),
                        ],
                    );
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
            runtime
                .check_verification_freshness(task_id)
                .ok()
                .and_then(|(fresh, r, _)| if fresh { r.map(|x| x.id) } else { None })
        };

        match action {
            DeliveryAction::MergeAndCleanup => {
                self.deliver_merge_and_cleanup(runtime, task_id, task.team_id.as_deref(), receipt_id)
            }
            DeliveryAction::CreateDraftPr | DeliveryAction::CreateReadyPr => {
                self.deliver_pull_request(runtime, task_id, action, receipt_id)
            }
        }
    }

    fn deliver_merge_and_cleanup(
        &self,
        runtime: &dyn DeliveryRuntime,
        task_id: &str,
        team_id: Option<&str>,
        receipt_id: Option<String>,
    ) -> Result<DeliveryOutcome, String> {
        let started = Instant::now();
        let action = DeliveryAction::MergeAndCleanup;
        let merge_res = runtime.merge_task_worktree(task_id).map_err(|e| {
            let msg = e.to_string();
            let dur_str = started.elapsed().as_millis().to_string();
            logging::warn_fields(
                "delivery",
                "merge_failed",
                &[
                    ("task_id", task_id),
                    ("action", action.as_str()),
                    ("duration_ms", &dur_str),
                    ("reason", &msg),
                ],
            );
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
            let dur_str = started.elapsed().as_millis().to_string();
            let conflicts_str = merge_res.conflicted_files.len().to_string();
            logging::warn_fields(
                "delivery",
                "merge_failed",
                &[
                    ("task_id", task_id),
                    ("action", action.as_str()),
                    ("conflicts", &conflicts_str),
                    ("duration_ms", &dur_str),
                    ("reason", &detail),
                ],
            );
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "delivery",
                None,
                Some("delivery_blocked"),
                &format!("自动合并未完成（已保留 Worktree 现场）：{}", detail),
            ) {
                emit_serialized(self.host.as_ref(), "task-event", &ev);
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
        // For `main_branch` tasks, `merge_task_worktree` already switched back to baseline,
        // deleted the merged feature branch, and released occupancy (`ISOLATION_WORKTREE_CLEANED`).
        let already_released = self
            .db
            .get_task(task_id)
            .ok()
            .flatten()
            .is_some_and(|t| t.is_workspace_cleaned());
        let cleanup_msg = if already_released {
            "主目录已切回基线分支并释放占用。".to_string()
        } else {
            runtime.cleanup_task_worktree(task_id, true).map_err(|e| {
                let msg = format!("合并已成功，但清理工作空间失败: {}", e);
                let dur_str = started.elapsed().as_millis().to_string();
                logging::error_fields(
                    "delivery",
                    "cleanup_failed",
                    &[
                        ("task_id", task_id),
                        ("action", action.as_str()),
                        ("duration_ms", &dur_str),
                        ("reason", &msg),
                    ],
                );
                let _ = self.db.record_audit_log(
                    Some(task_id),
                    "task_delivery",
                    action.as_str(),
                    "cleanup_failed",
                    &msg,
                );
                msg
            })?
        };

        // Ensure task is archived even if cleanup left an earlier status.
        let archived = match self
            .db
            .get_task(task_id)
            .ok()
            .flatten()
            .and_then(|t| t.status_enum())
        {
            Some(TaskStatus::Archived) => true,
            _ => runtime.archive_task(task_id).is_ok(),
        };

        // If task belongs to a team, auto-disband the team ONLY when no other member
        // is still non-terminal / stopped / error or holds pending deliverables
        // (unmerged worktree, open PR, or unarchived direct workspace changes).
        let mut team_disbanded = false;
        if let Some(team_id) = team_id {
            let should_disband = match (
                self.db.get_team(team_id).ok().flatten(),
                self.db.list_tasks_for_team(team_id).ok(),
            ) {
                (Some(team), Some(members)) if !team.is_disbanded() => !members
                    .iter()
                    .any(|m| other_team_member_blocks_auto_disband(&self.db, m, task_id)),
                _ => false,
            };

            if should_disband && runtime.disband_team(team_id).is_ok() {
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
            emit_serialized(self.host.as_ref(), "task-event", &ev);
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
        let dur_str = started.elapsed().as_millis().to_string();
        logging::info_fields(
            "delivery",
            "merge_and_cleanup_completed",
            &[
                ("task_id", task_id),
                ("archived", if archived { "true" } else { "false" }),
                (
                    "team_disbanded",
                    if team_disbanded { "true" } else { "false" },
                ),
                ("receipt_id", receipt_id.as_deref().unwrap_or("")),
                ("duration_ms", &dur_str),
            ],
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

    fn deliver_pull_request(
        &self,
        runtime: &dyn DeliveryRuntime,
        task_id: &str,
        action: DeliveryAction,
        receipt_id: Option<String>,
    ) -> Result<DeliveryOutcome, String> {
        let started = Instant::now();
        let draft = matches!(action, DeliveryAction::CreateDraftPr);
        let pr_res = runtime.create_task_pr(task_id, draft).map_err(|e| {
            let msg = e.to_string();
            let dur_str = started.elapsed().as_millis().to_string();
            logging::warn_fields(
                "delivery",
                "pr_create_failed",
                &[
                    ("task_id", task_id),
                    ("action", action.as_str()),
                    ("draft", if draft { "true" } else { "false" }),
                    ("duration_ms", &dur_str),
                    ("reason", &msg),
                ],
            );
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
        if !pr_res.used_fallback_url {
            if let Some(ref url) = pr_url {
                if url.starts_with("https://") || url.starts_with("http://") {
                    let _ = self.db.update_task_pr_url(task_id, Some(url));
                }
            }
        }

        let label = if draft { "Draft PR" } else { "Ready PR" };
        let (event_text, audit_outcome) = if pr_res.used_fallback_url {
            (
                format!(
                    "已推送分支并生成 {} 创建链接：{}",
                    label,
                    pr_url.as_deref().unwrap_or(&pr_res.message)
                ),
                "generated_pr_fallback_url",
            )
        } else if !pr_res.created {
            (
                format!(
                    "已推送更新并复用已有 PR：{}",
                    pr_url.as_deref().unwrap_or(&pr_res.message)
                ),
                "reused_existing_pr",
            )
        } else {
            (
                format!(
                    "已创建 {}：{}",
                    label,
                    pr_url.as_deref().unwrap_or(&pr_res.message)
                ),
                if draft {
                    "created_draft_pr"
                } else {
                    "created_ready_pr"
                },
            )
        };
        if let Ok(ev) = self.db.append_task_event(
            task_id,
            "delivery",
            None,
            Some("delivery_pr"),
            &event_text,
        ) {
            emit_serialized(self.host.as_ref(), "task-event", &ev);
        }
        let _ = self.db.record_audit_log(
            Some(task_id),
            "task_delivery",
            action.as_str(),
            audit_outcome,
            &format!("receipt={:?} pr_url={:?}", receipt_id, pr_url),
        );
        let dur_str = started.elapsed().as_millis().to_string();
        logging::info_fields(
            "delivery",
            "pr_created",
            &[
                ("task_id", task_id),
                ("action", action.as_str()),
                ("draft", if draft { "true" } else { "false" }),
                ("receipt_id", receipt_id.as_deref().unwrap_or("")),
                ("duration_ms", &dur_str),
            ],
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

    /// Evaluates the project's configured `DeliveryPolicy` and executes automated delivery
    /// safely, downgrading cleanly to `KeepWorktreeForReview` (with `downgraded_reason` and
    /// zero worktree loss) whenever the Verification Invariant is not satisfied.
    pub async fn auto_deliver_task_by_policy(
        &self,
        runtime: &dyn DeliveryRuntime,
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
            logging::warn_fields(
                "delivery",
                "auto_deliver_downgraded",
                &[
                    ("task_id", task_id),
                    ("project_id", &project.id),
                    ("policy", project.delivery_policy.as_str()),
                    ("action", action.as_str()),
                    ("reason", &reason),
                ],
            );
            if let Ok(ev) = self.db.append_task_event(
                task_id,
                "delivery",
                None,
                Some("delivery_downgraded"),
                &format!("自动交付已安全降级为保留 Worktree 等待验收：{}", reason),
            ) {
                emit_serialized(self.host.as_ref(), "task-event", &ev);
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
                logging::debug_fields(
                    "delivery",
                    "auto_deliver_noop",
                    &[
                        ("task_id", task_id),
                        ("project_id", &project.id),
                        ("policy", project.delivery_policy.as_str()),
                    ],
                );
                let receipt_id = runtime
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
                    if let Err(reason) = runtime.enforce_verification_gate(task_id, &project) {
                        return Ok(downgrade(DeliveryAction::CreateDraftPr, reason));
                    }
                }
                self.deliver_task(runtime, task_id, DeliveryAction::CreateDraftPr, false)
                    .await
            }
            DeliveryPolicy::CreateReadyPr => {
                if let Err(reason) = runtime.enforce_verification_gate(task_id, &project) {
                    return Ok(downgrade(DeliveryAction::CreateReadyPr, reason));
                }
                self.deliver_task(runtime, task_id, DeliveryAction::CreateReadyPr, true)
                    .await
            }
            DeliveryPolicy::LocalMergeAndCleanup => {
                let receipt = match runtime.enforce_verification_gate(task_id, &project) {
                    Ok(r) => r,
                    Err(reason) => {
                        return Ok(downgrade(DeliveryAction::MergeAndCleanup, reason));
                    }
                };
                if !task.owns_feature_branch_workspace() {
                    let mut outcome = downgrade(
                        DeliveryAction::MergeAndCleanup,
                        "该任务未绑定独立特性分支，无需执行分支合并（已通过验证门禁，请人工确认）。"
                            .to_string(),
                    );
                    outcome.receipt_id = Some(receipt.id);
                    return Ok(outcome);
                }
                self.deliver_task(runtime, task_id, DeliveryAction::MergeAndCleanup, true)
                    .await
            }
        }
    }
}

/// Returns `true` when another member in the same team prevents auto-disbanding the team
/// after `delivered_task_id` has been merged and cleaned up.
fn other_team_member_blocks_auto_disband(
    db: &Database,
    member: &crate::models::Task,
    delivered_task_id: &str,
) -> bool {
    if member.id == delivered_task_id {
        return false;
    }
    if member.is_non_terminal()
        || member
            .status_enum()
            .is_some_and(TaskStatus::is_stopped_or_error)
    {
        return true;
    }
    if member.has_status(TaskStatus::Archived) {
        return false;
    }
    if member.owns_feature_branch_workspace()
        && !git::is_workspace_safe_to_clean_local(
            &member.isolation_type,
            &member.workdir,
            member.branch_name.as_deref(),
            member.base_branch.as_deref(),
            member.merged_pr_head_sha.as_deref(),
        )
    {
        return true;
    }
    if member
        .pr_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|u| !u.is_empty())
        && member.isolation_type != crate::models::ISOLATION_WORKTREE_CLEANED
    {
        return true;
    }
    if member.isolation_type == crate::models::ISOLATION_DIRECT && member.tracks_code_diff() {
        if let Ok(Some(baseline)) = db.get_task_workspace_baseline(&member.id) {
            if let Some(changed) =
                git::workspace_changed_since_baseline(std::path::Path::new(&member.workdir), &baseline)
            {
                return changed;
            }
        }
        return member.diff_files_count > 0
            || member.diff_additions > 0
            || member.diff_deletions > 0
            || db.is_task_workspace_mutated(&member.id).unwrap_or(false);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::git;
    use crate::host::HostBridge;
    use crate::models::{DeliveryPolicy, Project, Task, Team};
    use crate::orchestrator::Orchestrator;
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
            let wt = git::prepare_workdir_in_root(
                &repo_str,
                &self.project_name,
                &task_id,
                title,
                "worktree",
                0,
                None,
                self.db.worktrees_root(),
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
                merged_pr_head_sha: None,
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
                access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                mounted_task_ids: vec![],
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
            let _ = std::fs::remove_dir_all(self.db.worktrees_root());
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
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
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

    #[tokio::test]
    async fn test_delivery_service_standalone_enforces_verification_invariant_with_mock_runtime() {
        struct MockRuntime {
            gate_result: Result<VerificationReceipt, String>,
            merge_called: std::sync::atomic::AtomicBool,
            pr_called: std::sync::atomic::AtomicBool,
        }

        impl DeliveryRuntime for MockRuntime {
            fn enforce_verification_gate(
                &self,
                _task_id: &str,
                _project: &Project,
            ) -> Result<VerificationReceipt, String> {
                self.gate_result.clone()
            }

            fn check_verification_freshness(
                &self,
                _task_id: &str,
            ) -> Result<(bool, Option<VerificationReceipt>, Option<String>), String> {
                Ok((false, None, None))
            }

            fn merge_task_worktree(&self, _task_id: &str) -> anyhow::Result<MergeResult> {
                self.merge_called
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(MergeResult {
                    success: true,
                    has_conflicts: false,
                    conflicted_files: vec![],
                    message: "merged".into(),
                })
            }

            fn cleanup_task_worktree(
                &self,
                _task_id: &str,
                _delete_branch: bool,
            ) -> anyhow::Result<String> {
                Ok("cleaned".into())
            }

            fn archive_task(&self, _task_id: &str) -> anyhow::Result<()> {
                Ok(())
            }

            fn disband_team(&self, _team_id: &str) -> anyhow::Result<()> {
                Ok(())
            }

            fn create_task_pr(
                &self,
                _task_id: &str,
                _draft: bool,
            ) -> anyhow::Result<CreatePrResult> {
                self.pr_called
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(CreatePrResult {
                    pr_url: "https://github.com/org/repo/pull/42".into(),
                    branch_name: "feat/mock".into(),
                    base_branch: "main".into(),
                    created: true,
                    used_fallback_url: false,
                    message: "created".into(),
                })
            }
        }

        let db_path = std::env::temp_dir().join(format!(
            "baton-delivery-standalone-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-mock".into(),
            name: "mock-repo".into(),
            path: std::env::temp_dir().to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("cargo test".into()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-mock".into(),
            project_id: "proj-mock".into(),
            project_name: "mock-repo".into(),
            title: "Mock delivery".into(),
            prompt: "deliver".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            branch_name: Some("feat/mock".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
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
        })
        .unwrap();

        let svc = DeliveryService::new(Arc::clone(&db), Arc::new(NoopHost));
        let failing_rt = MockRuntime {
            gate_result: Err("missing verification receipt".into()),
            merge_called: std::sync::atomic::AtomicBool::new(false),
            pr_called: std::sync::atomic::AtomicBool::new(false),
        };

        // Even with require_verification=false, MergeAndCleanup and CreateReadyPr MUST enforce gate
        assert!(svc
            .deliver_task(&failing_rt, "task-mock", DeliveryAction::MergeAndCleanup, false)
            .await
            .is_err());
        assert!(svc
            .deliver_task(&failing_rt, "task-mock", DeliveryAction::CreateReadyPr, false)
            .await
            .is_err());
        assert!(!failing_rt.merge_called.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!failing_rt.pr_called.load(std::sync::atomic::Ordering::SeqCst));

        // Passing receipt unlocks MergeAndCleanup
        let passing_rt = MockRuntime {
            gate_result: Ok(VerificationReceipt {
                id: "rcpt-1".into(),
                task_id: "task-mock".into(),
                workdir: std::env::temp_dir().to_string_lossy().to_string(),
                head_commit_sha: "a".repeat(40),
                command: "cargo test".into(),
                worktree_tree_hash: "0".repeat(40),
                passed: true,
                exit_code: 0,
                duration_ms: 100,
                output_tail: "ok".into(),
                created_at: now,
            }),
            merge_called: std::sync::atomic::AtomicBool::new(false),
            pr_called: std::sync::atomic::AtomicBool::new(false),
        };
        let outcome = svc
            .deliver_task(&passing_rt, "task-mock", DeliveryAction::MergeAndCleanup, true)
            .await
            .expect("passing verification should allow delivery");
        assert!(outcome.merged);
        assert_eq!(outcome.receipt_id.as_deref(), Some("rcpt-1"));
        assert!(passing_rt.merge_called.load(std::sync::atomic::Ordering::SeqCst));

        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_other_team_member_blocks_auto_disband_checks_direct_baseline_changes() {
        let mut fx = DeliveryFixture::new(Some("echo ok"), DeliveryPolicy::LocalMergeAndCleanup);
        let now = Utc::now().timestamp_millis();
        fx.db
            .insert_team(&Team {
                id: "team-direct-bl".into(),
                title: "Mixed worktree+direct team".into(),
                goal: "Check baseline parity".into(),
                status: "completed".into(),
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

        let coder_wt = fx.create_worktree_task("WT feature", Some("team-direct-bl"), "coder-wt");
        std::fs::write(Path::new(&coder_wt.workdir).join("wt.txt"), "ok\n").unwrap();

        // Sibling `direct` member has cached diff = 0, yet its recorded baseline differs from current repo!
        let direct_repo = std::env::temp_dir().join(format!("baton-dir-sib-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&direct_repo).unwrap();
        let direct_str = direct_repo.to_string_lossy().to_string();
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.email", "test@local"][..],
            &["config", "user.name", "Test"][..],
        ] {
            let out = Command::new("git")
                .arg("-C")
                .arg(&direct_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        std::fs::write(direct_repo.join("base.txt"), "v1\n").unwrap();
        for args in [&["add", "-A"][..], &["commit", "-m", "init"][..]] {
            let out = Command::new("git")
                .arg("-C")
                .arg(&direct_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        let baseline = git::snapshot_workspace_baseline(&direct_repo).unwrap();
        // Mutate direct repo after baseline while keeping DB cached diff counters at 0!
        std::fs::write(direct_repo.join("direct_change.txt"), "new\n").unwrap();

        let direct_member = Task {
            id: "m-direct-sib".into(),
            project_id: "proj-deliv".into(),
            project_name: fx.project_name.clone(),
            title: "Direct sibling".into(),
            prompt: "edit".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: crate::models::ISOLATION_DIRECT.into(),
            workdir: direct_str,
            branch_name: Some("main".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("edited".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some("team-direct-bl".into()),
            member_name: "coder-direct".into(),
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
        fx.db.insert_task(&direct_member).unwrap();
        fx.db
            .set_task_workspace_baseline_if_absent(&direct_member.id, &baseline)
            .unwrap();

        assert!(fx.orch.run_task_verification(&coder_wt.id).await.unwrap().passed);
        let outcome = fx
            .orch
            .auto_deliver_task_by_policy(&coder_wt.id)
            .await
            .unwrap();
        assert!(outcome.merged);
        assert!(
            !outcome.team_disbanded,
            "team must NOT auto-disband while a sibling direct member has baseline-detected changes"
        );
        assert_eq!(
            fx.db.get_team("team-direct-bl").unwrap().unwrap().status,
            "completed"
        );

        let _ = std::fs::remove_dir_all(&direct_repo);
    }

    #[tokio::test]
    async fn test_deliver_pull_request_preserves_existing_pr_and_skips_persisting_fallback_url() {
        struct PrMockRuntime {
            result: CreatePrResult,
        }

        impl DeliveryRuntime for PrMockRuntime {
            fn enforce_verification_gate(
                &self,
                _task_id: &str,
                _project: &Project,
            ) -> Result<VerificationReceipt, String> {
                Err("unused".into())
            }
            fn check_verification_freshness(
                &self,
                _task_id: &str,
            ) -> Result<(bool, Option<VerificationReceipt>, Option<String>), String> {
                Ok((false, None, None))
            }
            fn merge_task_worktree(&self, _task_id: &str) -> anyhow::Result<MergeResult> {
                unreachable!()
            }
            fn cleanup_task_worktree(
                &self,
                _task_id: &str,
                _delete_branch: bool,
            ) -> anyhow::Result<String> {
                unreachable!()
            }
            fn archive_task(&self, _task_id: &str) -> anyhow::Result<()> {
                unreachable!()
            }
            fn disband_team(&self, _team_id: &str) -> anyhow::Result<()> {
                unreachable!()
            }
            fn create_task_pr(
                &self,
                _task_id: &str,
                _draft: bool,
            ) -> anyhow::Result<CreatePrResult> {
                Ok(self.result.clone())
            }
        }

        let db_path = std::env::temp_dir().join(format!(
            "baton-delivery-pr-fallback-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-pr".into(),
            name: "pr-repo".into(),
            path: std::env::temp_dir().to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::CreateDraftPr,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.insert_task(&Task {
            id: "task-pr".into(),
            project_id: "proj-pr".into(),
            project_name: "pr-repo".into(),
            title: "Draft PR test".into(),
            prompt: "test".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            branch_name: Some("feat/pr-test".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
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
        })
        .unwrap();

        let svc = DeliveryService::new(Arc::clone(&db), Arc::new(NoopHost));

        // 1. Fallback compare URL must NOT be persisted into tasks.pr_url
        let fallback_rt = PrMockRuntime {
            result: CreatePrResult {
                pr_url: "https://github.com/org/repo/compare/main...feat/pr-test?expand=1".into(),
                branch_name: "feat/pr-test".into(),
                base_branch: "main".into(),
                created: false,
                used_fallback_url: true,
                message: "fallback".into(),
            },
        };
        let out_fallback = svc
            .deliver_task(&fallback_rt, "task-pr", DeliveryAction::CreateDraftPr, false)
            .await
            .unwrap();
        assert!(out_fallback.pr_url.is_some());
        assert_eq!(db.get_task("task-pr").unwrap().unwrap().pr_url, None);
        let fallback_events = db.list_task_events("task-pr", 10).unwrap();
        assert!(fallback_events
            .iter()
            .any(|e| e.content.contains("生成 Draft PR 创建链接") && !e.content.contains("已创建")));

        // 2. Reused existing PR (created=false, used_fallback_url=false) persists URL and records reuse event
        let reuse_rt = PrMockRuntime {
            result: CreatePrResult {
                pr_url: "https://github.com/org/repo/pull/88".into(),
                branch_name: "feat/pr-test".into(),
                base_branch: "main".into(),
                created: false,
                used_fallback_url: false,
                message: "分支 feat/pr-test 已推送更新，复用已存在的 PR。".into(),
            },
        };
        let out_reuse = svc
            .deliver_task(&reuse_rt, "task-pr", DeliveryAction::CreateDraftPr, false)
            .await
            .unwrap();
        assert_eq!(
            out_reuse.pr_url.as_deref(),
            Some("https://github.com/org/repo/pull/88")
        );
        assert_eq!(
            db.get_task("task-pr").unwrap().unwrap().pr_url.as_deref(),
            Some("https://github.com/org/repo/pull/88")
        );
        let events = db.list_task_events("task-pr", 10).unwrap();
        assert!(events
            .iter()
            .any(|e| e.content.contains("复用已有 PR") && e.content.contains("/pull/88")));

        let _ = std::fs::remove_file(&db_path);
    }
}
