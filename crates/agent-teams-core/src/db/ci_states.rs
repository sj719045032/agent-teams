//! Persistent remote PR CI state snapshots (`task_ci_states` table, schema v18).

use super::Database;
use crate::models::{CiStatus, TaskCiState};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

fn map_task_ci_state_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskCiState> {
    let status_raw: String = row.get(3)?;
    let failed_names_json: String = row.get(8)?;
    let failed_check_names: Vec<String> =
        serde_json::from_str(&failed_names_json).unwrap_or_default();
    Ok(TaskCiState {
        task_id: row.get(0)?,
        pr_url: row.get(1)?,
        head_sha: row.get(2)?,
        status: CiStatus::parse(&status_raw),
        total_checks: row.get(4)?,
        passed_checks: row.get(5)?,
        failed_checks: row.get(6)?,
        pending_checks: row.get(7)?,
        failed_check_names,
        failure_summary: row.get(9)?,
        run_id: row.get(10)?,
        heal_blocked_reason: row.get(11)?,
        heal_attempts_for_sha: row.get(12)?,
        last_healed_sha: row.get(13)?,
        checked_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

impl Database {
    pub fn upsert_task_ci_state(&self, state: &TaskCiState) -> Result<()> {
        let conn = self.lock_conn();
        let failed_names_json = serde_json::to_string(&state.failed_check_names)?;
        conn.execute(
            "INSERT INTO task_ci_states (
                task_id, pr_url, head_sha, status,
                total_checks, passed_checks, failed_checks, pending_checks,
                failed_check_names_json, failure_summary, run_id,
                heal_blocked_reason, heal_attempts_for_sha, last_healed_sha,
                checked_at, updated_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(task_id) DO UPDATE SET
                pr_url = excluded.pr_url,
                head_sha = excluded.head_sha,
                status = excluded.status,
                total_checks = excluded.total_checks,
                passed_checks = excluded.passed_checks,
                failed_checks = excluded.failed_checks,
                pending_checks = excluded.pending_checks,
                failed_check_names_json = excluded.failed_check_names_json,
                failure_summary = excluded.failure_summary,
                run_id = excluded.run_id,
                heal_blocked_reason = excluded.heal_blocked_reason,
                heal_attempts_for_sha = excluded.heal_attempts_for_sha,
                last_healed_sha = excluded.last_healed_sha,
                checked_at = excluded.checked_at,
                updated_at = excluded.updated_at",
            params![
                state.task_id,
                state.pr_url,
                state.head_sha,
                state.status.as_str(),
                state.total_checks,
                state.passed_checks,
                state.failed_checks,
                state.pending_checks,
                failed_names_json,
                state.failure_summary,
                state.run_id,
                state.heal_blocked_reason,
                state.heal_attempts_for_sha,
                state.last_healed_sha,
                state.checked_at,
                state.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_task_ci_state(&self, task_id: &str) -> Result<Option<TaskCiState>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT task_id, pr_url, head_sha, status,
                    total_checks, passed_checks, failed_checks, pending_checks,
                    failed_check_names_json, failure_summary, run_id,
                    heal_blocked_reason, heal_attempts_for_sha, last_healed_sha,
                    checked_at, updated_at
             FROM task_ci_states
             WHERE task_id = ?1",
        )?;
        Ok(stmt
            .query_row(params![task_id], map_task_ci_state_row)
            .optional()?)
    }

    pub fn list_task_ci_states(&self) -> Result<Vec<TaskCiState>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT task_id, pr_url, head_sha, status,
                    total_checks, passed_checks, failed_checks, pending_checks,
                    failed_check_names_json, failure_summary, run_id,
                    heal_blocked_reason, heal_attempts_for_sha, last_healed_sha,
                    checked_at, updated_at
             FROM task_ci_states
             ORDER BY updated_at DESC, task_id ASC",
        )?;
        let rows = stmt.query_map([], map_task_ci_state_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn delete_task_ci_state(&self, task_id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM task_ci_states WHERE task_id = ?1",
            params![task_id],
        )?;
        Ok(affected > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project, Task, TaskStatus, ISOLATION_WORKTREE};
    use uuid::Uuid;

    #[test]
    fn test_task_ci_state_crud_and_cascade_delete() {
        let dir = std::env::temp_dir().join(format!("baton-ci-db-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("data.db")).unwrap();

        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p1".into(),
            name: "p1".into(),
            path: "/tmp/p1".into(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::CreateReadyPr,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        db.insert_task(&Task {
            id: "t1".into(),
            project_id: "p1".into(),
            project_name: "p1".into(),
            title: "CI Task".into(),
            prompt: "test".into(),
            status: TaskStatus::Done.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: ISOLATION_WORKTREE.into(),
            workdir: "/tmp/wt1".into(),
            branch_name: Some("feat/ci".into()),
            base_branch: Some("main".into()),
            pr_url: Some("https://github.com/acme/repo/pull/1".into()),
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 5,
            diff_deletions: 1,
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

        assert!(db.get_task_ci_state("t1").unwrap().is_none());

        let state = TaskCiState {
            task_id: "t1".into(),
            pr_url: Some("https://github.com/acme/repo/pull/1".into()),
            head_sha: "abc1234567890".into(),
            status: CiStatus::Failing,
            total_checks: 3,
            passed_checks: 2,
            failed_checks: 1,
            pending_checks: 0,
            failed_check_names: vec!["cargo-test".into()],
            failure_summary: "test_foo FAILED".into(),
            run_id: Some("987654321".into()),
            heal_blocked_reason: Some("worktree_dirty".into()),
            heal_attempts_for_sha: 0,
            last_healed_sha: None,
            checked_at: now,
            updated_at: now,
        };
        db.upsert_task_ci_state(&state).unwrap();

        let fetched = db.get_task_ci_state("t1").unwrap().unwrap();
        assert_eq!(fetched, state);
        assert_eq!(db.list_task_ci_states().unwrap().len(), 1);

        // Update existing state (e.g., CI passes on new SHA)
        let passed = TaskCiState {
            head_sha: "def9876543210".into(),
            status: CiStatus::Passing,
            passed_checks: 3,
            failed_checks: 0,
            failed_check_names: vec![],
            failure_summary: String::new(),
            run_id: None,
            heal_blocked_reason: None,
            checked_at: now + 1000,
            updated_at: now + 1000,
            ..state
        };
        db.upsert_task_ci_state(&passed).unwrap();
        assert_eq!(db.get_task_ci_state("t1").unwrap().unwrap(), passed);

        // Foreign key cascade on task deletion
        db.delete_task("t1").unwrap();
        assert!(db.get_task_ci_state("t1").unwrap().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
