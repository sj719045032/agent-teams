//! Verification receipts and workflow runs/steps persistence on `Database`.

use super::Database;
use crate::models::{
    AutonomyLevel, VerificationReceipt, WorkflowFailurePolicy, WorkflowRun, WorkflowRunStatus,
    WorkflowStep, WorkflowStepKind, WorkflowStepStatus,
};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

impl Database {
    // ---------- Verification Receipts ----------

    fn map_verification_receipt_row(
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<VerificationReceipt> {
        Ok(VerificationReceipt {
            id: row.get(0)?,
            task_id: row.get(1)?,
            workdir: row.get(2)?,
            head_commit_sha: row.get(3)?,
            worktree_tree_hash: row.get(4)?,
            command: row.get(5)?,
            passed: row.get::<_, i64>(6)? != 0,
            exit_code: row.get(7)?,
            duration_ms: row.get(8)?,
            output_tail: row.get(9)?,
            created_at: row.get(10)?,
        })
    }

    pub fn insert_verification_receipt(&self, receipt: &VerificationReceipt) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO task_verifications (
                id, task_id, workdir, head_commit_sha, worktree_tree_hash,
                command, passed, exit_code, duration_ms, output_tail, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                receipt.id,
                receipt.task_id,
                receipt.workdir,
                receipt.head_commit_sha,
                receipt.worktree_tree_hash,
                receipt.command,
                if receipt.passed { 1_i64 } else { 0_i64 },
                receipt.exit_code,
                receipt.duration_ms,
                receipt.output_tail,
                receipt.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_verification_receipt(&self, id: &str) -> Result<Option<VerificationReceipt>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, workdir, head_commit_sha, worktree_tree_hash,
                    command, passed, exit_code, duration_ms, output_tail, created_at
             FROM task_verifications
             WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], Self::map_verification_receipt_row)
            .optional()?)
    }

    pub fn list_verification_receipts(&self, task_id: &str) -> Result<Vec<VerificationReceipt>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, workdir, head_commit_sha, worktree_tree_hash,
                    command, passed, exit_code, duration_ms, output_tail, created_at
             FROM task_verifications
             WHERE task_id = ?1
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map(params![task_id], Self::map_verification_receipt_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn get_latest_verification_receipt(
        &self,
        task_id: &str,
    ) -> Result<Option<VerificationReceipt>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, workdir, head_commit_sha, worktree_tree_hash,
                    command, passed, exit_code, duration_ms, output_tail, created_at
             FROM task_verifications
             WHERE task_id = ?1
             ORDER BY created_at DESC, rowid DESC
             LIMIT 1",
        )?;
        Ok(stmt
            .query_row(params![task_id], Self::map_verification_receipt_row)
            .optional()?)
    }

    /// Returns the single most recent `VerificationReceipt` per `task_id` in one query.
    pub fn list_latest_verification_receipts(&self) -> Result<HashMap<String, VerificationReceipt>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, workdir, head_commit_sha, worktree_tree_hash,
                    command, passed, exit_code, duration_ms, output_tail, created_at
             FROM (
                 SELECT id, task_id, workdir, head_commit_sha, worktree_tree_hash,
                        command, passed, exit_code, duration_ms, output_tail, created_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY task_id
                            ORDER BY created_at DESC, rowid DESC
                        ) AS rn
                 FROM task_verifications
             )
             WHERE rn = 1",
        )?;
        let rows = stmt.query_map([], Self::map_verification_receipt_row)?;
        let mut out = HashMap::new();
        for row in rows {
            let receipt = row?;
            out.insert(receipt.task_id.clone(), receipt);
        }
        Ok(out)
    }

    // ---------- Workflow Runs & Steps ----------

    fn map_workflow_step_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkflowStep> {
        let kind_raw: String = row.get(4)?;
        let status_raw: String = row.get(5)?;
        let on_failure_raw: String = row.get(9)?;
        Ok(WorkflowStep {
            id: row.get(0)?,
            workflow_run_id: row.get(1)?,
            step_index: row.get(2)?,
            name: row.get(3)?,
            kind: WorkflowStepKind::from_str_lossy(&kind_raw),
            status: WorkflowStepStatus::from_str_lossy(&status_raw),
            linked_task_id: row.get(6)?,
            linked_team_id: row.get(7)?,
            verification_receipt_id: row.get(8)?,
            on_failure: WorkflowFailurePolicy::from_str_lossy(&on_failure_raw),
            retries_used: row.get(10)?,
            max_retries: row.get(11)?,
            command: row.get(12)?,
            irreversible: row.get::<_, i64>(13)? != 0,
            summary: row.get(14)?,
            created_at: row.get(15)?,
            updated_at: row.get(16)?,
        })
    }

    fn map_workflow_run_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkflowRun> {
        let autonomy_raw: String = row.get(4)?;
        let status_raw: String = row.get(5)?;
        Ok(WorkflowRun {
            id: row.get(0)?,
            project_id: row.get(1)?,
            session_id: row.get(2)?,
            goal: row.get(3)?,
            autonomy_level: AutonomyLevel::from_str_lossy(&autonomy_raw),
            status: WorkflowRunStatus::from_str_lossy(&status_raw),
            current_step_index: row.get(6)?,
            max_hops: row.get(7)?,
            hops_used: row.get(8)?,
            checkpoint_policy: row.get(9)?,
            runbook_id: row.get(10)?,
            created_at: row.get(11)?,
            updated_at: row.get(12)?,
            steps: Vec::new(),
        })
    }

    fn list_workflow_steps_with_conn(
        conn: &Connection,
        workflow_run_id: &str,
    ) -> Result<Vec<WorkflowStep>> {
        let mut stmt = conn.prepare(
            "SELECT id, workflow_run_id, step_index, name, kind, status,
                    linked_task_id, linked_team_id, verification_receipt_id,
                    on_failure, retries_used, max_retries, command, irreversible,
                    summary, created_at, updated_at
             FROM workflow_steps
             WHERE workflow_run_id = ?1
             ORDER BY step_index ASC, created_at ASC",
        )?;
        let rows = stmt.query_map(params![workflow_run_id], Self::map_workflow_step_row)?;
        let mut steps = rows.collect::<std::result::Result<Vec<_>, _>>()?;

        // Hydrate missing linked_task_id / linked_team_id from persisted task workflow links
        // (e.g. legacy runs or tasks bound via tasks.workflow_step_id) so DTOs always surface
        // clickable step targets without requiring manual backfill.
        let needs_link_hydration = steps.iter().any(|s| {
            s.linked_task_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .is_none()
                && s.linked_team_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .is_none()
        });
        if needs_link_hydration {
            let mut task_stmt = conn.prepare(
                "SELECT id, team_id, workflow_step_id
                 FROM tasks
                 WHERE workflow_run_id = ?1
                   AND workflow_step_id IS NOT NULL
                   AND TRIM(workflow_step_id) != ''
                 ORDER BY created_at DESC, rowid DESC",
            )?;
            let mut fallback_by_step: HashMap<String, (Option<String>, Option<String>)> =
                HashMap::new();
            let task_rows = task_stmt.query_map(params![workflow_run_id], |row| {
                let task_id: String = row.get(0)?;
                let team_id: Option<String> = row.get(1)?;
                let step_id: String = row.get(2)?;
                Ok((step_id, task_id, team_id))
            })?;
            for row in task_rows {
                let (step_id, task_id, team_id) = row?;
                let step_id = step_id.trim().to_string();
                let normalized_team = team_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string);
                fallback_by_step.entry(step_id).or_insert_with(|| {
                    if let Some(tid) = normalized_team {
                        (None, Some(tid))
                    } else {
                        (Some(task_id), None)
                    }
                });
            }
            for step in &mut steps {
                let has_task = step
                    .linked_task_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|v| !v.is_empty());
                let has_team = step
                    .linked_team_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|v| !v.is_empty());
                if !has_task && !has_team {
                    if let Some((fallback_task, fallback_team)) = fallback_by_step.get(&step.id) {
                        step.linked_task_id = fallback_task.clone();
                        step.linked_team_id = fallback_team.clone();
                    }
                }
            }
        }

        Ok(steps)
    }

    fn insert_workflow_step_with_conn(conn: &Connection, step: &WorkflowStep) -> Result<()> {
        conn.execute(
            "INSERT INTO workflow_steps (
                id, workflow_run_id, step_index, name, kind, status,
                linked_task_id, linked_team_id, verification_receipt_id,
                on_failure, retries_used, max_retries, command, irreversible,
                summary, created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17
             )",
            params![
                step.id,
                step.workflow_run_id,
                step.step_index,
                step.name,
                step.kind.as_str(),
                step.status.as_str(),
                step.linked_task_id,
                step.linked_team_id,
                step.verification_receipt_id,
                step.on_failure.as_str(),
                step.retries_used,
                step.max_retries,
                step.command,
                if step.irreversible { 1_i64 } else { 0_i64 },
                step.summary,
                step.created_at,
                step.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn create_workflow_run(&self, run: &WorkflowRun) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute_batch("SAVEPOINT create_workflow_run_sp;")?;
        let res: Result<()> = (|| {
            conn.execute(
                "INSERT INTO workflow_runs (
                    id, project_id, session_id, goal, autonomy_level, status,
                    current_step_index, max_hops, hops_used, checkpoint_policy,
                    runbook_id, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    run.id,
                    run.project_id,
                    run.session_id,
                    run.goal,
                    run.autonomy_level.as_str(),
                    run.status.as_str(),
                    run.current_step_index,
                    run.max_hops,
                    run.hops_used,
                    run.checkpoint_policy,
                    run.runbook_id,
                    run.created_at,
                    run.updated_at,
                ],
            )?;
            for step in &run.steps {
                Self::insert_workflow_step_with_conn(&conn, step)?;
            }
            Ok(())
        })();

        match res {
            Ok(()) => {
                conn.execute_batch("RELEASE SAVEPOINT create_workflow_run_sp;")?;
                Ok(())
            }
            Err(e) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT create_workflow_run_sp; RELEASE SAVEPOINT create_workflow_run_sp;",
                );
                Err(e)
            }
        }
    }

    pub fn get_workflow_run(&self, id: &str) -> Result<Option<WorkflowRun>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, session_id, goal, autonomy_level, status,
                    current_step_index, max_hops, hops_used, checkpoint_policy,
                    runbook_id, created_at, updated_at
             FROM workflow_runs
             WHERE id = ?1",
        )?;
        let Some(mut run) = stmt
            .query_row(params![id], Self::map_workflow_run_row)
            .optional()?
        else {
            return Ok(None);
        };
        run.steps = Self::list_workflow_steps_with_conn(&conn, &run.id)?;
        Ok(Some(run))
    }

    pub fn list_workflow_runs(&self, project_id: Option<&str>) -> Result<Vec<WorkflowRun>> {
        let conn = self.lock_conn();
        let mut runs: Vec<WorkflowRun> =
            if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
                let mut stmt = conn.prepare(
                    "SELECT id, project_id, session_id, goal, autonomy_level, status,
                            current_step_index, max_hops, hops_used, checkpoint_policy,
                            runbook_id, created_at, updated_at
                     FROM workflow_runs
                     WHERE project_id = ?1
                     ORDER BY updated_at DESC, created_at DESC",
                )?;
                let rows = stmt.query_map(params![pid], Self::map_workflow_run_row)?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, project_id, session_id, goal, autonomy_level, status,
                            current_step_index, max_hops, hops_used, checkpoint_policy,
                            runbook_id, created_at, updated_at
                     FROM workflow_runs
                     ORDER BY updated_at DESC, created_at DESC",
                )?;
                let rows = stmt.query_map([], Self::map_workflow_run_row)?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            };
        for run in &mut runs {
            run.steps = Self::list_workflow_steps_with_conn(&conn, &run.id)?;
        }
        Ok(runs)
    }

    pub fn update_workflow_run(&self, run: &WorkflowRun) -> Result<bool> {
        let conn = self.lock_conn();
        let updated_at = if run.updated_at > 0 {
            run.updated_at
        } else {
            Utc::now().timestamp_millis()
        };
        let affected = conn.execute(
            "UPDATE workflow_runs
             SET session_id = ?1,
                 goal = ?2,
                 autonomy_level = ?3,
                 status = ?4,
                 current_step_index = ?5,
                 max_hops = ?6,
                 hops_used = ?7,
                 checkpoint_policy = ?8,
                 runbook_id = ?9,
                 updated_at = ?10
             WHERE id = ?11",
            params![
                run.session_id,
                run.goal,
                run.autonomy_level.as_str(),
                run.status.as_str(),
                run.current_step_index,
                run.max_hops,
                run.hops_used,
                run.checkpoint_policy,
                run.runbook_id,
                updated_at,
                run.id,
            ],
        )?;
        Ok(affected > 0)
    }

    pub fn insert_workflow_step(&self, step: &WorkflowStep) -> Result<()> {
        let conn = self.lock_conn();
        Self::insert_workflow_step_with_conn(&conn, step)?;
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE workflow_runs SET updated_at = ?1 WHERE id = ?2",
            params![now, step.workflow_run_id],
        )?;
        Ok(())
    }

    pub fn update_workflow_step(&self, step: &WorkflowStep) -> Result<bool> {
        let conn = self.lock_conn();
        let updated_at = if step.updated_at > 0 {
            step.updated_at
        } else {
            Utc::now().timestamp_millis()
        };
        let affected = conn.execute(
            "UPDATE workflow_steps
             SET step_index = ?1,
                 name = ?2,
                 kind = ?3,
                 status = ?4,
                 linked_task_id = ?5,
                 linked_team_id = ?6,
                 verification_receipt_id = ?7,
                 on_failure = ?8,
                 retries_used = ?9,
                 max_retries = ?10,
                 command = ?11,
                 irreversible = ?12,
                 summary = ?13,
                 updated_at = ?14
             WHERE id = ?15",
            params![
                step.step_index,
                step.name,
                step.kind.as_str(),
                step.status.as_str(),
                step.linked_task_id,
                step.linked_team_id,
                step.verification_receipt_id,
                step.on_failure.as_str(),
                step.retries_used,
                step.max_retries,
                step.command,
                if step.irreversible { 1_i64 } else { 0_i64 },
                step.summary,
                updated_at,
                step.id,
            ],
        )?;
        if affected > 0 {
            conn.execute(
                "UPDATE workflow_runs SET updated_at = ?1 WHERE id = ?2",
                params![updated_at, step.workflow_run_id],
            )?;
        }
        Ok(affected > 0)
    }

    pub fn list_workflow_steps(&self, workflow_run_id: &str) -> Result<Vec<WorkflowStep>> {
        let conn = self.lock_conn();
        Self::list_workflow_steps_with_conn(&conn, workflow_run_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        DeliveryPolicy, Project, ProjectRunbook, RunbookCommitStep, RunbookPrepareStep, Task,
        PROJECT_KIND_USER,
    };

    #[test]
    fn test_autonomy_foundation_crud_verifications_workflows_runbooks_and_settings() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-db-autonomy-{}",
            uuid::Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        // 1. Settings defaults, persistence, and clamping
        let defaults = db.load_settings().unwrap();
        assert_eq!(defaults.default_autonomy_level, AutonomyLevel::Milestone);
        assert_eq!(defaults.max_auto_verify_retries, 2);
        assert_eq!(defaults.max_auto_orchestrator_hops, 5);
        assert!(defaults.auto_settle_stalled_tools);

        let mut custom = defaults.clone();
        custom.default_autonomy_level = AutonomyLevel::HandsFree;
        custom.max_auto_verify_retries = 99; // clamps to 5
        custom.max_auto_orchestrator_hops = 0; // clamps to 1
        custom.auto_settle_stalled_tools = false;
        db.save_settings(&custom).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded.default_autonomy_level, AutonomyLevel::HandsFree);
        assert_eq!(loaded.max_auto_verify_retries, 5);
        assert_eq!(loaded.max_auto_orchestrator_hops, 1);
        assert!(!loaded.auto_settle_stalled_tools);

        // 2. Project autonomy columns roundtrip + targeted updater
        let proj = Project {
            id: "proj-auto".to_string(),
            name: "autonomy-demo".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: "demo".to_string(),
            default_mode: "turbo".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: PROJECT_KIND_USER.to_string(),
            verify_command: Some("cargo test --workspace".to_string()),
            delivery_policy: DeliveryPolicy::CreateDraftPr,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();
        let fetched_proj = db.get_project("proj-auto").unwrap().unwrap();
        assert_eq!(
            fetched_proj.verify_command.as_deref(),
            Some("cargo test --workspace")
        );
        assert_eq!(fetched_proj.delivery_policy, DeliveryPolicy::CreateDraftPr);
        assert_eq!(fetched_proj.autonomy_override, Some(AutonomyLevel::HandsFree));

        assert!(db
            .update_project_autonomy_config(
                "proj-auto",
                Some("  pnpm test  "),
                DeliveryPolicy::LocalMergeAndCleanup,
                Some(AutonomyLevel::Supervised),
            )
            .unwrap());
        let updated_proj = db.get_project("proj-auto").unwrap().unwrap();
        assert_eq!(updated_proj.verify_command.as_deref(), Some("pnpm test"));
        assert_eq!(
            updated_proj.delivery_policy,
            DeliveryPolicy::LocalMergeAndCleanup
        );
        assert_eq!(
            updated_proj.autonomy_override,
            Some(AutonomyLevel::Supervised)
        );

        // 3. Task new autonomy/workflow fields roundtrip
        let task = Task {
            id: "task-auto-1".to_string(),
            project_id: "proj-auto".to_string(),
            project_name: "autonomy-demo".to_string(),
            title: "Fix bug".to_string(),
            prompt: "fix it".to_string(),
            status: "done".to_string(),
            mode: "turbo".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "worktree".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: Some("fix/bug-1234".to_string()),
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
            diff_files_count: 1,
            diff_additions: 10,
            diff_deletions: 2,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 1,
            inherit_workdir_from: Some("task-parent".to_string()),
            workflow_run_id: Some("wf-1".to_string()),
            workflow_step_id: Some("step-1".to_string()),
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&task).unwrap();
        let fetched_task = db.get_task("task-auto-1").unwrap().unwrap();
        assert_eq!(fetched_task.verify_retries_used, 1);
        assert_eq!(
            fetched_task.inherit_workdir_from.as_deref(),
            Some("task-parent")
        );
        assert_eq!(fetched_task.workflow_run_id.as_deref(), Some("wf-1"));
        assert_eq!(fetched_task.workflow_step_id.as_deref(), Some("step-1"));

        assert_eq!(db.increment_task_verify_retries("task-auto-1").unwrap(), 2);
        db.reset_task_verify_retries("task-auto-1").unwrap();
        assert_eq!(
            db.get_task("task-auto-1").unwrap().unwrap().verify_retries_used,
            0
        );

        // 4. Verification receipts CRUD (insert, list newest-first, get_latest, get_by_id)
        let r1 = VerificationReceipt {
            id: "rcpt-1".to_string(),
            task_id: "task-auto-1".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            head_commit_sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            worktree_tree_hash: "1111111111111111111111111111111111111111".to_string(),
            command: "pnpm test".to_string(),
            passed: false,
            exit_code: 1,
            duration_ms: 850,
            output_tail: "FAIL test_a".to_string(),
            created_at: 2000,
        };
        let r2 = VerificationReceipt {
            id: "rcpt-2".to_string(),
            task_id: "task-auto-1".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            head_commit_sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            worktree_tree_hash: "2222222222222222222222222222222222222222".to_string(),
            command: "pnpm test".to_string(),
            passed: true,
            exit_code: 0,
            duration_ms: 920,
            output_tail: "PASS all".to_string(),
            created_at: 3000,
        };
        db.insert_verification_receipt(&r1).unwrap();
        db.insert_verification_receipt(&r2).unwrap();

        let receipts = db.list_verification_receipts("task-auto-1").unwrap();
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0], r2);
        assert_eq!(receipts[1], r1);
        assert_eq!(
            db.get_latest_verification_receipt("task-auto-1").unwrap(),
            Some(r2.clone())
        );
        let latest_map = db.list_latest_verification_receipts().unwrap();
        assert_eq!(latest_map.len(), 1);
        assert_eq!(latest_map.get("task-auto-1"), Some(&r2));
        assert_eq!(db.get_verification_receipt("rcpt-1").unwrap(), Some(r1));

        // 5. Workflow runs & steps CRUD
        let step1 = WorkflowStep {
            id: "step-1".to_string(),
            workflow_run_id: "wf-1".to_string(),
            step_index: 0,
            name: "Implement".to_string(),
            kind: WorkflowStepKind::Implement,
            status: WorkflowStepStatus::Running,
            linked_task_id: Some("task-auto-1".to_string()),
            linked_team_id: None,
            verification_receipt_id: None,
            on_failure: WorkflowFailurePolicy::Retry,
            retries_used: 0,
            max_retries: 2,
            command: None,
            irreversible: false,
            summary: None,
            created_at: 1000,
            updated_at: 1000,
        };
        let step2 = WorkflowStep {
            id: "step-2".to_string(),
            workflow_run_id: "wf-1".to_string(),
            step_index: 1,
            name: "Verify Gate".to_string(),
            kind: WorkflowStepKind::VerifyGate,
            status: WorkflowStepStatus::Pending,
            linked_task_id: None,
            linked_team_id: None,
            verification_receipt_id: None,
            on_failure: WorkflowFailurePolicy::Pause,
            retries_used: 0,
            max_retries: 0,
            command: Some("pnpm test".to_string()),
            irreversible: false,
            summary: None,
            created_at: 1000,
            updated_at: 1000,
        };
        let mut run = WorkflowRun {
            id: "wf-1".to_string(),
            project_id: "proj-auto".to_string(),
            session_id: Some("sess-1".to_string()),
            goal: "Ship feature end-to-end".to_string(),
            autonomy_level: AutonomyLevel::Milestone,
            status: WorkflowRunStatus::Running,
            current_step_index: 0,
            max_hops: 5,
            hops_used: 1,
            checkpoint_policy: "milestone".to_string(),
            runbook_id: None,
            created_at: 1000,
            updated_at: 1000,
            steps: vec![step1.clone(), step2.clone()],
        };
        db.create_workflow_run(&run).unwrap();

        let fetched_run = db.get_workflow_run("wf-1").unwrap().unwrap();
        assert_eq!(fetched_run, run);
        assert_eq!(db.list_workflow_runs(None).unwrap().len(), 1);
        assert_eq!(db.list_workflow_runs(Some("proj-auto")).unwrap().len(), 1);
        assert!(db
            .list_workflow_runs(Some("other-proj"))
            .unwrap()
            .is_empty());

        // Insert a 3rd step, update step & run
        let step3 = WorkflowStep {
            id: "step-3".to_string(),
            workflow_run_id: "wf-1".to_string(),
            step_index: 2,
            name: "Release Checkpoint".to_string(),
            kind: WorkflowStepKind::ReleaseCheckpoint,
            status: WorkflowStepStatus::Pending,
            linked_task_id: None,
            linked_team_id: None,
            verification_receipt_id: None,
            on_failure: WorkflowFailurePolicy::Pause,
            retries_used: 0,
            max_retries: 0,
            command: Some("pnpm run release:local -- --create-tag".to_string()),
            irreversible: true,
            summary: None,
            created_at: 1500,
            updated_at: 1500,
        };
        db.insert_workflow_step(&step3).unwrap();

        let mut updated_step2 = step2.clone();
        updated_step2.status = WorkflowStepStatus::Passed;
        updated_step2.verification_receipt_id = Some("rcpt-2".to_string());
        updated_step2.summary = Some("All checks passed".to_string());
        updated_step2.updated_at = 3500;
        assert!(db.update_workflow_step(&updated_step2).unwrap());

        run.status = WorkflowRunStatus::AwaitingGate;
        run.current_step_index = 2;
        run.hops_used = 2;
        run.updated_at = 3600;
        assert!(db.update_workflow_run(&run).unwrap());

        let reloaded_run = db.get_workflow_run("wf-1").unwrap().unwrap();
        assert_eq!(reloaded_run.status, WorkflowRunStatus::AwaitingGate);
        assert_eq!(reloaded_run.current_step_index, 2);
        assert_eq!(reloaded_run.hops_used, 2);
        assert_eq!(reloaded_run.steps.len(), 3);
        assert_eq!(reloaded_run.steps[1].status, WorkflowStepStatus::Passed);
        assert_eq!(
            reloaded_run.steps[1].verification_receipt_id.as_deref(),
            Some("rcpt-2")
        );
        assert!(reloaded_run.steps[2].irreversible);

        // 6. Project runbooks CRUD & authorization toggle
        let mut rb = ProjectRunbook {
            id: "rb-release".to_string(),
            project_id: "proj-auto".to_string(),
            name: "Local Release".to_string(),
            description: "Prepare + dry-run + tagged release".to_string(),
            prepare_steps: vec![
                RunbookPrepareStep {
                    name: "Verify gate".to_string(),
                    command: "pnpm test".to_string(),
                    description: "Run tests".to_string(),
                },
                RunbookPrepareStep {
                    name: "Dry run".to_string(),
                    command: "pnpm run release:local -- --dry-run".to_string(),
                    description: "Build dry-run artifacts".to_string(),
                },
            ],
            commit_step: RunbookCommitStep {
                name: "Publish release".to_string(),
                command: "pnpm run release:local -- --create-tag".to_string(),
                description: "Create git tag and publish".to_string(),
                irreversible: true,
            },
            authorized_by_user: false,
            authorized_at: None,
            source_path: Some(".baton/runbooks.json".to_string()),
            created_at: 4000,
            updated_at: 4000,
        };
        db.upsert_project_runbook(&rb).unwrap();

        let listed_rbs = db.list_project_runbooks("proj-auto").unwrap();
        assert_eq!(listed_rbs.len(), 1);
        assert_eq!(listed_rbs[0], rb);

        // Upsert updates existing runbook
        rb.description = "Updated description".to_string();
        rb.updated_at = 4500;
        db.upsert_project_runbook(&rb).unwrap();
        assert_eq!(
            db.get_project_runbook("rb-release")
                .unwrap()
                .unwrap()
                .description,
            "Updated description"
        );

        // Authorize -> sets flag + timestamp; revoke -> clears both
        assert!(db.set_runbook_authorization("rb-release", true).unwrap());
        let auth_rb = db.get_project_runbook("rb-release").unwrap().unwrap();
        assert!(auth_rb.authorized_by_user);
        assert!(auth_rb.authorized_at.is_some());

        assert!(db.set_runbook_authorization("rb-release", false).unwrap());
        let revoked_rb = db.get_project_runbook("rb-release").unwrap().unwrap();
        assert!(!revoked_rb.authorized_by_user);
        assert!(revoked_rb.authorized_at.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_workflow_step_links_hydrated_from_bound_tasks_on_read() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-db-wf-hydrate-{}",
            uuid::Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        let proj = Project {
            id: "proj-hydrate".to_string(),
            name: "hydrate-demo".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: PROJECT_KIND_USER.to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();

        // Create a workflow run whose steps initially lack linked_task_id / linked_team_id
        let run = WorkflowRun {
            id: "wf-hydrate".to_string(),
            project_id: proj.id.clone(),
            session_id: None,
            goal: "Hydrate legacy step links".to_string(),
            autonomy_level: AutonomyLevel::Milestone,
            status: WorkflowRunStatus::Running,
            current_step_index: 1,
            max_hops: 5,
            hops_used: 0,
            checkpoint_policy: "milestone".to_string(),
            runbook_id: None,
            created_at: 1000,
            updated_at: 1000,
            steps: vec![
                WorkflowStep {
                    id: "step-task".to_string(),
                    workflow_run_id: "wf-hydrate".to_string(),
                    step_index: 0,
                    name: "Research".to_string(),
                    kind: WorkflowStepKind::Research,
                    status: WorkflowStepStatus::Passed,
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: None,
                    on_failure: WorkflowFailurePolicy::Pause,
                    retries_used: 0,
                    max_retries: 0,
                    command: None,
                    irreversible: false,
                    summary: None,
                    created_at: 1000,
                    updated_at: 1000,
                },
                WorkflowStep {
                    id: "step-team".to_string(),
                    workflow_run_id: "wf-hydrate".to_string(),
                    step_index: 1,
                    name: "Team Review".to_string(),
                    kind: WorkflowStepKind::TeamReview,
                    status: WorkflowStepStatus::Running,
                    linked_task_id: None,
                    linked_team_id: None,
                    verification_receipt_id: None,
                    on_failure: WorkflowFailurePolicy::Pause,
                    retries_used: 0,
                    max_retries: 0,
                    command: None,
                    irreversible: false,
                    summary: None,
                    created_at: 1001,
                    updated_at: 1001,
                },
            ],
        };
        db.create_workflow_run(&run).unwrap();

        let make_task = |id: &str, team_id: Option<&str>, step_id: &str| Task {
            id: id.to_string(),
            project_id: proj.id.clone(),
            project_name: proj.name.clone(),
            title: id.to_string(),
            prompt: "work".to_string(),
            status: crate::models::TaskStatus::Done.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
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
            team_id: team_id.map(str::to_string),
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: Some("wf-hydrate".to_string()),
            workflow_step_id: Some(step_id.to_string()),
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };

        db.insert_task(&make_task("task-bound-0", None, "step-task"))
            .unwrap();
        db.insert_task(&make_task("task-member-1", Some("team-bound-1"), "step-team"))
            .unwrap();

        let fetched = db.get_workflow_run("wf-hydrate").unwrap().unwrap();
        assert_eq!(
            fetched.steps[0].linked_task_id.as_deref(),
            Some("task-bound-0")
        );
        assert_eq!(fetched.steps[0].linked_team_id, None);
        assert_eq!(fetched.steps[1].linked_task_id, None);
        assert_eq!(
            fetched.steps[1].linked_team_id.as_deref(),
            Some("team-bound-1")
        );

        let listed = db.list_workflow_runs(Some(&proj.id)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].steps[0].linked_task_id.as_deref(),
            Some("task-bound-0")
        );
        assert_eq!(
            listed[0].steps[1].linked_team_id.as_deref(),
            Some("team-bound-1")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
