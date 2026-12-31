//! SQLite persistence layer partitioned by domain (`projects`, `tasks`, `teams`, `master_*`,
//! `settings`, `ops`, `workflows`, `backlog`).

mod backlog;
mod ci_states;
mod master_messages;
mod master_sessions;
mod ops;
mod projects;
mod settings;
mod task_events;
mod tasks;
mod teams;
mod ui_stats;
mod workflows;
mod worktree_cleanups;

pub use master_messages::MasterUserMessageInsertOutcome;
pub use master_sessions::{RecalledMasterMessageSnippet, RecalledMasterSession};

use crate::guardrails;
use crate::migrations;
use crate::models::{builtin_workspace_root, data_dir};
use anyhow::Result;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub struct Database {
    conn: Mutex<Connection>,
    workspace_root: PathBuf,
    worktrees_root: PathBuf,
    caches_root: PathBuf,
    task_outputs_root: PathBuf,
    uses_primary_data_dir: bool,
}

impl Database {
    pub(super) fn lock_conn(&self) -> MutexGuard<'_, Connection> {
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

        let (workspace_root, worktrees_root, caches_root, task_outputs_root) =
            if uses_primary_data_dir {
                (
                    builtin_workspace_root(),
                    app_data.join("worktrees"),
                    app_data.join("caches"),
                    app_data.join("task-outputs"),
                )
            } else {
                (
                    db_path.with_extension("workspace"),
                    db_path.with_extension("worktrees"),
                    db_path.with_extension("caches"),
                    db_path.with_extension("task-outputs"),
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
            caches_root,
            task_outputs_root,
            uses_primary_data_dir,
        })
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn worktrees_root(&self) -> &Path {
        &self.worktrees_root
    }

    pub fn caches_root(&self) -> &Path {
        &self.caches_root
    }

    pub fn task_outputs_root(&self) -> &Path {
        &self.task_outputs_root
    }

    pub fn uses_primary_data_dir(&self) -> bool {
        self.uses_primary_data_dir
    }
}
