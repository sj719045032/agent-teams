use crate::diagnostics::{self, DiagnosticExportResult};
use crate::guardrails::{self, AuditEntry};
use crate::migrations::{self, MasterSession, TelemetryRun, TelemetrySummary};
use crate::models::{
    builtin_workspace_root, clamp_auto_orchestrator_hops, clamp_auto_verify_retries, data_dir,
    is_builtin_workspace_id, AppSettings, Attachment, AutonomyLevel, BacklogItem, BacklogPriority,
    BacklogStatus, DeliveryPolicy, MasterMessage, PendingContinuation, Project, ProjectRunbook,
    RunbookCommitStep, RunbookPrepareStep, Task, TaskEvent, Team, TeamMessage,
    VerificationReceipt, WorkflowFailurePolicy, WorkflowRun, WorkflowRunStatus, WorkflowStep,
    WorkflowStepKind, WorkflowStepStatus, BUILTIN_WORKSPACE_PROJECT_ID, PROJECT_KIND_USER,
    PROJECT_KIND_WORKSPACE,
};
use crate::recovery::{self, RecoveryReport};
use crate::scheduler::{MAX_CONCURRENCY, MIN_CONCURRENCY};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub struct Database {
    conn: Mutex<Connection>,
    workspace_root: PathBuf,
    worktrees_root: PathBuf,
    uses_primary_data_dir: bool,
}

/// Result of attempting to persist a Master user message with idempotency & dedup guards.
#[derive(Debug, Clone)]
pub enum MasterUserMessageInsertOutcome {
    /// Inserted a brand-new user message row.
    Inserted(MasterMessage),
    /// An identical `client_message_id` was already persisted; returns the existing assistant
    /// reply (if present) or existing user message so callers skip duplicate execution.
    DuplicateByClientId(MasterMessage),
    /// Identical content & attachments were already sent within the dedup window (or while
    /// Master is currently busy processing the same message); returns the existing message.
    DuplicateRecent(MasterMessage),
    /// Master is idle and the trailing message in the active session is already an unanswered
    /// `user` message with identical content & attachments (e.g. interrupted by a dev restart);
    /// reuses that user row without inserting a duplicate so the caller can execute the turn.
    ReusedPendingUser(MasterMessage),
}

fn normalized_attachment_id_list(attachments: &[Attachment]) -> Vec<String> {
    let mut ids: Vec<String> = attachments
        .iter()
        .map(|a| a.id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn master_user_payload_matches(existing: &MasterMessage, content: &str, att_ids: &[String]) -> bool {
    existing.role == "user"
        && existing.content.trim() == content.trim()
        && normalized_attachment_id_list(&existing.attachments) == att_ids
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecalledMasterMessageSnippet {
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecalledMasterSession {
    pub session_id: String,
    pub title: String,
    pub summary: String,
    pub message_count: i64,
    pub archived_at: i64,
    pub matched_snippets: Vec<RecalledMasterMessageSnippet>,
}

fn truncate_snippet(raw: &str, max_chars: usize) -> String {
    let cleaned = raw.trim();
    if cleaned.chars().count() <= max_chars {
        return cleaned.to_string();
    }
    let prefix: String = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", prefix)
}

impl Database {
    fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn open(db_path: PathBuf) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let app_data = data_dir();
        let db_parent_canon = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
        let app_data_canon = std::fs::canonicalize(&app_data).unwrap_or_else(|_| app_data.clone());
        let uses_primary_data_dir = db_parent_canon.as_deref() == Some(app_data_canon.as_path())
            && db_path.file_name().and_then(|n| n.to_str()) == Some("data.db");

        let (workspace_root, worktrees_root) = if uses_primary_data_dir {
            (builtin_workspace_root(), app_data.join("worktrees"))
        } else {
            (
                db_path.with_extension("workspace"),
                db_path.with_extension("worktrees"),
            )
        };
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            ",
        )?;

        migrations::run_migrations(&conn)?;
        guardrails::ensure_audit_table(&conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
            workspace_root,
            worktrees_root,
            uses_primary_data_dir,
        })
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn worktrees_root(&self) -> &Path {
        &self.worktrees_root
    }

    pub fn uses_primary_data_dir(&self) -> bool {
        self.uses_primary_data_dir
    }

    // ---------- Projects ----------

    fn map_project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
        let delivery_policy_raw: Option<String> = row.get(9).ok().flatten();
        let autonomy_override_raw: Option<String> = row.get(10).ok().flatten();
        Ok(Project {
            id: row.get(0)?,
            name: row.get(1)?,
            path: row.get(2)?,
            description: row.get(3)?,
            default_mode: row.get(4)?,
            init_script: row.get(5)?,
            default_instructions: row.get(6)?,
            kind: row
                .get::<_, Option<String>>(7)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| PROJECT_KIND_USER.to_string()),
            verify_command: row
                .get::<_, Option<String>>(8)
                .ok()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            delivery_policy: delivery_policy_raw
                .as_deref()
                .map(DeliveryPolicy::from_str_lossy)
                .unwrap_or_default(),
            autonomy_override: autonomy_override_raw
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(AutonomyLevel::from_str_lossy),
            created_at: row.get(11)?,
        })
    }

    /// Lists user-registered projects (excluding the built-in general workspace row).
    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, path, description, default_mode, init_script, default_instructions, kind,
                    verify_command, delivery_policy, autonomy_override, created_at
             FROM projects
             WHERE kind != 'workspace' AND id != ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![BUILTIN_WORKSPACE_PROJECT_ID], Self::map_project_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn get_project(&self, id: &str) -> Result<Option<Project>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, path, description, default_mode, init_script, default_instructions, kind,
                    verify_command, delivery_policy, autonomy_override, created_at
             FROM projects
             WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], Self::map_project_row)
            .optional()?)
    }

    pub fn find_project_by_name_or_id(&self, query: &str) -> Result<Option<Project>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, path, description, default_mode, init_script, default_instructions, kind,
                    verify_command, delivery_policy, autonomy_override, created_at
             FROM projects
             WHERE id = ?1 OR lower(name) = lower(?1) OR path = ?1
             ORDER BY CASE WHEN kind = 'workspace' THEN 1 ELSE 0 END ASC
             LIMIT 1",
        )?;
        Ok(stmt
            .query_row(params![query], Self::map_project_row)
            .optional()?)
    }

    /// Ensures the built-in general workspace directory and its single `projects` row exist.
    pub fn ensure_builtin_workspace(&self) -> Result<Project> {
        std::fs::create_dir_all(&self.workspace_root)?;
        let canonical = std::fs::canonicalize(&self.workspace_root)
            .unwrap_or_else(|_| self.workspace_root.clone());
        let path_str = canonical.to_string_lossy().to_string();
        let now = Utc::now().timestamp_millis();

        let existing = self.get_project(BUILTIN_WORKSPACE_PROJECT_ID)?;
        if let Some(mut proj) = existing {
            if proj.path != path_str || proj.kind != PROJECT_KIND_WORKSPACE {
                proj.path = path_str;
                proj.kind = PROJECT_KIND_WORKSPACE.to_string();
                self.upsert_project(&proj)?;
            }
            return Ok(proj);
        }

        let proj = Project {
            id: BUILTIN_WORKSPACE_PROJECT_ID.to_string(),
            name: "General".to_string(),
            path: path_str,
            description: "Built-in general workspace for tasks without a git repository"
                .to_string(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: PROJECT_KIND_WORKSPACE.to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        };
        self.upsert_project(&proj)?;
        Ok(proj)
    }

    /// Resolves a project query (ID / name / path) or falls back to the built-in general
    /// workspace when `query` is empty or explicitly refers to the general workspace.
    pub fn resolve_project_or_workspace(&self, query: &str) -> Result<Option<Project>> {
        let trimmed = query.trim();
        if trimmed.is_empty() || is_builtin_workspace_id(trimmed) {
            return Ok(Some(self.ensure_builtin_workspace()?));
        }
        if let Some(found) = self.find_project_by_name_or_id(trimmed)? {
            if found.is_builtin_workspace() {
                return Ok(Some(self.ensure_builtin_workspace()?));
            }
            return Ok(Some(found));
        }
        let lower = trimmed.to_ascii_lowercase();
        if matches!(lower.as_str(), "general" | "workspace" | "通用" | "通用工作区") {
            return Ok(Some(self.ensure_builtin_workspace()?));
        }
        Ok(None)
    }

    pub fn upsert_project(&self, p: &Project) -> Result<()> {
        let conn = self.lock_conn();
        let kind = if p.kind.trim().is_empty() {
            if is_builtin_workspace_id(&p.id) {
                PROJECT_KIND_WORKSPACE
            } else {
                PROJECT_KIND_USER
            }
        } else {
            p.kind.trim()
        };
        let verify_cmd = p
            .verify_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let delivery_policy = p.delivery_policy.as_str();
        let autonomy_override = p.autonomy_override.map(|a| a.as_str());
        conn.execute(
            "INSERT INTO projects (
                id, name, path, description, default_mode, init_script, default_instructions, kind,
                verify_command, delivery_policy, autonomy_override, created_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               path = excluded.path,
               description = excluded.description,
               default_mode = excluded.default_mode,
               init_script = excluded.init_script,
               default_instructions = excluded.default_instructions,
               kind = excluded.kind,
               verify_command = excluded.verify_command,
               delivery_policy = excluded.delivery_policy,
               autonomy_override = excluded.autonomy_override",
            params![
                p.id,
                p.name,
                p.path,
                p.description,
                p.default_mode,
                p.init_script,
                p.default_instructions,
                kind,
                verify_cmd,
                delivery_policy,
                autonomy_override,
                p.created_at
            ],
        )?;
        Ok(())
    }

    pub fn update_project_autonomy_config(
        &self,
        id: &str,
        verify_command: Option<&str>,
        delivery_policy: DeliveryPolicy,
        autonomy_override: Option<AutonomyLevel>,
    ) -> Result<bool> {
        let conn = self.lock_conn();
        let verify_cmd = verify_command.map(str::trim).filter(|s| !s.is_empty());
        let affected = conn.execute(
            "UPDATE projects
             SET verify_command = ?1, delivery_policy = ?2, autonomy_override = ?3
             WHERE id = ?4",
            params![
                verify_cmd,
                delivery_policy.as_str(),
                autonomy_override.map(|a| a.as_str()),
                id
            ],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_project(&self, id: &str) -> Result<()> {
        if is_builtin_workspace_id(id) {
            anyhow::bail!("内置通用工作区不可删除");
        }
        let conn = self.lock_conn();
        conn.execute("DELETE FROM projects WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---------- Tasks ----------

    fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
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
            latest_step_kind: row
                .get::<_, String>(28)
                .unwrap_or_else(|_| crate::models::default_step_kind()),
            verify_retries_used: row.get(29).unwrap_or(0),
            inherit_workdir_from: row.get(30).unwrap_or(None),
            workflow_run_id: row.get(31).unwrap_or(None),
            workflow_step_id: row.get(32).unwrap_or(None),
        })
    }

    pub fn insert_task(&self, t: &Task) -> Result<()> {
        let conn = self.lock_conn();
        let step_kind = if t.latest_step_kind.trim().is_empty() {
            crate::models::STEP_KIND_STEP
        } else {
            t.latest_step_kind.as_str()
        };
        conn.execute(
            "INSERT INTO tasks (
                id, project_id, title, prompt, status, mode, model, provider, isolation_type,
                workdir, branch_name, base_branch, agy_conversation_id,
                latest_step_text, final_summary, error_message, waiting_reason,
                total_tokens, diff_files_count, diff_additions, diff_deletions,
                last_activity_at, created_at, updated_at, team_id, member_name, pr_url, latest_step_kind,
                verify_retries_used, inherit_workdir_from, workflow_run_id, workflow_step_id
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25, ?26, ?27, ?28,
                ?29, ?30, ?31, ?32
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
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id
             FROM tasks t
             JOIN projects p ON p.id = t.project_id
             ORDER BY t.updated_at DESC"
        } else {
            "SELECT t.id, t.project_id, p.name, t.title, t.prompt, t.status, t.mode, t.model, t.provider, t.isolation_type,
                    t.workdir, t.branch_name, t.base_branch, t.agy_conversation_id,
                    t.latest_step_text, t.final_summary, t.error_message, t.waiting_reason,
                    t.total_tokens, t.diff_files_count, t.diff_additions, t.diff_deletions,
                    t.last_activity_at, t.created_at, t.updated_at, t.team_id, t.member_name, t.pr_url, t.latest_step_kind,
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id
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
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id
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
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id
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
                    t.verify_retries_used, t.inherit_workdir_from, t.workflow_run_id, t.workflow_step_id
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

    // ---------- Teams & Team Board Messages ----------

    fn map_team_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Team> {
        Ok(Team {
            id: row.get(0)?,
            title: row.get(1)?,
            goal: row.get(2)?,
            status: row.get(3)?,
            max_handoff_rounds: row.get(4)?,
            handoff_rounds_used: row.get(5)?,
            created_at: row.get(6)?,
            updated_at: row.get(7)?,
        })
    }

    pub fn insert_team(&self, team: &Team) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO teams (id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                team.id,
                team.title,
                team.goal,
                team.status,
                team.max_handoff_rounds,
                team.handoff_rounds_used,
                team.created_at,
                team.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_team(&self, team_id: &str) -> Result<Option<Team>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at
             FROM teams WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![team_id], Self::map_team_row)
            .optional()?)
    }

    pub fn list_teams(&self, limit: i64) -> Result<Vec<Team>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, goal, status, max_handoff_rounds, handoff_rounds_used, created_at, updated_at
             FROM teams ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.max(1)], Self::map_team_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn update_team_status(&self, team_id: &str, status: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status, now, team_id],
        )?;
        Ok(())
    }

    /// Compare-and-swap team status transition; returns `true` only if the row was in `expected_status`.
    pub fn update_team_status_if(
        &self,
        team_id: &str,
        expected_status: &str,
        new_status: &str,
    ) -> Result<bool> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let changed = conn.execute(
            "UPDATE teams SET status = ?1, updated_at = ?2 WHERE id = ?3 AND status = ?4",
            params![new_status, now, team_id, expected_status],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_team(&self, team_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM team_messages WHERE team_id = ?1", params![team_id])?;
        conn.execute("DELETE FROM teams WHERE id = ?1", params![team_id])?;
        Ok(())
    }

    /// Atomically increments `handoff_rounds_used` only while the team is `active`
    /// and strictly below `max_handoff_rounds`. Returns `Ok(Some((used, max)))` if incremented,
    /// or `Ok(None)` if the fuse was already reached or the team is no longer active.
    pub fn try_increment_team_handoff_rounds(&self, team_id: &str) -> Result<Option<(i64, i64)>> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let changed = conn.execute(
            "UPDATE teams
             SET handoff_rounds_used = handoff_rounds_used + 1, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND handoff_rounds_used < max_handoff_rounds",
            params![now, team_id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let pair: (i64, i64) = conn.query_row(
            "SELECT handoff_rounds_used, max_handoff_rounds FROM teams WHERE id = ?1",
            params![team_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Some(pair))
    }

    pub fn increment_team_handoff_rounds(&self, team_id: &str) -> Result<i64> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams SET handoff_rounds_used = handoff_rounds_used + 1, updated_at = ?1 WHERE id = ?2",
            params![now, team_id],
        )?;
        let used: i64 = conn.query_row(
            "SELECT handoff_rounds_used FROM teams WHERE id = ?1",
            params![team_id],
            |r| r.get(0),
        )?;
        Ok(used)
    }

    pub fn reset_team_handoff_rounds(&self, team_id: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE teams SET handoff_rounds_used = 0, status = 'active', updated_at = ?1 WHERE id = ?2",
            params![now, team_id],
        )?;
        Ok(())
    }

    pub fn append_team_message(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        mentions: &[String],
        content: &str,
        artifact_summary: &str,
    ) -> Result<TeamMessage> {
        self.append_team_message_with_attachments(
            team_id,
            sender_task_id,
            sender_name,
            mentions,
            content,
            artifact_summary,
            &[],
        )
    }

    pub fn append_team_message_with_attachments(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        mentions: &[String],
        content: &str,
        artifact_summary: &str,
        attachments: &[Attachment],
    ) -> Result<TeamMessage> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let mentions_json = serde_json::to_string(mentions).unwrap_or_else(|_| "[]".to_string());
        let attachments_json = serde_json::to_string(attachments)?;
        conn.execute(
            "INSERT INTO team_messages (team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                team_id,
                sender_task_id,
                sender_name,
                mentions_json,
                content,
                artifact_summary,
                attachments_json,
                now,
            ],
        )?;
        let seq = conn.last_insert_rowid();
        conn.execute(
            "UPDATE teams SET updated_at = ?1 WHERE id = ?2",
            params![now, team_id],
        )?;
        Ok(TeamMessage {
            seq,
            team_id: team_id.to_string(),
            sender_task_id: sender_task_id.map(str::to_string),
            sender_name: sender_name.to_string(),
            mentions: mentions.to_vec(),
            content: content.to_string(),
            artifact_summary: artifact_summary.to_string(),
            attachments: attachments.to_vec(),
            created_at: now,
        })
    }

    pub fn list_team_messages(
        &self,
        team_id: &str,
        since_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<TeamMessage>> {
        let conn = self.lock_conn();
        let lim = limit.clamp(1, 500);
        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<TeamMessage> {
            let m_raw: String = row.get(4)?;
            let mentions: Vec<String> = serde_json::from_str(&m_raw).unwrap_or_default();
            let att_raw: String = row.get(7).unwrap_or_else(|_| "[]".to_string());
            let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
            Ok(TeamMessage {
                seq: row.get(0)?,
                team_id: row.get(1)?,
                sender_task_id: row.get(2)?,
                sender_name: row.get(3)?,
                mentions,
                content: row.get(5)?,
                artifact_summary: row.get(6)?,
                attachments,
                created_at: row.get(8)?,
            })
        };

        if let Some(after) = since_seq {
            let mut stmt = conn.prepare(
                "SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at
                 FROM team_messages
                 WHERE team_id = ?1 AND seq > ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![team_id, after, lim], map_row)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        } else {
            let mut stmt = conn.prepare(
                "SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at
                 FROM (
                     SELECT seq, team_id, sender_task_id, sender_name, mentions_json, content, artifact_summary, attachments_json, created_at
                     FROM team_messages
                     WHERE team_id = ?1
                     ORDER BY seq DESC
                     LIMIT ?2
                 ) ORDER BY seq ASC",
            )?;
            let rows = stmt.query_map(params![team_id, lim], map_row)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        }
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

    pub fn update_all_projects_default_mode(&self, mode: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("UPDATE projects SET default_mode = ?1", params![mode])?;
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

    pub fn delete_task(&self, id: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---------- Task Events ----------

    pub fn append_task_event(
        &self,
        task_id: &str,
        event_type: &str,
        step_index: Option<i64>,
        step_type: Option<&str>,
        content: &str,
    ) -> Result<TaskEvent> {
        self.append_task_event_with_attachments(
            task_id,
            event_type,
            step_index,
            step_type,
            content,
            &[],
        )
    }

    pub fn append_task_event_with_attachments(
        &self,
        task_id: &str,
        event_type: &str,
        step_index: Option<i64>,
        step_type: Option<&str>,
        content: &str,
        attachments: &[Attachment],
    ) -> Result<TaskEvent> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let att_json = serde_json::to_string(attachments)?;
        conn.execute(
            "INSERT INTO task_events (task_id, event_type, step_index, step_type, content, attachments_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![task_id, event_type, step_index, step_type, content, att_json, now],
        )?;
        let id = conn.last_insert_rowid();
        Ok(TaskEvent {
            id,
            task_id: task_id.to_string(),
            event_type: event_type.to_string(),
            step_index,
            step_type: step_type.map(|s| s.to_string()),
            content: content.to_string(),
            attachments: attachments.to_vec(),
            created_at: now,
        })
    }

    pub fn list_task_events(&self, task_id: &str, limit: i64) -> Result<Vec<TaskEvent>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, event_type, step_index, step_type, content, attachments_json, created_at
             FROM (
                SELECT id, task_id, event_type, step_index, step_type, content, attachments_json, created_at
                FROM task_events
                WHERE task_id = ?1
                ORDER BY id DESC
                LIMIT ?2
             )
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![task_id, limit], |row| {
            let att_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
            let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
            Ok(TaskEvent {
                id: row.get(0)?,
                task_id: row.get(1)?,
                event_type: row.get(2)?,
                step_index: row.get(3)?,
                step_type: row.get(4)?,
                content: row.get(5)?,
                attachments,
                created_at: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------- Attachments ----------

    pub fn insert_attachment(&self, att: &Attachment) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT OR REPLACE INTO attachments (id, file_name, mime_type, storage_path, byte_size, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                att.id,
                att.file_name,
                att.mime_type,
                att.storage_path,
                att.byte_size,
                att.created_at
            ],
        )?;
        Ok(())
    }

    pub fn get_attachment(&self, id: &str) -> Result<Option<Attachment>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, file_name, mime_type, storage_path, byte_size, created_at
             FROM attachments WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], |row| {
                Ok(Attachment {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    mime_type: row.get(2)?,
                    storage_path: row.get(3)?,
                    byte_size: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .optional()?)
    }

    pub fn get_attachments_by_ids(&self, ids: &[String]) -> Result<Vec<Attachment>> {
        let mut out = Vec::new();
        for id in ids {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(att) = self.get_attachment(trimmed)? {
                out.push(att);
            }
        }
        Ok(out)
    }

    // ---------- Master Messages ----------

    fn map_master_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MasterMessage> {
        let related_raw: String = row.get(3)?;
        let related: Vec<String> = serde_json::from_str(&related_raw).unwrap_or_default();
        let att_raw: String = row.get(4).unwrap_or_else(|_| "[]".to_string());
        let attachments: Vec<Attachment> = serde_json::from_str(&att_raw).unwrap_or_default();
        let cards_raw: String = row.get(5).unwrap_or_else(|_| "[]".to_string());
        let ui_cards: Vec<serde_json::Value> = serde_json::from_str(&cards_raw).unwrap_or_default();
        let actions_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
        let next_actions: Vec<crate::directives::NextActionChip> =
            serde_json::from_str(&actions_raw).unwrap_or_default();
        Ok(MasterMessage {
            id: row.get(0)?,
            role: row.get(1)?,
            content: row.get(2)?,
            related_task_ids: related,
            attachments,
            ui_cards,
            next_actions,
            quoted_message_id: row.get(7)?,
            created_at: row.get(8)?,
        })
    }

    pub fn append_master_message(&self, msg: &MasterMessage) -> Result<()> {
        let active_session_id = self.get_setting("active_master_session_id")?;
        let conn = self.lock_conn();
        let related_json = serde_json::to_string(&msg.related_task_ids)?;
        let att_json = serde_json::to_string(&msg.attachments)?;
        let cards_json = serde_json::to_string(&msg.ui_cards)?;
        let actions_json = serde_json::to_string(&msg.next_actions)?;
        let quoted_id = msg
            .quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, session_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                msg.id,
                msg.role,
                msg.content,
                related_json,
                att_json,
                cards_json,
                actions_json,
                quoted_id,
                active_session_id,
                msg.created_at
            ],
        )?;
        Ok(())
    }

    /// Atomically persists a `user` Master message with:
    /// 1. Hard `client_message_id` idempotency (returns existing assistant reply or user message).
    /// 2. Trailing unanswered duplicate user message handling:
    ///    - If `master_is_busy`, returns `DuplicateRecent` without inserting or re-running.
    ///    - If idle (e.g. after a dev restart interrupted the previous turn), returns
    ///      `ReusedPendingUser` without inserting a second identical user bubble.
    /// 3. Short-window double-submit protection against an already-answered identical turn
    ///    within `recent_dedup_window_ms`.
    pub fn append_master_user_message_idempotent(
        &self,
        msg: &MasterMessage,
        client_message_id: Option<&str>,
        master_is_busy: bool,
        recent_dedup_window_ms: i64,
    ) -> Result<MasterUserMessageInsertOutcome> {
        let conn = self.lock_conn();
        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let active_sid_clean = active_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let clean_client_id = client_message_id
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // 1. Exact client_message_id idempotency check
        if let Some(cid) = clean_client_id {
            let existing_opt: Option<(i64, Option<String>, MasterMessage)> = conn
                .query_row(
                    "SELECT rowid, session_id, id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                     FROM master_messages
                     WHERE client_message_id = ?1
                     LIMIT 1",
                    params![cid],
                    |row| {
                        let related_raw: String = row.get(5)?;
                        let related: Vec<String> =
                            serde_json::from_str(&related_raw).unwrap_or_default();
                        let att_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
                        let attachments: Vec<Attachment> =
                            serde_json::from_str(&att_raw).unwrap_or_default();
                        let cards_raw: String = row.get(7).unwrap_or_else(|_| "[]".to_string());
                        let ui_cards: Vec<serde_json::Value> =
                            serde_json::from_str(&cards_raw).unwrap_or_default();
                        let actions_raw: String = row.get(8).unwrap_or_else(|_| "[]".to_string());
                        let next_actions: Vec<crate::directives::NextActionChip> =
                            serde_json::from_str(&actions_raw).unwrap_or_default();
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            MasterMessage {
                                id: row.get(2)?,
                                role: row.get(3)?,
                                content: row.get(4)?,
                                related_task_ids: related,
                                attachments,
                                ui_cards,
                                next_actions,
                                quoted_message_id: row.get(9)?,
                                created_at: row.get(10)?,
                            },
                        ))
                    },
                )
                .optional()?;

            if let Some((user_rowid, user_sid, existing_user)) = existing_opt {
                let next_msg: Option<MasterMessage> = if let Some(sid) =
                    user_sid.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    conn.query_row(
                        "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                         FROM master_messages
                         WHERE session_id = ?1 AND rowid > ?2
                         ORDER BY rowid ASC
                         LIMIT 1",
                        params![sid, user_rowid],
                        Self::map_master_message_row,
                    )
                    .optional()?
                } else {
                    conn.query_row(
                        "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                         FROM master_messages
                         WHERE session_id IS NULL AND rowid > ?1
                         ORDER BY rowid ASC
                         LIMIT 1",
                        params![user_rowid],
                        Self::map_master_message_row,
                    )
                    .optional()?
                };

                if let Some(reply) = next_msg.filter(|m| m.role == "assistant") {
                    return Ok(MasterUserMessageInsertOutcome::DuplicateByClientId(reply));
                }
                return Ok(MasterUserMessageInsertOutcome::DuplicateByClientId(
                    existing_user,
                ));
            }
        }

        // 2. Inspect latest 2 messages in active session for content/attachment dedup
        let target_att_ids = normalized_attachment_id_list(&msg.attachments);
        let recent_msgs: Vec<MasterMessage> = if let Some(sid) = active_sid_clean {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 WHERE session_id = ?1
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 2",
            )?;
            let rows = stmt.query_map(params![sid], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 2",
            )?;
            let rows = stmt.query_map([], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        if let Some(latest) = recent_msgs.first() {
            // Case 2A: trailing unanswered identical user message
            if master_user_payload_matches(latest, &msg.content, &target_att_ids) {
                if master_is_busy {
                    return Ok(MasterUserMessageInsertOutcome::DuplicateRecent(
                        latest.clone(),
                    ));
                }
                if let Some(cid) = clean_client_id {
                    let _ = conn.execute(
                        "UPDATE master_messages
                         SET client_message_id = ?1
                         WHERE id = ?2 AND (client_message_id IS NULL OR TRIM(client_message_id) = '')",
                        params![cid, latest.id],
                    );
                }
                return Ok(MasterUserMessageInsertOutcome::ReusedPendingUser(
                    latest.clone(),
                ));
            }

            // Case 2B: just-answered identical turn within short double-submit window
            if latest.role == "assistant" {
                if let Some(prev) = recent_msgs.get(1) {
                    if master_user_payload_matches(prev, &msg.content, &target_att_ids)
                        && (msg.created_at - prev.created_at).abs() <= recent_dedup_window_ms
                    {
                        return Ok(MasterUserMessageInsertOutcome::DuplicateRecent(
                            latest.clone(),
                        ));
                    }
                }
            }
        }

        // 3. Insert fresh user message
        let related_json = serde_json::to_string(&msg.related_task_ids)?;
        let att_json = serde_json::to_string(&msg.attachments)?;
        let cards_json = serde_json::to_string(&msg.ui_cards)?;
        let actions_json = serde_json::to_string(&msg.next_actions)?;
        let quoted_id = msg
            .quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, session_id, client_message_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                msg.id,
                msg.role,
                msg.content,
                related_json,
                att_json,
                cards_json,
                actions_json,
                quoted_id,
                active_session_id,
                clean_client_id,
                msg.created_at
            ],
        )?;
        Ok(MasterUserMessageInsertOutcome::Inserted(msg.clone()))
    }

    pub fn find_latest_matching_master_user_message(
        &self,
        content: &str,
        attachments: &[Attachment],
        client_message_id: Option<&str>,
    ) -> Result<Option<MasterMessage>> {
        let conn = self.lock_conn();
        if let Some(cid) = client_message_id.map(str::trim).filter(|s| !s.is_empty()) {
            let found = conn
                .query_row(
                    "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                     FROM master_messages
                     WHERE client_message_id = ?1
                     LIMIT 1",
                    params![cid],
                    Self::map_master_message_row,
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }

        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let active_sid_clean = active_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let target_att_ids = normalized_attachment_id_list(attachments);

        let recent: Vec<MasterMessage> = if let Some(sid) = active_sid_clean {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 WHERE session_id = ?1 AND role = 'user'
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 5",
            )?;
            let rows = stmt.query_map(params![sid], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM master_messages
                 WHERE role = 'user'
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 5",
            )?;
            let rows = stmt.query_map([], Self::map_master_message_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        Ok(recent
            .into_iter()
            .find(|m| master_user_payload_matches(m, content, &target_att_ids)))
    }

    /// Updates the latest message in place if it is already a `system_event` covering the same
    /// task(s), avoiding stacked duplicate background reports when a task is retried repeatedly.
    /// Executes atomically under a single DB lock.
    /// Returns `Ok(true)` when updated in place, `Ok(false)` when appended as a new message.
    pub fn upsert_or_append_system_event(&self, msg: &MasterMessage) -> Result<bool> {
        let conn = self.lock_conn();
        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let active_sid_clean = active_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if msg.role == "system_event" && !msg.related_task_ids.is_empty() {
            let latest_opt: Option<(String, String, String)> = if let Some(sid) = active_sid_clean {
                conn.query_row(
                    "SELECT id, role, related_task_ids
                     FROM master_messages
                     WHERE session_id = ?1
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 1",
                    params![sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            } else {
                conn.query_row(
                    "SELECT id, role, related_task_ids
                     FROM master_messages
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            };

            if let Some((latest_id, latest_role, related_raw)) = latest_opt {
                let latest_related: Vec<String> =
                    serde_json::from_str(&related_raw).unwrap_or_default();
                let all_covered = latest_role == "system_event"
                    && msg
                        .related_task_ids
                        .iter()
                        .all(|id| latest_related.contains(id));
                if all_covered {
                    let cards_json = serde_json::to_string(&msg.ui_cards)?;
                    let actions_json = serde_json::to_string(&msg.next_actions)?;
                    conn.execute(
                        "UPDATE master_messages
                         SET content = ?1, ui_cards_json = ?2, next_actions_json = ?3, created_at = ?4
                         WHERE id = ?5",
                        params![msg.content, cards_json, actions_json, msg.created_at, latest_id],
                    )?;
                    return Ok(true);
                }
            }
        }

        let related_json = serde_json::to_string(&msg.related_task_ids)?;
        let att_json = serde_json::to_string(&msg.attachments)?;
        let cards_json = serde_json::to_string(&msg.ui_cards)?;
        let actions_json = serde_json::to_string(&msg.next_actions)?;
        let quoted_id = msg
            .quoted_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, session_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                msg.id,
                msg.role,
                msg.content,
                related_json,
                att_json,
                cards_json,
                actions_json,
                quoted_id,
                active_session_id,
                msg.created_at
            ],
        )?;
        Ok(false)
    }

    pub fn list_master_messages(&self, limit: i64) -> Result<Vec<MasterMessage>> {
        let conn = self.lock_conn();
        let active_session_id: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(sid) = active_session_id.filter(|s| !s.trim().is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                 FROM (
                   SELECT rowid AS _rid, id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
                   FROM master_messages
                   WHERE session_id = ?1
                   ORDER BY created_at DESC, rowid DESC
                   LIMIT ?2
                 )
                 ORDER BY created_at ASC, _rid ASC",
            )?;
            let rows = stmt.query_map(params![sid, limit], Self::map_master_message_row)?;
            return Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?);
        }

        let mut stmt = conn.prepare(
            "SELECT id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
             FROM (
               SELECT rowid AS _rid, id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, quoted_message_id, created_at
               FROM master_messages
               ORDER BY created_at DESC, rowid DESC
               LIMIT ?1
             )
             ORDER BY created_at ASC, _rid ASC",
        )?;
        let rows = stmt.query_map(params![limit], Self::map_master_message_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn clear_master_messages(&self) -> Result<()> {
        let active_session_id = self.get_setting("active_master_session_id")?;
        let conn = self.lock_conn();
        if let Some(sid) = active_session_id.filter(|s| !s.trim().is_empty()) {
            conn.execute(
                "DELETE FROM master_messages WHERE session_id = ?1",
                params![sid],
            )?;
        } else {
            conn.execute("DELETE FROM master_messages", [])?;
        }
        Ok(())
    }

    // ---------- Wave 2: Recovery, DAG, Telemetry, Audit, Sessions & Diagnostics ----------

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
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_task_status_map(&self) -> Result<HashMap<String, String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, status FROM tasks")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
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

    pub fn list_master_sessions(&self, include_archived: bool) -> Result<Vec<MasterSession>> {
        let conn = self.lock_conn();
        migrations::list_master_sessions(&conn, include_archived)
    }

    pub fn create_master_session(
        &self,
        title: &str,
        conversation_id: Option<&str>,
    ) -> Result<MasterSession> {
        let conn = self.lock_conn();
        migrations::create_master_session(&conn, title, conversation_id)
    }

    pub fn get_master_session(&self, id: &str) -> Result<Option<MasterSession>> {
        let conn = self.lock_conn();
        migrations::get_master_session(&conn, id)
    }

    pub fn assign_unscoped_messages_to_session(&self, session_id: &str) -> Result<usize> {
        let conn = self.lock_conn();
        migrations::assign_unscoped_messages_to_session(&conn, session_id)
    }

    pub fn update_master_session_conversation_id(
        &self,
        session_id: &str,
        conversation_id: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE master_sessions SET conversation_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![conversation_id, now, session_id],
        )?;
        Ok(())
    }

    /// Archives the current active Master session (with an auto-derived title and distilled
    /// summary) WITHOUT deleting its messages, and atomically switches `active_master_session_id`
    /// to a brand-new empty session so the UI canvas clears cleanly while history remains
    /// recallable on demand.
    ///
    /// Returns `Ok(None)` when the active session has zero messages (idempotent no-op).
    pub fn archive_active_master_session(
        &self,
        title: &str,
        summary: &str,
        conversation_id: Option<&str>,
    ) -> Result<Option<MasterSession>> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();

        let active_sid: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let msg_count: i64 = if let Some(ref sid) = active_sid {
            conn.query_row(
                "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
                params![sid],
                |r| r.get(0),
            )?
        } else {
            conn.query_row(
                "SELECT COUNT(*) FROM master_messages WHERE session_id IS NULL OR TRIM(session_id) = ''",
                [],
                |r| r.get(0),
            )?
        };

        if msg_count == 0 {
            return Ok(None);
        }

        let clean_title = title.trim();
        let effective_title = if clean_title.is_empty() {
            "历史会话"
        } else {
            clean_title
        };
        let clean_summary = summary.trim();

        let archived_session_id = if let Some(ref sid) = active_sid {
            if migrations::get_master_session(&conn, sid)?.is_some() {
                conn.execute(
                    "UPDATE master_sessions
                     SET title = ?1, summary = ?2, conversation_id = COALESCE(?3, conversation_id), archived = 1, updated_at = ?4
                     WHERE id = ?5",
                    params![effective_title, clean_summary, conversation_id, now, sid],
                )?;
                sid.clone()
            } else {
                let created =
                    migrations::create_master_session(&conn, effective_title, conversation_id)?;
                conn.execute(
                    "UPDATE master_messages SET session_id = ?1 WHERE session_id = ?2 OR session_id IS NULL",
                    params![created.id, sid],
                )?;
                conn.execute(
                    "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                    params![clean_summary, now, created.id],
                )?;
                created.id
            }
        } else {
            let created =
                migrations::create_master_session(&conn, effective_title, conversation_id)?;
            migrations::assign_unscoped_messages_to_session(&conn, &created.id)?;
            conn.execute(
                "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                params![clean_summary, now, created.id],
            )?;
            created.id
        };

        // Create a fresh active session and point `active_master_session_id` to it
        let next_active = migrations::create_master_session(&conn, "当前会话", None)?;
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('active_master_session_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![next_active.id],
        )?;

        migrations::get_master_session(&conn, &archived_session_id)
    }

    /// Restores a previously archived Master session back onto the active single-canvas UI
    /// without losing the outgoing session's messages (archives the outgoing session if non-empty).
    /// Supports exact session ID or unique prefix (>= 6 chars).
    pub fn restore_archived_master_session(
        &self,
        session_id: &str,
        outgoing_title: &str,
        outgoing_summary: &str,
        outgoing_conversation_id: Option<&str>,
    ) -> Result<(MasterSession, i64)> {
        let trimmed = session_id.trim();
        if trimmed.is_empty() {
            return Err(anyhow::anyhow!("请提供要恢复的历史会话 ID"));
        }

        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();

        // Resolve exact session ID or unique prefix (>= 6 chars)
        let target_session = if let Some(exact) = migrations::get_master_session(&conn, trimmed)? {
            exact
        } else if trimmed.len() >= 6 {
            let mut stmt = conn.prepare(
                "SELECT id, title, summary, conversation_id, archived, created_at, updated_at
                 FROM master_sessions
                 WHERE id LIKE ?1
                 ORDER BY updated_at DESC
                 LIMIT 5",
            )?;
            let prefix_pat = format!("{}%", trimmed);
            let matches: Vec<MasterSession> = stmt
                .query_map(params![prefix_pat], |row| {
                    Ok(MasterSession {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        summary: row.get(2)?,
                        conversation_id: row.get(3)?,
                        archived: row.get::<_, i64>(4)? != 0,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            match matches.len() {
                0 => return Err(anyhow::anyhow!("找不到历史会话: {}", trimmed)),
                1 => matches.into_iter().next().unwrap(),
                _ => {
                    return Err(anyhow::anyhow!(
                        "历史会话 ID 前缀 '{}' 匹配多条记录，请使用完整 ID",
                        trimmed
                    ))
                }
            }
        } else {
            return Err(anyhow::anyhow!("找不到历史会话: {}", trimmed));
        };

        let active_sid: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // Archive the outgoing active session if it differs from target and has messages
        if active_sid.as_deref() != Some(target_session.id.as_str()) {
            let out_msg_count: i64 = if let Some(ref sid) = active_sid {
                conn.query_row(
                    "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
                    params![sid],
                    |r| r.get(0),
                )?
            } else {
                conn.query_row(
                    "SELECT COUNT(*) FROM master_messages WHERE session_id IS NULL OR TRIM(session_id) = ''",
                    [],
                    |r| r.get(0),
                )?
            };

            if out_msg_count > 0 {
                let clean_title = outgoing_title.trim();
                let effective_title = if clean_title.is_empty() {
                    "历史会话"
                } else {
                    clean_title
                };
                let clean_summary = outgoing_summary.trim();
                if let Some(ref sid) = active_sid {
                    if migrations::get_master_session(&conn, sid)?.is_some() {
                        conn.execute(
                            "UPDATE master_sessions
                             SET title = ?1, summary = ?2, conversation_id = COALESCE(?3, conversation_id), archived = 1, updated_at = ?4
                             WHERE id = ?5",
                            params![effective_title, clean_summary, outgoing_conversation_id, now, sid],
                        )?;
                    } else {
                        let created = migrations::create_master_session(
                            &conn,
                            effective_title,
                            outgoing_conversation_id,
                        )?;
                        conn.execute(
                            "UPDATE master_messages SET session_id = ?1 WHERE session_id = ?2 OR session_id IS NULL",
                            params![created.id, sid],
                        )?;
                        conn.execute(
                            "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                            params![clean_summary, now, created.id],
                        )?;
                    }
                } else {
                    let created = migrations::create_master_session(
                        &conn,
                        effective_title,
                        outgoing_conversation_id,
                    )?;
                    migrations::assign_unscoped_messages_to_session(&conn, &created.id)?;
                    conn.execute(
                        "UPDATE master_sessions SET summary = ?1, archived = 1, updated_at = ?2 WHERE id = ?3",
                        params![clean_summary, now, created.id],
                    )?;
                }
            }
        }

        // Unarchive & activate target session
        conn.execute(
            "UPDATE master_sessions SET archived = 0, updated_at = ?1 WHERE id = ?2",
            params![now, target_session.id],
        )?;
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('active_master_session_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![target_session.id],
        )?;

        let msg_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
            params![target_session.id],
            |r| r.get(0),
        )?;
        let restored = migrations::get_master_session(&conn, &target_session.id)?
            .ok_or_else(|| anyhow::anyhow!("恢复会话后读取失败: {}", target_session.id))?;
        Ok((restored, msg_count))
    }

    /// Recalls archived Master sessions on demand by optional keyword query (supports
    /// space-separated multi-term case-insensitive search across title, summary, and
    /// archived message content). When `query` is omitted/empty, returns the most recently
    /// archived sessions with their distilled summaries.
    pub fn recall_archived_master_sessions(
        &self,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RecalledMasterSession>> {
        let cap = limit.clamp(1, 10);
        let terms: Vec<String> = query
            .unwrap_or("")
            .split_whitespace()
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .take(8)
            .collect();

        let conn = self.lock_conn();
        let active_sid: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'active_master_session_id'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut stmt = conn.prepare(
            "SELECT id, title, summary, updated_at
             FROM master_sessions
             WHERE archived = 1
             ORDER BY updated_at DESC, id ASC
             LIMIT 60",
        )?;
        let raw_sessions: Vec<(String, String, String, i64)> = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut scored: Vec<(usize, i64, RecalledMasterSession)> = Vec::new();

        for (sid, title, summary, archived_at) in raw_sessions {
            if active_sid.as_deref() == Some(sid.as_str()) {
                continue;
            }
            let message_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM master_messages WHERE session_id = ?1",
                params![sid],
                |r| r.get(0),
            )?;
            if message_count == 0 && summary.trim().is_empty() {
                continue;
            }

            let mut msg_stmt = conn.prepare(
                "SELECT role, content, created_at
                 FROM master_messages
                 WHERE session_id = ?1
                 ORDER BY created_at ASC, rowid ASC
                 LIMIT 200",
            )?;
            let msgs: Vec<(String, String, i64)> = msg_stmt
                .query_map(params![sid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;

            if terms.is_empty() {
                // Recent overview mode: attach up to 2 concise user/assistant highlights
                let snippets: Vec<RecalledMasterMessageSnippet> = msgs
                    .iter()
                    .rev()
                    .filter(|(role, content, _)| {
                        role != "system_event" && !content.trim().is_empty()
                    })
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .map(|(role, content, ts)| RecalledMasterMessageSnippet {
                        role: role.clone(),
                        content: truncate_snippet(content, 240),
                        created_at: *ts,
                    })
                    .collect();

                scored.push((
                    1,
                    archived_at,
                    RecalledMasterSession {
                        session_id: sid,
                        title,
                        summary: truncate_snippet(&summary, 600),
                        message_count,
                        archived_at,
                        matched_snippets: snippets,
                    },
                ));
                continue;
            }

            let title_lower = title.to_ascii_lowercase();
            let summary_lower = summary.to_ascii_lowercase();
            let mut session_score = 0usize;
            for term in &terms {
                if title_lower.contains(term) {
                    session_score += 4;
                }
                if summary_lower.contains(term) {
                    session_score += 2;
                }
            }

            let mut matched_msgs: Vec<(usize, RecalledMasterMessageSnippet)> = Vec::new();
            for (role, content, ts) in &msgs {
                let c_lower = content.to_ascii_lowercase();
                let mut hits = 0usize;
                for term in &terms {
                    if c_lower.contains(term) {
                        hits += 1;
                    }
                }
                if hits > 0 {
                    session_score += hits;
                    matched_msgs.push((
                        hits,
                        RecalledMasterMessageSnippet {
                            role: role.clone(),
                            content: truncate_snippet(content, 360),
                            created_at: *ts,
                        },
                    ));
                }
            }

            if session_score == 0 {
                continue;
            }

            // Keep up to 4 most relevant (then most recent) snippets in chronological order
            matched_msgs.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.created_at.cmp(&a.1.created_at))
            });
            let mut top_snippets: Vec<RecalledMasterMessageSnippet> = matched_msgs
                .into_iter()
                .take(4)
                .map(|(_, s)| s)
                .collect();
            top_snippets.sort_by_key(|s| s.created_at);

            scored.push((
                session_score,
                archived_at,
                RecalledMasterSession {
                    session_id: sid,
                    title,
                    summary: truncate_snippet(&summary, 600),
                    message_count,
                    archived_at,
                    matched_snippets: top_snippets,
                },
            ));
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        Ok(scored.into_iter().take(cap).map(|(_, _, s)| s).collect())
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

    // ---------- Settings ----------

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock_conn();
        Ok(conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn load_settings(&self) -> Result<AppSettings> {
        let kv: std::collections::HashMap<String, String> = {
            let conn = self.lock_conn();
            let mut stmt = conn.prepare("SELECT key, value FROM app_settings")?;
            let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
            let mut map = std::collections::HashMap::new();
            for item in rows {
                let (k, v) = item?;
                map.insert(k, v);
            }
            map
        };

        let mut s = AppSettings::default();
        if let Some(v) = kv.get("master_conversation_id") {
            if !v.is_empty() {
                s.master_conversation_id = Some(v.clone());
            }
        }
        if let Some(v) = kv.get("stall_timeout_minutes") {
            if let Ok(n) = v.parse::<i64>() {
                s.stall_timeout_minutes = n.max(1);
            }
        }
        if let Some(v) = kv.get("notifications_enabled") {
            s.notifications_enabled = v != "false";
        }
        if let Some(v) = kv.get("auto_resume_interrupted") {
            s.auto_resume_interrupted = v == "true";
        }
        if let Some(v) = kv.get("ide_command") {
            if !v.is_empty() {
                s.ide_command = v.clone();
            }
        }
        if let Some(v) = kv.get("terminal_command") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                s.terminal_command = trimmed.to_string();
            }
        }
        if let Some(v) = kv.get("agy_path") {
            if !v.is_empty() {
                s.agy_path = v.clone();
            }
        }
        if let Some(v) = kv.get("default_worker_mode") {
            if !v.is_empty() {
                s.default_worker_mode = crate::models::normalize_mode(v).to_string();
            }
        }
        let stored_master_model = kv.get("master_model").cloned();
        if let Some(v) = stored_master_model.clone() {
            s.master_model = v;
        }
        if let Some(v) = kv.get("worker_model") {
            s.worker_model = v.clone();
        }
        if let Some(v) = kv.get("language") {
            if !v.trim().is_empty() {
                s.language = crate::i18n::normalize_locale(v).as_code().to_string();
            }
        }
        if let Some(v) = kv.get("default_worker_provider") {
            if !v.trim().is_empty() {
                s.default_worker_provider = crate::models::normalize_provider_id(v);
            }
        }
        if let Some(v) = kv.get("master_provider") {
            if !v.trim().is_empty() {
                s.master_provider = crate::models::normalize_provider_id(v);
            }
        }
        if s.master_provider != "agy" && stored_master_model.is_none() {
            s.master_model.clear();
        }
        if let Some(v) = kv.get("provider_paths") {
            if let Ok(map) = serde_json::from_str::<std::collections::HashMap<String, String>>(v) {
                s.provider_paths = map;
            }
        }
        if let Some(v) = kv.get("max_concurrent_workers") {
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                s.max_concurrent_workers_auto = true;
                s.max_concurrent_workers =
                    crate::system_profile::SystemProfile::current()
                        .recommended_max_concurrent_workers;
            } else if let Ok(n) = trimmed.parse::<usize>() {
                s.max_concurrent_workers_auto = false;
                s.max_concurrent_workers = n.clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
            }
        } else {
            s.max_concurrent_workers_auto = true;
            s.max_concurrent_workers =
                crate::system_profile::SystemProfile::current().recommended_max_concurrent_workers;
        }
        if let Some(v) = kv.get("default_autonomy_level") {
            if !v.trim().is_empty() {
                s.default_autonomy_level = AutonomyLevel::from_str_lossy(v);
            }
        }
        if let Some(v) = kv.get("max_auto_verify_retries") {
            if let Ok(n) = v.trim().parse::<u8>() {
                s.max_auto_verify_retries = clamp_auto_verify_retries(n);
            }
        }
        if let Some(v) = kv.get("max_auto_orchestrator_hops") {
            if let Ok(n) = v.trim().parse::<u8>() {
                s.max_auto_orchestrator_hops = clamp_auto_orchestrator_hops(n);
            }
        }
        if let Some(v) = kv.get("auto_settle_stalled_tools") {
            s.auto_settle_stalled_tools = v.trim() != "false";
        }
        Ok(s)
    }

    pub fn save_settings(&self, s: &AppSettings) -> Result<()> {
        let paths_json = serde_json::to_string(&s.provider_paths)?;
        let max_workers_value = if s.max_concurrent_workers_auto {
            "auto".to_string()
        } else {
            s.max_concurrent_workers
                .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY)
                .to_string()
        };
        let default_mode = crate::models::normalize_mode(&s.default_worker_mode).to_string();
        let lang = crate::i18n::normalize_locale(&s.language)
            .as_code()
            .to_string();
        let terminal_command = {
            let trimmed = s.terminal_command.trim();
            if trimmed.is_empty() {
                crate::models::default_terminal_command_val()
            } else {
                trimmed.to_string()
            }
        };
        let default_worker_provider =
            crate::models::normalize_provider_id(&s.default_worker_provider);
        let master_provider = crate::models::normalize_provider_id(&s.master_provider);
        let default_autonomy_level = s.default_autonomy_level.as_str().to_string();
        let max_auto_verify_retries = clamp_auto_verify_retries(s.max_auto_verify_retries).to_string();
        let max_auto_orchestrator_hops =
            clamp_auto_orchestrator_hops(s.max_auto_orchestrator_hops).to_string();
        let auto_settle_stalled_tools = if s.auto_settle_stalled_tools {
            "true"
        } else {
            "false"
        }
        .to_string();

        let conn = self.lock_conn();
        conn.execute_batch("SAVEPOINT save_settings_sp;")?;
        let res: Result<()> = (|| {
            let mut upsert = conn.prepare(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )?;
            match &s.master_conversation_id {
                Some(cid) if !cid.is_empty() => {
                    upsert.execute(params!["master_conversation_id", cid])?;
                }
                _ => {
                    conn.execute(
                        "DELETE FROM app_settings WHERE key = 'master_conversation_id'",
                        [],
                    )?;
                }
            }
            let pairs: [(&str, String); 18] = [
                ("stall_timeout_minutes", s.stall_timeout_minutes.to_string()),
                (
                    "notifications_enabled",
                    if s.notifications_enabled {
                        "true"
                    } else {
                        "false"
                    }
                    .to_string(),
                ),
                (
                    "auto_resume_interrupted",
                    if s.auto_resume_interrupted {
                        "true"
                    } else {
                        "false"
                    }
                    .to_string(),
                ),
                ("ide_command", s.ide_command.clone()),
                ("terminal_command", terminal_command),
                ("agy_path", s.agy_path.clone()),
                ("default_worker_mode", default_mode),
                ("master_model", s.master_model.clone()),
                ("worker_model", s.worker_model.clone()),
                ("language", lang),
                ("default_worker_provider", default_worker_provider),
                ("master_provider", master_provider),
                ("provider_paths", paths_json),
                ("max_concurrent_workers", max_workers_value),
                ("default_autonomy_level", default_autonomy_level),
                ("max_auto_verify_retries", max_auto_verify_retries),
                ("max_auto_orchestrator_hops", max_auto_orchestrator_hops),
                ("auto_settle_stalled_tools", auto_settle_stalled_tools),
            ];
            for (k, v) in pairs {
                upsert.execute(params![k, v])?;
            }
            Ok(())
        })();

        match res {
            Ok(()) => {
                conn.execute_batch("RELEASE SAVEPOINT save_settings_sp;")?;
                Ok(())
            }
            Err(e) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT save_settings_sp; RELEASE SAVEPOINT save_settings_sp;",
                );
                Err(e)
            }
        }
    }

    // ---------- Verification Receipts ----------

    fn map_verification_receipt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<VerificationReceipt> {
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
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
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
        let mut runs: Vec<WorkflowRun> = if let Some(pid) =
            project_id.map(str::trim).filter(|s| !s.is_empty())
        {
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

    // ---------- Project Runbooks ----------

    fn map_project_runbook_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRunbook> {
        let prepare_raw: String = row.get(4)?;
        let commit_raw: String = row.get(5)?;
        let prepare_steps: Vec<RunbookPrepareStep> =
            serde_json::from_str(&prepare_raw).unwrap_or_default();
        let commit_step: RunbookCommitStep =
            serde_json::from_str(&commit_raw).unwrap_or_else(|_| RunbookCommitStep {
                name: String::new(),
                command: String::new(),
                description: String::new(),
                irreversible: true,
            });
        Ok(ProjectRunbook {
            id: row.get(0)?,
            project_id: row.get(1)?,
            name: row.get(2)?,
            description: row.get(3)?,
            prepare_steps,
            commit_step,
            authorized_by_user: row.get::<_, i64>(6)? != 0,
            authorized_at: row.get(7)?,
            source_path: row.get(8)?,
            created_at: row.get(9)?,
            updated_at: row.get(10)?,
        })
    }

    pub fn upsert_project_runbook(&self, runbook: &ProjectRunbook) -> Result<()> {
        let conn = self.lock_conn();
        let prepare_json = serde_json::to_string(&runbook.prepare_steps)?;
        let commit_json = serde_json::to_string(&runbook.commit_step)?;
        conn.execute(
            "INSERT INTO project_runbooks (
                id, project_id, name, description, prepare_steps_json, commit_step_json,
                authorized_by_user, authorized_at, source_path, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               description = excluded.description,
               prepare_steps_json = excluded.prepare_steps_json,
               commit_step_json = excluded.commit_step_json,
               authorized_by_user = excluded.authorized_by_user,
               authorized_at = excluded.authorized_at,
               source_path = excluded.source_path,
               updated_at = excluded.updated_at",
            params![
                runbook.id,
                runbook.project_id,
                runbook.name,
                runbook.description,
                prepare_json,
                commit_json,
                if runbook.authorized_by_user { 1_i64 } else { 0_i64 },
                runbook.authorized_at,
                runbook.source_path,
                runbook.created_at,
                runbook.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_project_runbooks(&self, project_id: &str) -> Result<Vec<ProjectRunbook>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, name, description, prepare_steps_json, commit_step_json,
                    authorized_by_user, authorized_at, source_path, created_at, updated_at
             FROM project_runbooks
             WHERE project_id = ?1
             ORDER BY updated_at DESC, name ASC",
        )?;
        let rows = stmt.query_map(params![project_id], Self::map_project_runbook_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn get_project_runbook(&self, id: &str) -> Result<Option<ProjectRunbook>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, name, description, prepare_steps_json, commit_step_json,
                    authorized_by_user, authorized_at, source_path, created_at, updated_at
             FROM project_runbooks
             WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], Self::map_project_runbook_row)
            .optional()?)
    }

    pub fn set_runbook_authorization(&self, id: &str, authorized: bool) -> Result<bool> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let authorized_at: Option<i64> = if authorized { Some(now) } else { None };
        let affected = conn.execute(
            "UPDATE project_runbooks
             SET authorized_by_user = ?1, authorized_at = ?2, updated_at = ?3
             WHERE id = ?4",
            params![if authorized { 1_i64 } else { 0_i64 }, authorized_at, now, id],
        )?;
        Ok(affected > 0)
    }

    // ---------- Project Backlog Ledger (schema v16) ----------

    fn map_backlog_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BacklogItem> {
        let status_raw: String = row.get(5)?;
        let priority_raw: String = row.get(6)?;
        Ok(BacklogItem {
            id: row.get(0)?,
            project_id: row.get(1)?,
            project_name: row.get(2)?,
            title: row.get(3)?,
            description: row.get(4)?,
            status: BacklogStatus::from_str_opt(&status_raw).unwrap_or(BacklogStatus::Pending),
            priority: BacklogPriority::from_str_opt(&priority_raw)
                .unwrap_or(BacklogPriority::P1),
            user_commitment: row.get(7)?,
            linked_task_id: row.get(8)?,
            linked_team_id: row.get(9)?,
            linked_workflow_run_id: row.get(10)?,
            sort_order: row.get(11)?,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
            completed_at: row.get(14)?,
        })
    }

    pub fn insert_backlog_item(&self, item: &BacklogItem) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO project_backlog_items (
                id, project_id, title, description, status, priority, user_commitment,
                linked_task_id, linked_team_id, linked_workflow_run_id,
                sort_order, created_at, updated_at, completed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                item.id,
                item.project_id,
                item.title,
                item.description,
                item.status.as_str(),
                item.priority.as_str(),
                item.user_commitment,
                item.linked_task_id,
                item.linked_team_id,
                item.linked_workflow_run_id,
                item.sort_order,
                item.created_at,
                item.updated_at,
                item.completed_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_backlog_item(&self, id: &str) -> Result<Option<BacklogItem>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT b.id, b.project_id, COALESCE(p.name, b.project_id), b.title, b.description,
                    b.status, b.priority, b.user_commitment,
                    b.linked_task_id, b.linked_team_id, b.linked_workflow_run_id,
                    b.sort_order, b.created_at, b.updated_at, b.completed_at
             FROM project_backlog_items b
             LEFT JOIN projects p ON p.id = b.project_id
             WHERE b.id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], Self::map_backlog_item_row)
            .optional()?)
    }

    pub fn list_backlog_items(
        &self,
        project_id: Option<&str>,
        status: Option<BacklogStatus>,
        include_closed: bool,
    ) -> Result<Vec<BacklogItem>> {
        let conn = self.lock_conn();
        let status_str = status.map(|s| s.as_str().to_string());
        let include_closed_int: i64 = if include_closed || status.is_some() { 1 } else { 0 };
        let mut stmt = conn.prepare(
            "SELECT b.id, b.project_id, COALESCE(p.name, b.project_id), b.title, b.description,
                    b.status, b.priority, b.user_commitment,
                    b.linked_task_id, b.linked_team_id, b.linked_workflow_run_id,
                    b.sort_order, b.created_at, b.updated_at, b.completed_at
             FROM project_backlog_items b
             LEFT JOIN projects p ON p.id = b.project_id
             WHERE (?1 IS NULL OR b.project_id = ?1)
               AND (?2 IS NULL OR b.status = ?2)
               AND (?3 = 1 OR b.status IN ('pending', 'in_progress', 'blocked'))
             ORDER BY
               CASE WHEN b.status IN ('pending', 'in_progress', 'blocked') THEN 0 ELSE 1 END ASC,
               CASE b.priority WHEN 'p0' THEN 0 WHEN 'p1' THEN 1 ELSE 2 END ASC,
               b.sort_order ASC,
               b.created_at ASC",
        )?;
        let rows = stmt.query_map(
            params![project_id, status_str, include_closed_int],
            Self::map_backlog_item_row,
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn find_open_backlog_item_by_title(
        &self,
        project_id: &str,
        title: &str,
    ) -> Result<Option<BacklogItem>> {
        let normalized = title.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Ok(None);
        }
        let items = self.list_backlog_items(Some(project_id), None, false)?;
        Ok(items
            .into_iter()
            .find(|item| item.title.trim().to_ascii_lowercase() == normalized))
    }

    pub fn update_backlog_item(&self, item: &BacklogItem) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "UPDATE project_backlog_items
             SET title = ?1, description = ?2, status = ?3, priority = ?4,
                 user_commitment = ?5, linked_task_id = ?6, linked_team_id = ?7,
                 linked_workflow_run_id = ?8, sort_order = ?9,
                 updated_at = ?10, completed_at = ?11
             WHERE id = ?12",
            params![
                item.title,
                item.description,
                item.status.as_str(),
                item.priority.as_str(),
                item.user_commitment,
                item.linked_task_id,
                item.linked_team_id,
                item.linked_workflow_run_id,
                item.sort_order,
                item.updated_at,
                item.completed_at,
                item.id,
            ],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_backlog_item(&self, id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM project_backlog_items WHERE id = ?1",
            params![id],
        )?;
        Ok(affected > 0)
    }

    pub fn list_backlog_items_by_linked_entity(
        &self,
        task_id: Option<&str>,
        team_id: Option<&str>,
    ) -> Result<Vec<BacklogItem>> {
        if task_id.is_none() && team_id.is_none() {
            return Ok(Vec::new());
        }
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT b.id, b.project_id, COALESCE(p.name, b.project_id), b.title, b.description,
                    b.status, b.priority, b.user_commitment,
                    b.linked_task_id, b.linked_team_id, b.linked_workflow_run_id,
                    b.sort_order, b.created_at, b.updated_at, b.completed_at
             FROM project_backlog_items b
             LEFT JOIN projects p ON p.id = b.project_id
             WHERE (?1 IS NOT NULL AND b.linked_task_id = ?1)
                OR (?2 IS NOT NULL AND b.linked_team_id = ?2)
             ORDER BY b.created_at ASC",
        )?;
        let rows = stmt.query_map(params![task_id, team_id], Self::map_backlog_item_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------- Persisted Pending Continuations (schema v16) ----------

    fn map_pending_continuation_row(
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<PendingContinuation> {
        let triggers_raw: String = row.get(2)?;
        let trigger_ids: Vec<String> =
            serde_json::from_str(&triggers_raw).unwrap_or_default();
        Ok(PendingContinuation {
            id: row.get(0)?,
            session_id: row.get(1)?,
            trigger_ids,
            goal: row.get(3)?,
            backlog_item_id: row.get(4)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }

    pub fn upsert_pending_continuation(&self, entry: &PendingContinuation) -> Result<()> {
        let conn = self.lock_conn();
        let triggers_json = serde_json::to_string(&entry.trigger_ids)?;
        conn.execute(
            "INSERT INTO pending_continuations (
                id, session_id, trigger_ids_json, goal, backlog_item_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                session_id = excluded.session_id,
                trigger_ids_json = excluded.trigger_ids_json,
                goal = excluded.goal,
                backlog_item_id = excluded.backlog_item_id,
                updated_at = excluded.updated_at",
            params![
                entry.id,
                entry.session_id,
                triggers_json,
                entry.goal,
                entry.backlog_item_id,
                entry.created_at,
                entry.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_pending_continuations(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<PendingContinuation>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, trigger_ids_json, goal, backlog_item_id, created_at, updated_at
             FROM pending_continuations
             WHERE (?1 IS NULL OR session_id = ?1)
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![session_id], Self::map_pending_continuation_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn delete_pending_continuation(&self, id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM pending_continuations WHERE id = ?1",
            params![id],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_pending_continuations_for_session(&self, session_id: &str) -> Result<usize> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "DELETE FROM pending_continuations WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_db_attachments_and_message_event_roundtrip() {
        let dir = std::env::temp_dir().join(format!("agent-teams-db-test-{}", uuid::Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        let att = Attachment {
            id: "att_test123".to_string(),
            file_name: "screenshot.png".to_string(),
            mime_type: "image/png".to_string(),
            storage_path: "/tmp/att_test123.png".to_string(),
            byte_size: 2048,
            created_at: 1000,
        };
        db.insert_attachment(&att).unwrap();
        let fetched = db.get_attachments_by_ids(&["att_test123".to_string()]).unwrap();
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0].file_name, "screenshot.png");

        let msg = MasterMessage {
            id: "msg-1".to_string(),
            role: "user".to_string(),
            content: "看下这张截图".to_string(),
            related_task_ids: vec![],
            attachments: vec![att.clone()],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: Some("msg-src-0".to_string()),
            created_at: 2000,
        };
        db.append_master_message(&msg).unwrap();
        let msgs = db.list_master_messages(10).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].attachments.len(), 1);
        assert_eq!(msgs[0].attachments[0].id, "att_test123");
        assert_eq!(msgs[0].quoted_message_id.as_deref(), Some("msg-src-0"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_db_settings_language_and_provider_roundtrip() {
        let dir = std::env::temp_dir().join(format!("agent-teams-db-w1-{}", uuid::Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        let mut s = db.load_settings().unwrap();
        assert_eq!(s.language, "zh-CN");
        assert_eq!(s.default_worker_provider, "agy");
        assert_eq!(s.master_provider, "agy");
        assert_eq!(s.terminal_command, "Terminal");

        s.language = "en-US".to_string();
        s.default_worker_provider = "codex".to_string();
        s.master_provider = "claude-code".to_string();
        s.terminal_command = "Ghostty".to_string();
        s.master_model.clear();
        s.provider_paths
            .insert("codex".to_string(), "/opt/homebrew/bin/codex".to_string());
        db.save_settings(&s).unwrap();

        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded.language, "en-US");
        assert_eq!(loaded.default_worker_provider, "codex");
        assert_eq!(loaded.master_provider, "claude");
        assert_eq!(loaded.terminal_command, "Ghostty");
        assert_eq!(loaded.master_model, "");
        assert_eq!(
            loaded.provider_paths.get("codex").map(String::as_str),
            Some("/opt/homebrew/bin/codex")
        );

        let proj = Project {
            id: "proj-1".to_string(),
            name: "demo".to_string(),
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
            id: "task-1".to_string(),
            project_id: "proj-1".to_string(),
            project_name: "demo".to_string(),
            title: "Test provider".to_string(),
            prompt: "Do work".to_string(),
            status: "running".to_string(),
            mode: "turbo".to_string(),
            model: "gpt-5.4".to_string(),
            provider: "codex".to_string(),
            isolation_type: "direct".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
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
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&task).unwrap();
        let fetched = db.get_task("task-1").unwrap().unwrap();
        assert_eq!(fetched.provider, "codex");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_db_wave2_migrations_concurrency_recovery_dag_telemetry_and_sessions() {
        let dir = std::env::temp_dir().join(format!("agent-teams-db-w2-{}", uuid::Uuid::new_v4()));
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
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&make_task("task-up", "running")).unwrap();
        db.insert_task(&make_task("task-down", "queued")).unwrap();
        db.add_task_dependencies("task-down", &["task-up".to_string()]).unwrap();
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

    #[test]
    fn test_upsert_or_append_system_event_deduplicates_consecutive_reports() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-sysevt-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("test.db")).unwrap();

        let make_msg = |id: &str, role: &str, content: &str, task_ids: Vec<&str>, ts: i64| MasterMessage {
            id: id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            related_task_ids: task_ids.into_iter().map(String::from).collect(),
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: ts,
        };

        // 1st report appends
        assert!(!db
            .upsert_or_append_system_event(&make_msg("m1", "system_event", "First err", vec!["t1"], 100))
            .unwrap());
        // 2nd consecutive report for same task updates in place instead of duplicating!
        assert!(db
            .upsert_or_append_system_event(&make_msg("m2", "system_event", "Retry done", vec!["t1"], 200))
            .unwrap());
        let msgs = db.list_master_messages(10).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].id, "m1");
        assert_eq!(msgs[0].content, "Retry done");

        // Intervening user message breaks consecutive streak -> next system_event appends
        db.append_master_message(&make_msg("u1", "user", "hi", vec![], 300))
            .unwrap();
        assert!(!db
            .upsert_or_append_system_event(&make_msg("m3", "system_event", "New update", vec!["t1"], 400))
            .unwrap());
        assert_eq!(db.list_master_messages(10).unwrap().len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn test_waiting_input_recovery_and_running_count_and_team_cas_and_settings_tx() {
        let dir = std::env::temp_dir().join(format!("agent-teams-audit-db-{}", uuid::Uuid::new_v4()));
        let db = Database::open(dir.join("data.db")).unwrap();

        let proj = Project {
            id: "p1".to_string(),
            name: "demo".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();

        let team = Team {
            id: "team-1".to_string(),
            title: "Audit Team".to_string(),
            goal: "Verify CAS".to_string(),
            status: "active".to_string(),
            max_handoff_rounds: 2,
            handoff_rounds_used: 0,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_team(&team).unwrap();

        // P1-5: atomic handoff_rounds CAS respects max_handoff_rounds
        assert_eq!(db.try_increment_team_handoff_rounds("team-1").unwrap(), Some((1, 2)));
        assert_eq!(db.try_increment_team_handoff_rounds("team-1").unwrap(), Some((2, 2)));
        assert_eq!(db.try_increment_team_handoff_rounds("team-1").unwrap(), None);

        // P1-6: waiting_input counts as active running task for project isolation
        let task = Task {
            id: "t-wait".to_string(),
            project_id: "p1".to_string(),
            project_name: "demo".to_string(),
            title: "Waiting task".to_string(),
            prompt: "check".to_string(),
            status: "waiting_input".to_string(),
            mode: "accept-edits".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "waiting approval".to_string(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: Some("approval".to_string()),
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some("team-1".to_string()),
            member_name: "coder".to_string(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: 1000,
            created_at: 1000,
            updated_at: 1000,
        };
        db.insert_task(&task).unwrap();
        assert_eq!(db.count_running_tasks_for_project("p1").unwrap(), 1);

        // P1-3: crash recovery recovers waiting_input task -> stopped and converges active team -> paused
        let report = db
            .reconcile_interrupted_tasks(&std::collections::HashSet::new())
            .unwrap();
        assert_eq!(report.recovered_task_ids, vec!["t-wait".to_string()]);
        assert_eq!(report.recovered_paused_team_ids, vec!["team-1".to_string()]);
        assert_eq!(db.get_task("t-wait").unwrap().unwrap().status, "stopped");
        assert_eq!(db.get_team("team-1").unwrap().unwrap().status, "paused");

        // P1-5: update_team_status_if CAS rejects mismatched expected_status
        assert!(!db.update_team_status_if("team-1", "active", "completed").unwrap());
        assert!(db.update_team_status_if("team-1", "paused", "active").unwrap());

        // P1-7: save_settings + load_settings atomic roundtrip
        let settings = AppSettings {
            master_provider: "claude".to_string(),
            default_worker_mode: "auto".to_string(),
            max_concurrent_workers_auto: false,
            max_concurrent_workers: 6,
            language: "en-US".to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded.master_provider, "claude");
        assert_eq!(loaded.default_worker_mode, "auto");
        assert!(!loaded.max_concurrent_workers_auto);
        assert_eq!(loaded.max_concurrent_workers, 6);
        assert_eq!(loaded.language, "en-US");

        // P2-7: master_messages deterministic rowid ordering on identical created_at + atomic upsert
        let m1 = MasterMessage {
            id: "m1".to_string(),
            role: "system_event".to_string(),
            content: "first".to_string(),
            related_task_ids: vec!["t-wait".to_string()],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 5000,
        };
        let m2 = MasterMessage {
            id: "m2".to_string(),
            role: "system_event".to_string(),
            content: "updated".to_string(),
            related_task_ids: vec!["t-wait".to_string()],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 5000,
        };
        let m3 = MasterMessage {
            id: "m3".to_string(),
            role: "user".to_string(),
            content: "hello".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 5000,
        };
        assert!(!db.upsert_or_append_system_event(&m1).unwrap());
        assert!(db.upsert_or_append_system_event(&m2).unwrap());
        db.append_master_message(&m3).unwrap();
        let msgs = db.list_master_messages(10).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, "m1");
        assert_eq!(msgs[0].content, "updated");
        assert_eq!(msgs[1].id, "m3");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_append_master_user_message_idempotent_dedup_and_restart_reuse() {
        let dir = std::env::temp_dir().join(format!(
            "agent-teams-db-idempotent-{}",
            uuid::Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        let mk = |id: &str, role: &str, content: &str, ts: i64| MasterMessage {
            id: id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: ts,
        };

        // 1. Fresh insert succeeds
        let res1 = db
            .append_master_user_message_idempotent(
                &mk("u1", "user", "检查当前状态", 10_000),
                Some("cmid-1"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res1, MasterUserMessageInsertOutcome::Inserted(m) if m.id == "u1"));

        // 2. Duplicate while Master is busy (even with a different client_message_id) -> DuplicateRecent
        let res2 = db
            .append_master_user_message_idempotent(
                &mk("u2", "user", "检查当前状态", 10_500),
                Some("cmid-2"),
                true,
                5_000,
            )
            .unwrap();
        assert!(matches!(res2, MasterUserMessageInsertOutcome::DuplicateRecent(m) if m.id == "u1"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 1);

        // 3. Simulated dev restart: Master is idle, trailing user message has no reply -> ReusedPendingUser
        let res3 = db
            .append_master_user_message_idempotent(
                &mk("u3", "user", "检查当前状态", 25_000),
                Some("cmid-3"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res3, MasterUserMessageInsertOutcome::ReusedPendingUser(m) if m.id == "u1"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 1);

        // 4. Assistant reply lands
        db.append_master_message(&mk("a1", "assistant", "当前工作台空闲。", 25_100))
            .unwrap();

        // 5. Retry with exact same client_message_id returns existing assistant reply idempotently
        let res4 = db
            .append_master_user_message_idempotent(
                &mk("u4", "user", "检查当前状态", 99_000),
                Some("cmid-1"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res4, MasterUserMessageInsertOutcome::DuplicateByClientId(m) if m.id == "a1"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 2);

        // 6. Fast double-submit with different client_message_id within dedup window -> DuplicateRecent(a1)
        let res5 = db
            .append_master_user_message_idempotent(
                &mk("u5", "user", "检查当前状态", 12_000),
                Some("cmid-5"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res5, MasterUserMessageInsertOutcome::DuplicateRecent(m) if m.id == "a1"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 2);

        // 7. Intentional resend after dedup window with new client_message_id inserts cleanly
        let res6 = db
            .append_master_user_message_idempotent(
                &mk("u6", "user", "检查当前状态", 30_000),
                Some("cmid-6"),
                false,
                5_000,
            )
            .unwrap();
        assert!(matches!(res6, MasterUserMessageInsertOutcome::Inserted(m) if m.id == "u6"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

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
        assert!(db.list_workflow_runs(Some("other-proj")).unwrap().is_empty());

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
}
