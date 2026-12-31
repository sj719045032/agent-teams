//! Task CRUD, status CAS transitions, workspace updates, and verification counters on `Database`.

use super::Database;
use crate::models::{Task, WorkspaceAccessMode};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};

impl Database {
    pub(super) fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
        let access_mode_raw: String = row.get(33).unwrap_or_default();
        let mounted_raw: String = row.get(34).unwrap_or_else(|_| "[]".to_string());
        let mounted_task_ids: Vec<String> = serde_json::from_str(&mounted_raw).unwrap_or_default();
        Ok(Task {
            id: row.get(0)?,
            project_id: row.get(1)?,
            project_name: row.get(2)?,
            title: row.get(3)?,
            prompt: row.get(4)?,
            status: row.get(5)?,
            mode: row.get(6)?,
            model: row.get(7)?,
            provider: row.get(8)?,
            isolation_type: row.get(9)?,
            workdir: row.get(10)?,
            branch_name: row.get(11)?,
            base_branch: row.get(12)?,
            agy_conversation_id: row.get(13)?,
            latest_step_text: row.get(14)?,
            final_summary: row.get(15)?,
            error_message: row.get(16)?,
            waiting_reason: row.get(17)?,
            total_tokens: row.get(18)?,
            diff_files_count: row.get(19)?,
            diff_additions: row.get(20)?,
            diff_deletions: row.get(21)?,
            last_activity_at: row.get(22)?,
            created_at: row.get(23)?,
            updated_at: row.get(24)?,
            team_id: row.get(25).unwrap_or(None),
            member_name: row.get(26).unwrap_or_default(),
            pr_url: row.get(27).unwrap_or(None),
            merged_pr_head_sha: row.get(35).unwrap_or(None),
            latest_step_kind: row
                .get::<_, String>(28)
                .unwrap_or_else(|_| crate::models::default_step_kind()),
            verify_retries_used: row.get(29).unwrap_or(0),
            inherit_workdir_from: row.get(30).unwrap_or(None),
            workflow_run_id: row.get(31).unwrap_or(None),
            workflow_step_id: row.get(32).unwrap_or(None),
            access_mode: WorkspaceAccessMode::parse(&access_mode_raw),
            mounted_task_ids,
        })
    }

    pub fn insert_task(&self, t: &Task) -> Result<()> {
        let conn = self.lock_conn();
        let step_kind = if t.latest_step_kind.trim().is_empty() {
            crate::models::STEP_KIND_STEP
        } else {
            t.latest_step_kind.as_str()
        };
        let mounted_json =
            serde_json::to_string(&t.mounted_task_ids).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT INTO tasks (
                id, project_id, title, prompt, status, mode, model, provider, isolation_type,
                workdir, branch_name, base_branch, agy_conversation_id,
                latest_step_text, final_summary, error_message, waiting_reason,
                total_tokens, diff_files_count, diff_additions, diff_deletions,
                last_activity_at, created_at, updated_at, team_id, member_name, pr_url, latest_step_kind,
                verify_retries_used, inherit_workdir_from, workflow_run_id, workflow_step_id,
                access_mode, mounted_task_ids_json, merged_pr_head_sha
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25, ?26, ?27, ?28,
                ?29, ?30, ?31, ?32,
                ?33, ?34, ?35
            )",
            params![
                t.id,
                t.project_id,
                t.title,
                t.prompt,
                t.status,
                t.mode,
                t.model,
                t.provider,
                t.isolation_type,
                t.workdir,
                t.branch_name,
                t.base_branch,
                t.agy_conversation_id,
                t.latest_step_text,
                t.final_summary,
                t.error_message,
                t.waiting_reason,
                t.total_tokens,
                t.diff_files_count,
                t.diff_additions,
                t.diff_deletions,
                t.last_activity_at,
                t.created_at,
                t.updated_at,
                t.team_id,
                t.member_name,
                t.pr_url,
                step_kind,
                t.verify_retries_used,
                t.inherit_workdir_from,
                t.workflow_run_id,
                t.workflow_step_id,
                t.access_mode.as_str(),
                mounted_json,
                t.merged_pr_head_sha,
            ],
        )?;
        Ok(())
    }

    pub fn list_tasks(&self, include_archived: bool) -> Result<Vec<Task>> {
        let conn = self.lock_conn();
        let sql = if include_archived {
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id,
                    t.access_mode, t.mounted_task_ids_json, t.merged_pr_head_sha
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             ORDER BY t.updated_at DESC"
        } else {
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id,
                    t.access_mode, t.mounted_task_ids_json, t.merged_pr_head_sha
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.status != 'archived'
             ORDER BY t.updated_at DESC"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], Self::map_task_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn get_task(&self, id: &str) -> Result<Option<Task>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id,
                    t.access_mode, t.mounted_task_ids_json, t.merged_pr_head_sha
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.id = ?1",
        )?;
        Ok(stmt.query_row(params![id], Self::map_task_row).optional()?)
    }

    pub fn list_tasks_for_project(&self, project_id: &str) -> Result<Vec<Task>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id,
                    t.access_mode, t.mounted_task_ids_json, t.merged_pr_head_sha
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.project_id = ?1",
        )?;
        let rows = stmt.query_map(params![project_id], Self::map_task_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_tasks_for_team(&self, team_id: &str) -> Result<Vec<Task>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id,
                    t.access_mode, t.mounted_task_ids_json, t.merged_pr_head_sha
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE t.team_id = ?1
             ORDER BY t.created_at ASC",
        )?;
        let rows = stmt.query_map(params![team_id], Self::map_task_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn increment_task_verify_retries(&self, task_id: &str) -> Result<i64> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET verify_retries_used = verify_retries_used + 1, updated_at = ?1 WHERE id = ?2",
            params![now, task_id],
        )?;
        let used: i64 = conn.query_row(
            "SELECT verify_retries_used FROM tasks WHERE id = ?1",
            params![task_id],
            |r| r.get(0),
        )?;
        Ok(used)
    }

    pub fn decrement_task_verify_retries(&self, task_id: &str) -> Result<i64> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET verify_retries_used = MAX(verify_retries_used - 1, 0), updated_at = ?1 WHERE id = ?2",
            params![now, task_id],
        )?;
        let used: i64 = conn.query_row(
            "SELECT verify_retries_used FROM tasks WHERE id = ?1",
            params![task_id],
            |r| r.get(0),
        )?;
        Ok(used)
    }

    pub fn reset_task_verify_retries(&self, task_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET verify_retries_used = 0, updated_at = ?1 WHERE id = ?2",
            params![now, task_id],
        )?;
        Ok(())
    }

    pub fn update_task_workflow_link(
        &self,
        task_id: &str,
        workflow_run_id: Option<&str>,
        workflow_step_id: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET workflow_run_id = ?1, workflow_step_id = ?2, updated_at = ?3 WHERE id = ?4",
            params![workflow_run_id, workflow_step_id, now, task_id],
        )?;
        Ok(())
    }

    pub fn get_task_last_read_team_seq(&self, task_id: &str) -> Result<i64> {
        let conn = self.lock_conn();
        Ok(conn
            .query_row(
                "SELECT last_read_team_seq FROM tasks WHERE id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn update_task_last_read_team_seq(&self, task_id: &str, seq: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tasks SET last_read_team_seq = MAX(last_read_team_seq, ?1) WHERE id = ?2",
            params![seq, task_id],
        )?;
        Ok(())
    }

    /// Reads the persisted launch [`crate::git::WorkspaceBaseline`] for `task_id`, if recorded.
    pub fn get_task_workspace_baseline(
        &self,
        task_id: &str,
    ) -> Result<Option<crate::git::WorkspaceBaseline>> {
        let conn = self.lock_conn();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT baseline_head_sha, baseline_tree_hash FROM tasks WHERE id = ?1",
                params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((head_opt, tree_opt)) = row else {
            return Ok(None);
        };
        let tree = tree_opt.unwrap_or_default();
        if tree.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(crate::git::WorkspaceBaseline {
            head_commit_sha: head_opt.unwrap_or_default(),
            worktree_tree_hash: tree,
        }))
    }

    /// Atomically persists the launch [`crate::git::WorkspaceBaseline`] for `task_id` ONLY when
    /// no baseline has been recorded yet AND the task has not been marked `workspace_mutated`
    /// (preserving Fail-Closed invariants across retries, legacy tasks, and resumed runs).
    /// Returns `Ok(true)` if the baseline was written.
    pub fn set_task_workspace_baseline_if_absent(
        &self,
        task_id: &str,
        baseline: &crate::git::WorkspaceBaseline,
    ) -> Result<bool> {
        if baseline.worktree_tree_hash.trim().is_empty() {
            return Ok(false);
        }
        let conn = self.lock_conn();
        let affected = conn.execute(
            "UPDATE tasks
             SET baseline_head_sha = ?1, baseline_tree_hash = ?2
             WHERE id = ?3
               AND workspace_mutated = 0
               AND (baseline_tree_hash IS NULL OR TRIM(baseline_tree_hash) = '')",
            params![baseline.head_commit_sha, baseline.worktree_tree_hash, task_id],
        )?;
        Ok(affected > 0)
    }

    /// Returns whether this task has been observed to mutate its workspace relative to baseline.
    pub fn is_task_workspace_mutated(&self, task_id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let mutated: i64 = conn
            .query_row(
                "SELECT workspace_mutated FROM tasks WHERE id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(mutated != 0)
    }

    /// Records whether `task_id` has mutated its workspace relative to its launch baseline.
    pub fn mark_task_workspace_mutated(&self, task_id: &str, mutated: bool) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tasks SET workspace_mutated = ?1 WHERE id = ?2",
            params![if mutated { 1_i64 } else { 0_i64 }, task_id],
        )?;
        Ok(())
    }

    /// Clears the persisted workspace baseline and mutation flag (used when starting a clean
    /// follow-up on a previously read-only `Done` task or after recreating a cleaned worktree).
    pub fn reset_task_workspace_baseline(&self, task_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tasks
             SET baseline_head_sha = NULL, baseline_tree_hash = NULL, workspace_mutated = 0
             WHERE id = ?1",
            params![task_id],
        )?;
        Ok(())
    }

    pub fn count_running_tasks_for_project(&self, project_id: &str) -> Result<i64> {
        let conn = self.lock_conn();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM tasks WHERE project_id = ?1 AND status IN ('running', 'queued', 'waiting_input')",
            params![project_id],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    pub fn update_task_title(&self, id: &str, title: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_mode(&self, id: &str, mode: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET mode = ?1, updated_at = ?2 WHERE id = ?3",
            params![mode, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_model(&self, id: &str, model: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET model = ?1, updated_at = ?2 WHERE id = ?3",
            params![model, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_provider(
        &self,
        id: &str,
        provider: &str,
        clear_session: bool,
        clear_model: bool,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        match (clear_session, clear_model) {
            (true, true) => {
                conn.execute(
                    "UPDATE tasks SET provider = ?1, agy_conversation_id = NULL, model = '', updated_at = ?2 WHERE id = ?3",
                    params![provider, now, id],
                )?;
            }
            (true, false) => {
                conn.execute(
                    "UPDATE tasks SET provider = ?1, agy_conversation_id = NULL, updated_at = ?2 WHERE id = ?3",
                    params![provider, now, id],
                )?;
            }
            (false, true) => {
                conn.execute(
                    "UPDATE tasks SET provider = ?1, model = '', updated_at = ?2 WHERE id = ?3",
                    params![provider, now, id],
                )?;
            }
            (false, false) => {
                conn.execute(
                    "UPDATE tasks SET provider = ?1, updated_at = ?2 WHERE id = ?3",
                    params![provider, now, id],
                )?;
            }
        }
        Ok(())
    }

    pub fn update_task_conversation_id(&self, id: &str, conv_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET agy_conversation_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![conv_id, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_progress(
        &self,
        id: &str,
        latest_step_text: &str,
        latest_step_kind: &str,
        total_tokens: Option<i64>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let kind = if latest_step_kind.trim().is_empty() {
            crate::models::STEP_KIND_STEP
        } else {
            latest_step_kind
        };
        if let Some(tok) = total_tokens {
            conn.execute(
                "UPDATE tasks SET latest_step_text = ?1, latest_step_kind = ?2, total_tokens = ?3, last_activity_at = ?4, updated_at = ?4 WHERE id = ?5",
                params![latest_step_text, kind, tok, now, id],
            )?;
        } else {
            conn.execute(
                "UPDATE tasks SET latest_step_text = ?1, latest_step_kind = ?2, last_activity_at = ?3, updated_at = ?3 WHERE id = ?4",
                params![latest_step_text, kind, now, id],
            )?;
        }
        Ok(())
    }

    /// Conditionally updates a task's status ONLY if its current status is in `expected_statuses`.
    /// Returns `Ok(true)` when a row matched and was updated, or `Ok(false)` when the task does
    /// not exist or its status has already transitioned elsewhere (preventing stale overwrites).
    #[allow(clippy::too_many_arguments)]
    pub fn update_task_status_if(
        &self,
        id: &str,
        expected_statuses: &[&str],
        status: &str,
        latest_step_text: Option<&str>,
        final_summary: Option<&str>,
        error_message: Option<&str>,
        waiting_reason: Option<&str>,
    ) -> Result<bool> {
        if expected_statuses.is_empty() {
            return Ok(false);
        }
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let placeholders = (0..expected_statuses.len())
            .map(|i| format!("?{}", i + 8))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "UPDATE tasks SET
                status = ?1,
                latest_step_text = COALESCE(?2, latest_step_text),
                latest_step_kind = CASE WHEN ?2 IS NOT NULL THEN 'step' ELSE latest_step_kind END,
                final_summary = COALESCE(?3, final_summary),
                error_message = ?4,
                waiting_reason = ?5,
                last_activity_at = ?6,
                updated_at = ?6
             WHERE id = ?7 AND status IN ({})",
            placeholders
        );
        let opt_text = |o: Option<&str>| -> rusqlite::types::Value {
            match o {
                Some(s) => rusqlite::types::Value::Text(s.to_string()),
                None => rusqlite::types::Value::Null,
            }
        };
        let mut param_values: Vec<rusqlite::types::Value> =
            Vec::with_capacity(7 + expected_statuses.len());
        param_values.push(rusqlite::types::Value::Text(status.to_string()));
        param_values.push(opt_text(latest_step_text));
        param_values.push(opt_text(final_summary));
        param_values.push(opt_text(error_message));
        param_values.push(opt_text(waiting_reason));
        param_values.push(rusqlite::types::Value::Integer(now));
        param_values.push(rusqlite::types::Value::Text(id.to_string()));
        for expected in expected_statuses {
            param_values.push(rusqlite::types::Value::Text((*expected).to_string()));
        }
        let affected = conn.execute(&sql, rusqlite::params_from_iter(param_values))?;
        Ok(affected > 0)
    }

    pub fn update_task_status(
        &self,
        id: &str,
        status: &str,
        latest_step_text: Option<&str>,
        final_summary: Option<&str>,
        error_message: Option<&str>,
        waiting_reason: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET
                status = ?1,
                latest_step_text = COALESCE(?2, latest_step_text),
                latest_step_kind = CASE WHEN ?2 IS NOT NULL THEN 'step' ELSE latest_step_kind END,
                final_summary = COALESCE(?3, final_summary),
                error_message = ?4,
                waiting_reason = ?5,
                last_activity_at = ?6,
                updated_at = ?6
             WHERE id = ?7",
            params![
                status,
                latest_step_text,
                final_summary,
                error_message,
                waiting_reason,
                now,
                id
            ],
        )?;
        Ok(())
    }

    pub fn update_task_diff_stats(
        &self,
        id: &str,
        files_count: i64,
        additions: i64,
        deletions: i64,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET diff_files_count = ?1, diff_additions = ?2, diff_deletions = ?3, updated_at = ?4 WHERE id = ?5",
            params![files_count, additions, deletions, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_workdir_and_isolation(
        &self,
        id: &str,
        isolation_type: &str,
        workdir: &str,
        branch_name: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET isolation_type = ?1, workdir = ?2, branch_name = ?3, updated_at = ?4 WHERE id = ?5",
            params![isolation_type, workdir, branch_name, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_workspace(
        &self,
        id: &str,
        isolation_type: &str,
        workdir: &str,
        branch_name: Option<&str>,
        base_branch: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET isolation_type = ?1, workdir = ?2, branch_name = ?3, base_branch = ?4, updated_at = ?5 WHERE id = ?6",
            params![isolation_type, workdir, branch_name, base_branch, now, id],
        )?;
        Ok(())
    }

    pub fn update_task_pr_url(&self, task_id: &str, pr_url: Option<&str>) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let normalized = pr_url.map(str::trim).filter(|s| !s.is_empty());
        conn.execute(
            "UPDATE tasks SET pr_url = ?1, updated_at = ?2 WHERE id = ?3",
            params![normalized, now, task_id],
        )?;
        Ok(())
    }

    pub fn update_task_merged_pr_head_sha(
        &self,
        task_id: &str,
        head_sha: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let normalized = head_sha.map(str::trim).filter(|s| !s.is_empty());
        conn.execute(
            "UPDATE tasks SET merged_pr_head_sha = ?1, updated_at = ?2 WHERE id = ?3",
            params![normalized, now, task_id],
        )?;
        Ok(())
    }

    pub fn clear_task_conversation_id(&self, id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE tasks SET agy_conversation_id = NULL, updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(())
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let _ = conn.execute(
            "DELETE FROM task_context_refs WHERE source_kind = 'task' AND source_id = ?1",
            params![id],
        );
        conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project};

    #[test]
    fn test_update_task_status_if_rejects_stale_state_overwrites() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-cas-test-{}",
            uuid::Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        let proj = Project {
            id: "proj-cas".to_string(),
            name: "cas".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();

        let task = Task {
            id: "task-cas-1".to_string(),
            project_id: "proj-cas".to_string(),
            project_name: "cas".to_string(),
            title: "CAS test".to_string(),
            prompt: "test".to_string(),
            status: "running".to_string(),
            mode: "turbo".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "working".to_string(),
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
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&task).unwrap();

        // Matching state transitions cleanly
        assert!(db
            .update_task_status_if(
                "task-cas-1",
                &["running", "waiting_input"],
                "archived",
                Some("archived by user"),
                None,
                None,
                None,
            )
            .unwrap());
        assert_eq!(db.get_task("task-cas-1").unwrap().unwrap().status, "archived");

        // Stale terminal update expecting active state MUST be rejected
        assert!(!db
            .update_task_status_if(
                "task-cas-1",
                &["running", "waiting_input", "queued"],
                "done",
                Some("stale done"),
                Some("stale summary"),
                None,
                None,
            )
            .unwrap());
        let after = db.get_task("task-cas-1").unwrap().unwrap();
        assert_eq!(after.status, "archived");
        assert_eq!(after.latest_step_text, "archived by user");
        assert_eq!(after.final_summary, None);

        // Empty expected_statuses or unknown id safely returns false
        assert!(!db
            .update_task_status_if("task-cas-1", &[], "stopped", None, None, None, None)
            .unwrap());
        assert!(!db
            .update_task_status_if("nonexistent", &["running"], "done", None, None, None, None)
            .unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_update_task_pr_url_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-pr-url-test-{}",
            uuid::Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        let proj = Project {
            id: "proj-pr".to_string(),
            name: "pr-demo".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();

        let task = Task {
            id: "task-pr-1".to_string(),
            project_id: "proj-pr".to_string(),
            project_name: "pr-demo".to_string(),
            title: "PR persistence".to_string(),
            prompt: "ship pr".to_string(),
            status: "done".to_string(),
            mode: "turbo".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "worktree".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: Some("feat/pr-persistence-1234".to_string()),
            base_branch: Some("main".to_string()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".to_string(),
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
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&task).unwrap();
        assert_eq!(db.get_task("task-pr-1").unwrap().unwrap().pr_url, None);

        db.update_task_pr_url("task-pr-1", Some("  https://github.com/acme/repo/pull/42  "))
            .unwrap();
        assert_eq!(
            db.get_task("task-pr-1").unwrap().unwrap().pr_url.as_deref(),
            Some("https://github.com/acme/repo/pull/42")
        );
        let listed = db.list_tasks(false).unwrap();
        assert_eq!(
            listed[0].pr_url.as_deref(),
            Some("https://github.com/acme/repo/pull/42")
        );

        // Blank string clears pr_url to None
        db.update_task_pr_url("task-pr-1", Some("   ")).unwrap();
        assert_eq!(db.get_task("task-pr-1").unwrap().unwrap().pr_url, None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
