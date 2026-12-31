//! Recovery, DAG task dependencies, telemetry, audit logs, and diagnostics export on `Database`.

use super::Database;
use crate::diagnostics::{self, DiagnosticExportResult};
use crate::guardrails::{self, AuditEntry};
use crate::migrations::{self, McpToolCallTelemetry, TelemetryRun, TelemetrySummary};
use crate::models::{ContextSourceKind, ContextSourceRef};
use crate::recovery::{self, RecoveryReport};
use anyhow::Result;
use chrono::Utc;
use rusqlite::params;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

impl Database {
    pub fn reconcile_interrupted_tasks(
        &self,
        active_task_ids: &HashSet<String>,
    ) -> Result<RecoveryReport> {
        let conn = self.lock_conn();
        recovery::reconcile_interrupted_tasks(&conn, active_task_ids)
    }

    pub fn list_active_workdirs(&self) -> Result<HashSet<PathBuf>> {
        let conn = self.lock_conn();
        let mut dirs = HashSet::new();
        {
            // Protect every task workdir recorded in the database regardless of isolation_type
            // so even direct/shared/legacy tasks pointing inside worktrees_root are never GC'd.
            let mut stmt =
                conn.prepare("SELECT DISTINCT workdir FROM tasks WHERE TRIM(workdir) != ''")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                let trimmed = row?;
                let trimmed = trimmed.trim();
                if !trimmed.is_empty() {
                    dirs.insert(PathBuf::from(trimmed));
                }
            }
        }
        {
            let mut stmt = conn.prepare("SELECT path FROM projects WHERE TRIM(path) != ''")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                let trimmed = row?;
                let trimmed = trimmed.trim();
                if !trimmed.is_empty() {
                    dirs.insert(PathBuf::from(trimmed));
                }
            }
        }
        Ok(dirs)
    }

    pub fn add_task_dependencies(&self, task_id: &str, depends_on: &[String]) -> Result<()> {
        if depends_on.is_empty() {
            return Ok(());
        }
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let mut stmt = conn.prepare(
            "INSERT OR IGNORE INTO task_dependencies (task_id, depends_on_task_id, handoff_mode, created_at)
             VALUES (?1, ?2, 'summary', ?3)",
        )?;
        for dep_id in depends_on {
            let trimmed = dep_id.trim();
            if !trimmed.is_empty() && trimmed != task_id {
                stmt.execute(params![task_id, trimmed, now])?;
            }
        }
        Ok(())
    }

    pub fn get_all_task_dependencies(&self) -> Result<Vec<(String, String)>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT task_id, depends_on_task_id
             FROM task_dependencies
             ORDER BY created_at ASC, task_id ASC, depends_on_task_id ASC",
        )?;
        let rows =
            stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_task_dependency_ids(&self, task_id: &str) -> Result<Vec<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT depends_on_task_id
             FROM task_dependencies
             WHERE task_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![task_id], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn add_task_context_refs(
        &self,
        task_id: &str,
        refs: &[ContextSourceRef],
    ) -> Result<()> {
        if refs.is_empty() {
            return Ok(());
        }
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let mut stmt = conn.prepare(
            "INSERT OR IGNORE INTO task_context_refs (task_id, source_kind, source_id, created_at)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for src in refs {
            let trimmed = src.id.trim();
            if trimmed.is_empty() {
                continue;
            }
            if src.kind == ContextSourceKind::Task && trimmed == task_id {
                continue;
            }
            stmt.execute(params![task_id, src.kind.as_str(), trimmed, now])?;
        }
        Ok(())
    }

    pub fn list_task_context_refs(&self, task_id: &str) -> Result<Vec<ContextSourceRef>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT source_kind, source_id
             FROM task_context_refs
             WHERE task_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![task_id], |row| {
            let kind_raw: String = row.get(0)?;
            let id: String = row.get(1)?;
            Ok((kind_raw, id))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (kind_raw, id) = row?;
            if let Some(kind) = ContextSourceKind::from_str_opt(&kind_raw) {
                out.push(ContextSourceRef { kind, id });
            }
        }
        Ok(out)
    }

    pub fn list_task_status_map(&self) -> Result<HashMap<String, String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, status FROM tasks")?;
        let rows =
            stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut map = HashMap::new();
        for row in rows {
            let (id, status) = row?;
            map.insert(id, status);
        }
        Ok(map)
    }

    pub fn record_telemetry_run(&self, run: &TelemetryRun) -> Result<()> {
        let conn = self.lock_conn();
        migrations::record_telemetry_run(&conn, run)
    }

    pub fn record_mcp_tool_call(&self, call: &McpToolCallTelemetry) -> Result<()> {
        let conn = self.lock_conn();
        migrations::record_mcp_tool_call(&conn, call)
    }

    pub fn summarize_telemetry(&self, since_ms: Option<i64>) -> Result<TelemetrySummary> {
        let conn = self.lock_conn();
        migrations::summarize_telemetry(&conn, since_ms)
    }

    pub fn record_audit_log(
        &self,
        task_id: Option<&str>,
        action: &str,
        target: &str,
        decision: &str,
        detail: &str,
    ) -> Result<i64> {
        let conn = self.lock_conn();
        migrations::record_audit_log(&conn, task_id, action, target, decision, detail)
    }

    pub fn record_guardrail_audit(&self, entry: &AuditEntry) -> Result<()> {
        let conn = self.lock_conn();
        guardrails::record_audit_entry(&conn, entry)
    }

    pub fn export_diagnostics(
        &self,
        log_path: Option<&Path>,
        providers_json: &Value,
        output_dir: &Path,
    ) -> Result<DiagnosticExportResult> {
        let conn = self.lock_conn();
        diagnostics::export_diagnostic_bundle(&conn, log_path, providers_json, output_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project, Task};
    use crate::scheduler::MAX_CONCURRENCY;

    #[test]
    fn test_db_wave2_migrations_concurrency_recovery_dag_telemetry_and_sessions() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-db-w2-{}", uuid::Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        // 1. max_concurrent_workers hardware auto default + manual clamping (1..=24)
        let mut s = db.load_settings().unwrap();
        assert!(s.max_concurrent_workers_auto);
        assert_eq!(
            s.max_concurrent_workers,
            crate::system_profile::SystemProfile::current().recommended_max_concurrent_workers
        );
        s.max_concurrent_workers_auto = false;
        s.max_concurrent_workers = 99;
        db.save_settings(&s).unwrap();
        let loaded_high = db.load_settings().unwrap();
        assert!(!loaded_high.max_concurrent_workers_auto);
        assert_eq!(loaded_high.max_concurrent_workers, MAX_CONCURRENCY);
        s.max_concurrent_workers = 0;
        db.save_settings(&s).unwrap();
        assert_eq!(db.load_settings().unwrap().max_concurrent_workers, 1);
        s.max_concurrent_workers_auto = true;
        db.save_settings(&s).unwrap();
        let loaded_auto = db.load_settings().unwrap();
        assert!(loaded_auto.max_concurrent_workers_auto);
        assert_eq!(
            loaded_auto.max_concurrent_workers,
            crate::system_profile::SystemProfile::current().recommended_max_concurrent_workers
        );

        // 2. Project & Tasks for Recovery + DAG + Telemetry
        let proj = Project {
            id: "proj-w2".to_string(),
            name: "w2".to_string(),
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

        let make_task = |id: &str, status: &str| Task {
            id: id.to_string(),
            project_id: "proj-w2".to_string(),
            project_name: "w2".to_string(),
            title: id.to_string(),
            prompt: "prompt".to_string(),
            status: status.to_string(),
            mode: "turbo".to_string(),
            model: "gemini-4".to_string(),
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
            total_tokens: 1200,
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
        db.insert_task(&make_task("task-up", "running")).unwrap();
        db.insert_task(&make_task("task-down", "queued")).unwrap();
        db.add_task_dependencies("task-down", &["task-up".to_string()])
            .unwrap();
        assert_eq!(
            db.get_all_task_dependencies().unwrap(),
            vec![("task-down".to_string(), "task-up".to_string())]
        );

        // Recovery converges both running & queued tasks
        let rec = db.reconcile_interrupted_tasks(&HashSet::new()).unwrap();
        assert_eq!(rec.recovered_task_ids.len(), 2);
        assert_eq!(db.get_task("task-up").unwrap().unwrap().status, "stopped");
        assert_eq!(db.get_task("task-down").unwrap().unwrap().status, "stopped");

        // Telemetry roundtrip
        db.record_telemetry_run(&TelemetryRun {
            id: "run-1".to_string(),
            task_id: Some("task-up".to_string()),
            project_id: Some("proj-w2".to_string()),
            provider: "agy".to_string(),
            model: "gemini-4".to_string(),
            status: "done".to_string(),
            input_tokens: 500,
            output_tokens: 700,
            total_tokens: 1200,
            duration_ms: 3500,
            created_at: 2000,
            ..Default::default()
        })
        .unwrap();
        let summary = db.summarize_telemetry(None).unwrap();
        assert_eq!(summary.total_runs, 1);
        assert_eq!(summary.success_runs, 1);
        assert_eq!(summary.total_tokens, 1200);

        // Master sessions roundtrip
        let sess = db.create_master_session("架构重构", None).unwrap();
        assert_eq!(sess.title, "架构重构");
        assert_eq!(db.list_master_sessions(false).unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
