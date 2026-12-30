//! Project and Project Runbook persistence methods on `Database`.

use super::Database;
use crate::models::{
    is_builtin_workspace_id, AutonomyLevel, DeliveryPolicy, Project, ProjectRunbook,
    RunbookCommitStep, RunbookPrepareStep, BUILTIN_WORKSPACE_PROJECT_ID, PROJECT_KIND_USER,
    PROJECT_KIND_WORKSPACE,
};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};

impl Database {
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

    /// Resolves a user project by ID, case-insensitive name, raw path, `~`-expanded path,
    /// canonical path (ignoring trailing slashes / symlinks), or a subdirectory inside a
    /// registered project root (longest-prefix match).
    pub fn find_project_by_name_or_id_or_path(&self, query: &str) -> Result<Option<Project>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if let Some(exact) = self.find_project_by_name_or_id(trimmed)? {
            return Ok(Some(exact));
        }
        let looks_like_path = trimmed.starts_with('/')
            || trimmed.starts_with("~/")
            || trimmed == "~"
            || trimmed.contains('/')
            || trimmed.contains('\\');
        if !looks_like_path {
            return Ok(None);
        }

        let expanded = expand_leading_tilde(trimmed);
        let query_norm = canonical_or_lexical_path(&expanded);
        let projects = self.list_projects()?;

        let mut best: Option<(usize, Project)> = None;
        for proj in projects {
            let trimmed_proj_path = proj.path.trim();
            if trimmed_proj_path.is_empty() {
                continue;
            }
            let proj_path = expand_leading_tilde(trimmed_proj_path);
            let proj_norm = canonical_or_lexical_path(&proj_path);
            if query_norm == proj_norm || query_norm.starts_with(&proj_norm) {
                let depth = proj_norm.components().count();
                if best.as_ref().is_none_or(|(best_depth, _)| depth > *best_depth) {
                    best = Some((depth, proj));
                }
            }
        }
        Ok(best.map(|(_, p)| p))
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

    /// Returns true if `query` explicitly refers to the built-in General workspace alias.
    pub fn is_explicit_general_workspace_alias(query: &str) -> bool {
        let trimmed = query.trim();
        if is_builtin_workspace_id(trimmed) {
            return true;
        }
        let lower = trimmed.to_ascii_lowercase();
        matches!(lower.as_str(), "general" | "workspace" | "通用" | "通用工作区")
    }

    /// Resolves a project query (ID / name / path) or falls back to the built-in general
    /// workspace when `query` is empty or explicitly refers to the general workspace.
    ///
    /// Note: Task dispatch, team creation, and workflow creation MUST go through
    /// `crate::services::project_binding::resolve_project_binding` so concrete repositories
    /// never silently fall back to the General workspace.
    pub fn resolve_project_or_workspace(&self, query: &str) -> Result<Option<Project>> {
        let trimmed = query.trim();
        if trimmed.is_empty() || is_builtin_workspace_id(trimmed) {
            return Ok(Some(self.ensure_builtin_workspace()?));
        }
        if let Some(found) = self.find_project_by_name_or_id_or_path(trimmed)? {
            if found.is_builtin_workspace() {
                return Ok(Some(self.ensure_builtin_workspace()?));
            }
            return Ok(Some(found));
        }
        if Self::is_explicit_general_workspace_alias(trimmed) {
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

    pub fn update_all_projects_default_mode(&self, mode: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("UPDATE projects SET default_mode = ?1", params![mode])?;
        Ok(())
    }

    pub fn delete_project(&self, id: &str) -> Result<()> {
        if is_builtin_workspace_id(id) {
            anyhow::bail!("内置通用工作区不可删除");
        }
        let conn = self.lock_conn();
        conn.execute("DELETE FROM projects WHERE id = ?1", params![id])?;
        Ok(())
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
}

fn expand_leading_tilde(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    std::path::PathBuf::from(trimmed)
}

fn canonical_or_lexical_path(path: &std::path::Path) -> std::path::PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut normalized = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    // Canonicalize the deepest existing ancestor so macOS symlinks like `/var` -> `/private/var`
    // match consistently even when querying a non-existent subdirectory path.
    let mut existing = normalized.as_path();
    let mut missing_parts: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return normalized;
        };
        missing_parts.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            return normalized;
        };
        if parent == existing {
            return normalized;
        }
        existing = parent;
    }
    let mut base = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    for part in missing_parts.into_iter().rev() {
        base.push(part);
    }
    base
}
