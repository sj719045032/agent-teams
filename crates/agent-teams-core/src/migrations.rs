use anyhow::{anyhow, bail, Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const LATEST_SCHEMA_VERSION: u32 = 24;

/// A single versioned, idempotent database schema migration.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub up: fn(&Connection) -> Result<()>,
}

/// Summary of what `run_migrations` executed on a SQLite connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationReport {
    pub from_version: u32,
    pub to_version: u32,
    pub latest_version: u32,
    pub applied_versions: Vec<u32>,
    pub applied_names: Vec<String>,
}

/// Persistent master-orchestrator conversation session (schema v3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterSession {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub conversation_id: Option<String>,
    pub archived: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Lightweight message projection used to construct session compaction prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessage {
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

/// Audit log row for guardrail / tool permission decisions (schema v4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: i64,
    pub task_id: Option<String>,
    pub action: String,
    pub target: String,
    pub decision: String,
    pub detail: String,
    pub created_at: i64,
}

/// Execution category for a [`TelemetryRun`] row (schema v17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryRunKind {
    #[default]
    Worker,
    Master,
}

impl TelemetryRunKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Master => "master",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "master" => Self::Master,
            _ => Self::Worker,
        }
    }
}

/// Single model/CLI invocation telemetry record (schema v4, enriched in v17).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryRun {
    pub id: String,
    #[serde(default)]
    pub run_kind: TelemetryRunKind,
    pub task_id: Option<String>,
    pub project_id: Option<String>,
    pub provider: String,
    pub model: String,
    pub status: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub duration_ms: i64,
    #[serde(default)]
    pub stall_count: i64,
    #[serde(default)]
    pub retry_count: i64,
    #[serde(default)]
    pub auto_settled: bool,
    pub created_at: i64,
}

/// Single MCP tool call telemetry record across Master and Team planes (schema v17).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolCallTelemetry {
    pub id: String,
    pub plane: String,
    pub tool_name: String,
    pub task_id: Option<String>,
    pub team_id: Option<String>,
    pub ok: bool,
    pub error_kind: String,
    pub duration_ms: i64,
    pub created_at: i64,
}

/// Aggregated telemetry bucket (by project, provider, or model).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryBreakdown {
    pub key: String,
    pub run_count: i64,
    pub success_count: i64,
    pub error_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
}

/// Aggregated Worker execution metrics (duration, failure rate, stalls, auto-settle, retries).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTelemetryStats {
    pub total_runs: i64,
    pub success_runs: i64,
    pub error_runs: i64,
    pub stopped_runs: i64,
    pub failure_rate: f64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
    pub max_duration_ms: i64,
    pub total_stalls: i64,
    pub stalled_runs: i64,
    pub auto_settled_runs: i64,
    pub total_retries: i64,
    pub retried_runs: i64,
}

/// Aggregated Master orchestrator turn metrics (latency, failure rate, retries, tokens).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterTelemetryStats {
    pub total_turns: i64,
    pub success_turns: i64,
    pub error_turns: i64,
    pub cancelled_turns: i64,
    pub failure_rate: f64,
    pub total_tokens: i64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
    pub max_duration_ms: i64,
    pub total_retries: i64,
}

/// Per-tool MCP invocation telemetry bucket.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolTelemetryBreakdown {
    pub plane: String,
    pub tool_name: String,
    pub call_count: i64,
    pub success_count: i64,
    pub error_count: i64,
    pub validation_error_count: i64,
    pub failure_rate: f64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
    pub max_duration_ms: i64,
}

/// Aggregated MCP tool invocation metrics across master and team planes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTelemetryStats {
    pub total_calls: i64,
    pub success_calls: i64,
    pub error_calls: i64,
    pub validation_error_calls: i64,
    pub failure_rate: f64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
    pub max_duration_ms: i64,
    pub by_tool: Vec<McpToolTelemetryBreakdown>,
}

/// Overall telemetry aggregation across projects, providers, models, workers, master, and MCP tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySummary {
    pub total_runs: i64,
    pub success_runs: i64,
    pub error_runs: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_tokens: i64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
    pub by_project: Vec<TelemetryBreakdown>,
    pub by_provider: Vec<TelemetryBreakdown>,
    pub by_model: Vec<TelemetryBreakdown>,
    pub worker: WorkerTelemetryStats,
    pub master: MasterTelemetryStats,
    pub mcp_tools: McpTelemetryStats,
}

/// Local UI button click telemetry counter (schema v21).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiActionStat {
    pub action_id: String,
    pub surface: String,
    pub click_count: i64,
    pub last_clicked_at: i64,
}

static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "baseline_core_tables",
        up: migrate_v1_baseline,
    },
    Migration {
        version: 2,
        name: "multi_cli_i18n_concurrency",
        up: migrate_v2_multi_cli_i18n_concurrency,
    },
    Migration {
        version: 3,
        name: "master_sessions_and_compaction",
        up: migrate_v3_master_sessions,
    },
    Migration {
        version: 4,
        name: "task_dag_audit_and_telemetry",
        up: migrate_v4_dag_audit_telemetry,
    },
    Migration {
        version: 5,
        name: "team_collaboration_board",
        up: migrate_v5_team_collaboration,
    },
    Migration {
        version: 6,
        name: "task_pr_url",
        up: migrate_v6_task_pr_url,
    },
    Migration {
        version: 7,
        name: "team_message_attachments",
        up: migrate_v7_team_message_attachments,
    },
    Migration {
        version: 8,
        name: "master_message_client_id",
        up: migrate_v8_master_message_client_id,
    },
    Migration {
        version: 9,
        name: "structured_master_directives",
        up: migrate_v9_structured_master_directives,
    },
    Migration {
        version: 10,
        name: "project_kind_workspace",
        up: migrate_v10_project_kind,
    },
    Migration {
        version: 11,
        name: "task_latest_step_kind",
        up: migrate_v11_task_latest_step_kind,
    },
    Migration {
        version: 12,
        name: "quoted_message_id_and_plan_diff_cleanup",
        up: migrate_v12_quoted_message_and_plan_diff_cleanup,
    },
    Migration {
        version: 13,
        name: "auto_hardware_concurrency",
        up: migrate_v13_auto_hardware_concurrency,
    },
    Migration {
        version: 14,
        name: "autonomy_verification_workflows_and_runbooks",
        up: migrate_v14_autonomy_verification_workflows_and_runbooks,
    },
    Migration {
        version: 15,
        name: "consolidate_permission_modes_to_auto_turbo",
        up: migrate_v15_consolidate_permission_modes,
    },
    Migration {
        version: 16,
        name: "project_backlog_and_pending_continuations",
        up: migrate_v16_project_backlog_and_pending_continuations,
    },
    Migration {
        version: 17,
        name: "observability_telemetry_metrics",
        up: migrate_v17_observability_telemetry,
    },
    Migration {
        version: 18,
        name: "task_ci_states",
        up: migrate_v18_task_ci_states,
    },
    Migration {
        version: 19,
        name: "backfill_self_closing_ui_cards",
        up: migrate_v19_backfill_self_closing_ui_cards,
    },
    Migration {
        version: 20,
        name: "task_workspace_baseline",
        up: migrate_v20_task_workspace_baseline,
    },
    Migration {
        version: 21,
        name: "ui_action_stats",
        up: migrate_v21_ui_action_stats,
    },
    Migration {
        version: 22,
        name: "team_conclusion_and_workspace_access",
        up: migrate_v22_team_conclusion_and_workspace_access,
    },
    Migration {
        version: 23,
        name: "worktree_cleanup_queue_and_merged_pr_sha",
        up: migrate_v23_worktree_cleanup_queue_and_merged_pr_sha,
    },
    Migration {
        version: 24,
        name: "task_context_refs",
        up: migrate_v24_task_context_refs,
    },
];

/// Returns the ordered list of all built-in schema migrations.
pub fn all_migrations() -> &'static [Migration] {
    MIGRATIONS
}

/// Reads SQLite `PRAGMA user_version` for the given connection.
pub fn current_schema_version(conn: &Connection) -> Result<u32> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    u32::try_from(version).map_err(|_| anyhow!("invalid negative PRAGMA user_version: {version}"))
}

/// Applies all pending migrations up to `LATEST_SCHEMA_VERSION`.
///
/// Each migration runs inside its own atomic SQLite savepoint together with
/// updating `PRAGMA user_version`. Repeated invocations are 100% idempotent.
pub fn run_migrations(conn: &Connection) -> Result<MigrationReport> {
    run_migration_list(conn, MIGRATIONS)
}

/// Applies a custom ordered list of migrations (useful for testing rollback behavior).
pub fn run_migration_list(conn: &Connection, migrations: &[Migration]) -> Result<MigrationReport> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;

    let latest_version = migrations.iter().map(|m| m.version).max().unwrap_or(0);
    let from_version = current_schema_version(conn)?;

    if from_version > latest_version {
        bail!(
            "database schema version ({from_version}) is newer than supported version ({latest_version})"
        );
    }

    let mut current = from_version;
    let mut applied_versions = Vec::new();
    let mut applied_names = Vec::new();

    for migration in migrations {
        if migration.version <= current {
            continue;
        }

        let sp_name = format!("migration_v{}", migration.version);
        conn.execute_batch(&format!("SAVEPOINT {sp_name};"))?;

        let result = (migration.up)(conn).and_then(|()| {
            conn.execute_batch(&format!("PRAGMA user_version = {};", migration.version))
                .with_context(|| {
                    format!("failed to update PRAGMA user_version to {}", migration.version)
                })
        });

        match result {
            Ok(()) => {
                conn.execute_batch(&format!("RELEASE SAVEPOINT {sp_name};"))?;
                current = migration.version;
                applied_versions.push(migration.version);
                applied_names.push(migration.name.to_string());
            }
            Err(err) => {
                let _ = conn.execute_batch(&format!(
                    "ROLLBACK TO SAVEPOINT {sp_name}; RELEASE SAVEPOINT {sp_name};"
                ));
                return Err(err).with_context(|| {
                    format!(
                        "migration v{} ({}) failed and was rolled back",
                        migration.version, migration.name
                    )
                });
            }
        }
    }

    Ok(MigrationReport {
        from_version,
        to_version: current,
        latest_version,
        applied_versions,
        applied_names,
    })
}

fn validate_sql_ident(ident: &str) -> Result<()> {
    if ident.is_empty()
        || !ident
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        bail!("invalid SQL identifier: {ident:?}");
    }
    Ok(())
}

/// Checks whether a table exists in the connected SQLite database.
pub fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |row| row.get(0),
    )?;
    Ok(exists > 0)
}

/// Checks whether a column exists on the given table.
pub fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    validate_sql_ident(table)?;
    validate_sql_ident(column)?;
    if !table_exists(conn, table)? {
        return Ok(false);
    }
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Safely adds a column to an existing table only if it does not already exist.
pub fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    column_def: &str,
) -> Result<bool> {
    validate_sql_ident(table)?;
    validate_sql_ident(column)?;
    if column_exists(conn, table, column)? {
        return Ok(false);
    }
    let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {column_def}");
    conn.execute(&sql, [])?;
    Ok(true)
}

fn migrate_v1_baseline(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS projects (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            path TEXT NOT NULL UNIQUE,
            description TEXT NOT NULL DEFAULT '',
            default_mode TEXT NOT NULL DEFAULT 'turbo',
            init_script TEXT,
            default_instructions TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS tasks (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            title TEXT NOT NULL,
            prompt TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'queued',
            mode TEXT NOT NULL DEFAULT 'turbo',
            model TEXT NOT NULL DEFAULT '',
            isolation_type TEXT NOT NULL DEFAULT 'direct',
            workdir TEXT NOT NULL,
            branch_name TEXT,
            base_branch TEXT,
            agy_conversation_id TEXT,
            latest_step_text TEXT NOT NULL DEFAULT '准备启动...',
            final_summary TEXT,
            error_message TEXT,
            waiting_reason TEXT,
            total_tokens INTEGER NOT NULL DEFAULT 0,
            diff_files_count INTEGER NOT NULL DEFAULT 0,
            diff_additions INTEGER NOT NULL DEFAULT 0,
            diff_deletions INTEGER NOT NULL DEFAULT 0,
            last_activity_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS task_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id TEXT NOT NULL,
            event_type TEXT NOT NULL,
            step_index INTEGER,
            step_type TEXT,
            content TEXT NOT NULL,
            attachments_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS master_messages (
            id TEXT PRIMARY KEY,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            related_task_ids TEXT NOT NULL DEFAULT '[]',
            attachments_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS attachments (
            id TEXT PRIMARY KEY,
            file_name TEXT NOT NULL,
            mime_type TEXT NOT NULL,
            storage_path TEXT NOT NULL,
            byte_size INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id);
        CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
        CREATE INDEX IF NOT EXISTS idx_task_events_task ON task_events(task_id, id);
        ",
    )?;

    // Backfill columns that older pre-migration databases may be missing.
    ensure_column(conn, "tasks", "model", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(
        conn,
        "projects",
        "default_instructions",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "master_messages",
        "attachments_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    ensure_column(
        conn,
        "task_events",
        "attachments_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;

    Ok(())
}

fn migrate_v2_multi_cli_i18n_concurrency(conn: &Connection) -> Result<()> {
    ensure_column(conn, "tasks", "provider", "TEXT NOT NULL DEFAULT 'agy'")?;
    ensure_column(conn, "tasks", "duration_ms", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(
        conn,
        "tasks",
        "estimated_cost_usd",
        "REAL NOT NULL DEFAULT 0.0",
    )?;
    ensure_column(conn, "tasks", "parent_task_id", "TEXT")?;

    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
        CREATE INDEX IF NOT EXISTS idx_tasks_provider ON tasks(provider);
        ",
    )?;

    // Seed v2 settings without overwriting any user-configured values.
    let defaults = [
        ("language", "zh-CN"),
        ("default_worker_provider", "agy"),
        ("master_provider", "agy"),
        ("max_concurrent_workers", "4"),
    ];
    for (key, value) in defaults {
        conn.execute(
            "INSERT OR IGNORE INTO app_settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }

    Ok(())
}

fn migrate_v3_master_sessions(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS master_sessions (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            conversation_id TEXT,
            archived INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_master_sessions_archived
            ON master_sessions(archived, updated_at DESC);
        ",
    )?;

    ensure_column(conn, "master_messages", "session_id", "TEXT")?;

    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_master_messages_session
            ON master_messages(session_id, created_at ASC);
        ",
    )?;

    Ok(())
}

fn migrate_v4_dag_audit_telemetry(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS task_dependencies (
            task_id TEXT NOT NULL,
            depends_on_task_id TEXT NOT NULL,
            handoff_mode TEXT NOT NULL DEFAULT 'summary',
            created_at INTEGER NOT NULL,
            PRIMARY KEY (task_id, depends_on_task_id),
            CHECK (task_id != depends_on_task_id),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            FOREIGN KEY (depends_on_task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_task_deps_depends_on
            ON task_dependencies(depends_on_task_id);

        CREATE TABLE IF NOT EXISTS audit_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id TEXT,
            action TEXT NOT NULL,
            target TEXT NOT NULL DEFAULT '',
            decision TEXT NOT NULL,
            detail TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_audit_logs_task
            ON audit_logs(task_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_audit_logs_created
            ON audit_logs(created_at DESC);

        CREATE TABLE IF NOT EXISTS telemetry_runs (
            id TEXT PRIMARY KEY,
            task_id TEXT,
            project_id TEXT,
            provider TEXT NOT NULL,
            model TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            total_tokens INTEGER NOT NULL DEFAULT 0,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_telemetry_project
            ON telemetry_runs(project_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_telemetry_provider
            ON telemetry_runs(provider, model);
        CREATE INDEX IF NOT EXISTS idx_telemetry_task
            ON telemetry_runs(task_id);
        ",
    )?;

    Ok(())
}

fn migrate_v5_team_collaboration(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS teams (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            goal TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'active',
            max_handoff_rounds INTEGER NOT NULL DEFAULT 8,
            handoff_rounds_used INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_teams_status
            ON teams(status, updated_at DESC);

        CREATE TABLE IF NOT EXISTS team_messages (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            team_id TEXT NOT NULL,
            sender_task_id TEXT,
            sender_name TEXT NOT NULL,
            mentions_json TEXT NOT NULL DEFAULT '[]',
            content TEXT NOT NULL,
            artifact_summary TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL,
            FOREIGN KEY (team_id) REFERENCES teams(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_team_messages_team_seq
            ON team_messages(team_id, seq);
        ",
    )?;

    ensure_column(conn, "tasks", "team_id", "TEXT")?;
    ensure_column(conn, "tasks", "member_name", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(
        conn,
        "tasks",
        "last_read_team_seq",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_tasks_team
            ON tasks(team_id);
        ",
    )?;

    Ok(())
}

fn migrate_v6_task_pr_url(conn: &Connection) -> Result<()> {
    ensure_column(conn, "tasks", "pr_url", "TEXT")?;
    Ok(())
}

fn migrate_v7_team_message_attachments(conn: &Connection) -> Result<()> {
    ensure_column(
        conn,
        "team_messages",
        "attachments_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    Ok(())
}

fn migrate_v8_master_message_client_id(conn: &Connection) -> Result<()> {
    ensure_column(conn, "master_messages", "client_message_id", "TEXT")?;
    conn.execute_batch(
        "
        CREATE UNIQUE INDEX IF NOT EXISTS idx_master_messages_client_id
            ON master_messages(client_message_id)
            WHERE client_message_id IS NOT NULL AND TRIM(client_message_id) != '';
        ",
    )?;
    Ok(())
}

fn migrate_v9_structured_master_directives(conn: &Connection) -> Result<()> {
    ensure_column(
        conn,
        "master_messages",
        "ui_cards_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    ensure_column(
        conn,
        "master_messages",
        "next_actions_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;

    // One-time lossless backfill: move any legacy `<ui_cards>` / `<next_actions>` XML tags
    // out of persisted `content` into the first-class structured columns.
    let mut rows_to_migrate: Vec<(String, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, content
             FROM master_messages
             WHERE role != 'user'
               AND ui_cards_json = '[]'
               AND next_actions_json = '[]'
               AND (LOWER(content) LIKE '%<ui_cards>%' OR LOWER(content) LIKE '%<next_actions>%')",
        )?;
        let iter = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        for item in iter {
            rows_to_migrate.push(item?);
        }
    }

    for (id, raw_content) in rows_to_migrate {
        let extracted = crate::directives::extract_master_directives(&raw_content);
        if extracted.clean_text != raw_content
            || !extracted.ui_cards.is_empty()
            || !extracted.next_actions.is_empty()
        {
            let cards_json = serde_json::to_string(&extracted.ui_cards)?;
            let actions_json = serde_json::to_string(&extracted.next_actions)?;
            conn.execute(
                "UPDATE master_messages
                 SET content = ?1, ui_cards_json = ?2, next_actions_json = ?3
                 WHERE id = ?4",
                params![extracted.clean_text, cards_json, actions_json, id],
            )?;
        }
    }

    Ok(())
}

fn migrate_v10_project_kind(conn: &Connection) -> Result<()> {
    ensure_column(conn, "projects", "kind", "TEXT NOT NULL DEFAULT 'user'")?;
    Ok(())
}

fn migrate_v11_task_latest_step_kind(conn: &Connection) -> Result<()> {
    ensure_column(
        conn,
        "tasks",
        "latest_step_kind",
        "TEXT NOT NULL DEFAULT 'step'",
    )?;
    // Lossless backfill: strip legacy baked-in `"💭 "` emoji chrome from existing
    // `latest_step_text` values and promote their semantic kind to `'thinking'`.
    conn.execute(
        "UPDATE tasks
         SET latest_step_text = LTRIM(SUBSTR(latest_step_text, 2)),
             latest_step_kind = 'thinking'
         WHERE latest_step_text LIKE '💭%'",
        [],
    )?;
    Ok(())
}

fn migrate_v12_quoted_message_and_plan_diff_cleanup(conn: &Connection) -> Result<()> {
    ensure_column(conn, "master_messages", "quoted_message_id", "TEXT")?;
    // Read-only `plan` tasks do not own workspace code diffs; clear any legacy
    // diff counts that were falsely inherited from a shared dirty working tree.
    conn.execute(
        "UPDATE tasks
         SET diff_files_count = 0,
             diff_additions = 0,
             diff_deletions = 0
         WHERE mode = 'plan'
           AND (diff_files_count != 0 OR diff_additions != 0 OR diff_deletions != 0)",
        [],
    )?;
    Ok(())
}

fn migrate_v13_auto_hardware_concurrency(conn: &Connection) -> Result<()> {
    // Upgrade the legacy v2 default "4" (or missing key) to "auto" so concurrency
    // dynamically scales with local CPU cores and physical RAM. Any explicit custom
    // value other than "4" is preserved untouched.
    conn.execute(
        "UPDATE app_settings
         SET value = 'auto'
         WHERE key = 'max_concurrent_workers' AND TRIM(value) = '4'",
        [],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO app_settings (key, value)
         VALUES ('max_concurrent_workers', 'auto')",
        [],
    )?;
    Ok(())
}

fn migrate_v14_autonomy_verification_workflows_and_runbooks(conn: &Connection) -> Result<()> {
    // 1. Project autonomy & verification gate columns
    ensure_column(conn, "projects", "verify_command", "TEXT")?;
    ensure_column(
        conn,
        "projects",
        "delivery_policy",
        "TEXT NOT NULL DEFAULT 'keep_worktree_for_review'",
    )?;
    ensure_column(conn, "projects", "autonomy_override", "TEXT")?;

    // 2. Task verification retry & workflow linkage columns
    ensure_column(
        conn,
        "tasks",
        "verify_retries_used",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "tasks", "inherit_workdir_from", "TEXT")?;
    ensure_column(conn, "tasks", "workflow_run_id", "TEXT")?;
    ensure_column(conn, "tasks", "workflow_step_id", "TEXT")?;

    // 3. First-class tables: task_verifications, workflow_runs, workflow_steps, project_runbooks
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS task_verifications (
            id TEXT PRIMARY KEY,
            task_id TEXT NOT NULL,
            workdir TEXT NOT NULL,
            head_commit_sha TEXT NOT NULL DEFAULT '',
            worktree_tree_hash TEXT NOT NULL DEFAULT '',
            command TEXT NOT NULL,
            passed INTEGER NOT NULL DEFAULT 0,
            exit_code INTEGER NOT NULL DEFAULT 0,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            output_tail TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_task_verifications_task_created
            ON task_verifications(task_id, created_at DESC, id DESC);

        CREATE TABLE IF NOT EXISTS workflow_runs (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            session_id TEXT,
            goal TEXT NOT NULL,
            autonomy_level TEXT NOT NULL DEFAULT 'milestone',
            status TEXT NOT NULL DEFAULT 'running',
            current_step_index INTEGER NOT NULL DEFAULT 0,
            max_hops INTEGER NOT NULL DEFAULT 5,
            hops_used INTEGER NOT NULL DEFAULT 0,
            checkpoint_policy TEXT NOT NULL DEFAULT 'milestone',
            runbook_id TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_workflow_runs_project_updated
            ON workflow_runs(project_id, updated_at DESC);
        CREATE INDEX IF NOT EXISTS idx_workflow_runs_status_updated
            ON workflow_runs(status, updated_at DESC);

        CREATE TABLE IF NOT EXISTS workflow_steps (
            id TEXT PRIMARY KEY,
            workflow_run_id TEXT NOT NULL,
            step_index INTEGER NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            linked_task_id TEXT,
            linked_team_id TEXT,
            verification_receipt_id TEXT,
            on_failure TEXT NOT NULL DEFAULT 'pause',
            retries_used INTEGER NOT NULL DEFAULT 0,
            max_retries INTEGER NOT NULL DEFAULT 0,
            command TEXT,
            irreversible INTEGER NOT NULL DEFAULT 0,
            summary TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            FOREIGN KEY (workflow_run_id) REFERENCES workflow_runs(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_workflow_steps_run_idx
            ON workflow_steps(workflow_run_id, step_index ASC);
        CREATE INDEX IF NOT EXISTS idx_workflow_steps_task
            ON workflow_steps(linked_task_id);

        CREATE TABLE IF NOT EXISTS project_runbooks (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            prepare_steps_json TEXT NOT NULL DEFAULT '[]',
            commit_step_json TEXT NOT NULL,
            authorized_by_user INTEGER NOT NULL DEFAULT 0,
            authorized_at INTEGER,
            source_path TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_project_runbooks_project
            ON project_runbooks(project_id, updated_at DESC);

        CREATE INDEX IF NOT EXISTS idx_tasks_workflow_run
            ON tasks(workflow_run_id);
        ",
    )?;

    // 4. Seed autonomy defaults without overwriting user preferences
    let autonomy_defaults = [
        ("default_autonomy_level", "milestone"),
        ("max_auto_verify_retries", "2"),
        ("max_auto_orchestrator_hops", "5"),
        ("auto_settle_stalled_tools", "true"),
    ];
    for (key, value) in autonomy_defaults {
        conn.execute(
            "INSERT OR IGNORE INTO app_settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }

    Ok(())
}

fn migrate_v15_consolidate_permission_modes(conn: &Connection) -> Result<()> {
    // Consolidate legacy `plan` / `accept-edits` modes into `auto` (never escalate to `turbo`).
    conn.execute(
        "UPDATE app_settings
         SET value = 'auto'
         WHERE key = 'default_worker_mode'
           AND LOWER(TRIM(value)) IN ('plan', 'read-only', 'readonly', 'accept-edits', 'accept_edits', 'acceptedits')",
        [],
    )?;
    conn.execute(
        "UPDATE projects
         SET default_mode = 'auto'
         WHERE LOWER(TRIM(default_mode)) IN ('plan', 'read-only', 'readonly', 'accept-edits', 'accept_edits', 'acceptedits')",
        [],
    )?;
    conn.execute(
        "UPDATE tasks
         SET mode = 'auto'
         WHERE LOWER(TRIM(mode)) IN ('plan', 'read-only', 'readonly', 'accept-edits', 'accept_edits', 'acceptedits')",
        [],
    )?;
    Ok(())
}

fn migrate_v16_project_backlog_and_pending_continuations(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS project_backlog_items (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            title TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'pending',
            priority TEXT NOT NULL DEFAULT 'p1',
            user_commitment TEXT NOT NULL DEFAULT '',
            linked_task_id TEXT,
            linked_team_id TEXT,
            linked_workflow_run_id TEXT,
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            completed_at INTEGER,
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_backlog_project_status
            ON project_backlog_items(project_id, status, priority, sort_order, created_at);
        CREATE INDEX IF NOT EXISTS idx_backlog_linked_task
            ON project_backlog_items(linked_task_id);
        CREATE INDEX IF NOT EXISTS idx_backlog_linked_team
            ON project_backlog_items(linked_team_id);

        CREATE TABLE IF NOT EXISTS pending_continuations (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            trigger_ids_json TEXT NOT NULL DEFAULT '[]',
            goal TEXT NOT NULL,
            backlog_item_id TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_pending_continuations_session
            ON pending_continuations(session_id, created_at ASC);
        ",
    )?;
    Ok(())
}

fn migrate_v17_observability_telemetry(conn: &Connection) -> Result<()> {
    ensure_column(
        conn,
        "telemetry_runs",
        "run_kind",
        "TEXT NOT NULL DEFAULT 'worker'",
    )?;
    ensure_column(
        conn,
        "telemetry_runs",
        "stall_count",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "telemetry_runs",
        "retry_count",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "telemetry_runs",
        "auto_settled",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_telemetry_kind_created
            ON telemetry_runs(run_kind, created_at DESC);

        CREATE TABLE IF NOT EXISTS telemetry_tool_calls (
            id TEXT PRIMARY KEY,
            plane TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            task_id TEXT,
            team_id TEXT,
            ok INTEGER NOT NULL DEFAULT 1,
            error_kind TEXT NOT NULL DEFAULT '',
            duration_ms INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_telemetry_tool_calls_created
            ON telemetry_tool_calls(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_telemetry_tool_calls_plane_tool
            ON telemetry_tool_calls(plane, tool_name, created_at DESC);
        ",
    )?;

    Ok(())
}

fn migrate_v18_task_ci_states(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS task_ci_states (
            task_id TEXT PRIMARY KEY,
            pr_url TEXT,
            head_sha TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'unknown',
            total_checks INTEGER NOT NULL DEFAULT 0,
            passed_checks INTEGER NOT NULL DEFAULT 0,
            failed_checks INTEGER NOT NULL DEFAULT 0,
            pending_checks INTEGER NOT NULL DEFAULT 0,
            failed_check_names_json TEXT NOT NULL DEFAULT '[]',
            failure_summary TEXT NOT NULL DEFAULT '',
            run_id TEXT,
            heal_blocked_reason TEXT,
            heal_attempts_for_sha INTEGER NOT NULL DEFAULT 0,
            last_healed_sha TEXT,
            checked_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_task_ci_states_status
            ON task_ci_states(status, updated_at DESC);
        ",
    )?;
    Ok(())
}

fn migrate_v19_backfill_self_closing_ui_cards(conn: &Connection) -> Result<()> {
    // Lossless, idempotent backfill: extract any persisted self-closing / attribute-form
    // `<ui_cards ... />` (or newly supported shorthand `<ui_cards>...</ui_cards>`) tags
    // out of historical assistant/system_event `content` into structured `ui_cards_json`.
    let mut rows_to_migrate: Vec<(String, String, String, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, content, ui_cards_json, next_actions_json
             FROM master_messages
             WHERE role != 'user'
               AND LOWER(content) LIKE '%<ui_cards%'",
        )?;
        let iter = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for item in iter {
            rows_to_migrate.push(item?);
        }
    }

    for (id, raw_content, existing_cards_raw, existing_actions_raw) in rows_to_migrate {
        let extracted = crate::directives::extract_master_directives(&raw_content);
        if extracted.clean_text == raw_content && extracted.ui_cards.is_empty() {
            continue;
        }
        let existing_cards: Vec<serde_json::Value> =
            serde_json::from_str(&existing_cards_raw).unwrap_or_default();
        let merged_cards =
            crate::directives::merge_structured_ui_cards(extracted.ui_cards, existing_cards);
        let cards_json = serde_json::to_string(&merged_cards)?;

        let existing_actions: Vec<crate::directives::NextActionChip> =
            serde_json::from_str(&existing_actions_raw).unwrap_or_default();
        let final_actions = if existing_actions.is_empty() {
            extracted.next_actions
        } else {
            existing_actions
        };
        let actions_json = serde_json::to_string(&final_actions)?;

        conn.execute(
            "UPDATE master_messages
             SET content = ?1, ui_cards_json = ?2, next_actions_json = ?3
             WHERE id = ?4",
            params![extracted.clean_text, cards_json, actions_json, id],
        )?;
    }

    Ok(())
}

fn migrate_v20_task_workspace_baseline(conn: &Connection) -> Result<()> {
    ensure_column(conn, "tasks", "baseline_head_sha", "TEXT")?;
    ensure_column(conn, "tasks", "baseline_tree_hash", "TEXT")?;
    ensure_column(
        conn,
        "tasks",
        "workspace_mutated",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    Ok(())
}

fn migrate_v21_ui_action_stats(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS ui_action_stats (
            action_id TEXT NOT NULL,
            surface TEXT NOT NULL,
            click_count INTEGER NOT NULL DEFAULT 0,
            last_clicked_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (action_id, surface)
        );
        CREATE INDEX IF NOT EXISTS idx_ui_action_stats_clicks
            ON ui_action_stats (click_count DESC, last_clicked_at DESC);
        ",
    )?;
    Ok(())
}

fn migrate_v22_team_conclusion_and_workspace_access(conn: &Connection) -> Result<()> {
    ensure_column(
        conn,
        "teams",
        "conclusion_markdown",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "teams",
        "conclusion_source",
        "TEXT NOT NULL DEFAULT 'none'",
    )?;
    ensure_column(
        conn,
        "teams",
        "conclusion_author",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(conn, "teams", "conclusion_updated_at", "INTEGER")?;
    ensure_column(
        conn,
        "team_messages",
        "is_conclusion",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "tasks",
        "access_mode",
        "TEXT NOT NULL DEFAULT 'read_write'",
    )?;
    ensure_column(
        conn,
        "tasks",
        "mounted_task_ids_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    Ok(())
}

fn migrate_v23_worktree_cleanup_queue_and_merged_pr_sha(conn: &Connection) -> Result<()> {
    ensure_column(conn, "tasks", "merged_pr_head_sha", "TEXT")?;
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS pending_worktree_cleanups (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            team_id TEXT,
            workdir TEXT NOT NULL,
            branch_name TEXT,
            base_branch TEXT,
            owner_task_ids_json TEXT NOT NULL,
            member_task_ids_json TEXT NOT NULL,
            member_labels_json TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            reason TEXT,
            attempts INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_pending_wt_cleanups_status_created
            ON pending_worktree_cleanups(status, created_at);
        CREATE INDEX IF NOT EXISTS idx_pending_wt_cleanups_team_id
            ON pending_worktree_cleanups(team_id);
        ",
    )?;
    Ok(())
}

fn migrate_v24_task_context_refs(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS task_context_refs (
            task_id TEXT NOT NULL,
            source_kind TEXT NOT NULL DEFAULT 'task',
            source_id TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (task_id, source_kind, source_id),
            CHECK (source_kind IN ('task', 'team')),
            CHECK (NOT (source_kind = 'task' AND task_id = source_id)),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_task_context_refs_source
            ON task_context_refs(source_kind, source_id);
        ",
    )?;
    Ok(())
}

// ---------- Master Sessions CRUD & Compaction ----------

pub fn create_master_session(
    conn: &Connection,
    title: &str,
    conversation_id: Option<&str>,
) -> Result<MasterSession> {
    let trimmed = title.trim();
    let title = if trimmed.is_empty() {
        "未命名会话".to_string()
    } else {
        trimmed.to_string()
    };
    let now = Utc::now().timestamp_millis();
    let session = MasterSession {
        id: Uuid::new_v4().to_string(),
        title,
        summary: String::new(),
        conversation_id: conversation_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        archived: false,
        created_at: now,
        updated_at: now,
    };

    conn.execute(
        "INSERT INTO master_sessions (id, title, summary, conversation_id, archived, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            session.id,
            session.title,
            session.summary,
            session.conversation_id,
            0_i64,
            session.created_at,
            session.updated_at,
        ],
    )?;

    Ok(session)
}

fn map_master_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<MasterSession> {
    let archived_int: i64 = row.get(4)?;
    Ok(MasterSession {
        id: row.get(0)?,
        title: row.get(1)?,
        summary: row.get(2)?,
        conversation_id: row.get(3)?,
        archived: archived_int != 0,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

pub fn get_master_session(conn: &Connection, id: &str) -> Result<Option<MasterSession>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, summary, conversation_id, archived, created_at, updated_at
         FROM master_sessions
         WHERE id = ?1",
    )?;
    Ok(stmt.query_row(params![id], map_master_session).optional()?)
}

pub fn list_master_sessions(
    conn: &Connection,
    include_archived: bool,
) -> Result<Vec<MasterSession>> {
    let sql = if include_archived {
        "SELECT id, title, summary, conversation_id, archived, created_at, updated_at
         FROM master_sessions
         ORDER BY archived ASC, updated_at DESC, id ASC"
    } else {
        "SELECT id, title, summary, conversation_id, archived, created_at, updated_at
         FROM master_sessions
         WHERE archived = 0
         ORDER BY updated_at DESC, id ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], map_master_session)?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

pub fn update_master_session(
    conn: &Connection,
    id: &str,
    title: Option<&str>,
    summary: Option<&str>,
    conversation_id: Option<Option<&str>>,
    archived: Option<bool>,
) -> Result<bool> {
    let Some(mut existing) = get_master_session(conn, id)? else {
        return Ok(false);
    };

    if let Some(t) = title {
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            existing.title = trimmed.to_string();
        }
    }
    if let Some(s) = summary {
        existing.summary = s.to_string();
    }
    if let Some(cid_opt) = conversation_id {
        existing.conversation_id = cid_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    if let Some(a) = archived {
        existing.archived = a;
    }
    let now = Utc::now().timestamp_millis();

    let affected = conn.execute(
        "UPDATE master_sessions
         SET title = ?1, summary = ?2, conversation_id = ?3, archived = ?4, updated_at = ?5
         WHERE id = ?6",
        params![
            existing.title,
            existing.summary,
            existing.conversation_id,
            if existing.archived { 1_i64 } else { 0_i64 },
            now,
            id,
        ],
    )?;

    Ok(affected > 0)
}

pub fn delete_master_session(conn: &Connection, id: &str) -> Result<bool> {
    conn.execute(
        "UPDATE master_messages SET session_id = NULL WHERE session_id = ?1",
        params![id],
    )?;
    let affected = conn.execute("DELETE FROM master_sessions WHERE id = ?1", params![id])?;
    Ok(affected > 0)
}

/// Backfills any legacy `master_messages` rows with `session_id IS NULL` into the given session.
pub fn assign_unscoped_messages_to_session(conn: &Connection, session_id: &str) -> Result<usize> {
    let affected = conn.execute(
        "UPDATE master_messages SET session_id = ?1 WHERE session_id IS NULL",
        params![session_id],
    )?;
    Ok(affected)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let taken: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{taken}...(truncated)")
    } else {
        taken
    }
}

/// Builds a concise, structured prompt for compacting a long Master session history.
pub fn build_compaction_prompt(messages: &[SessionMessage]) -> String {
    if messages.is_empty() {
        return String::new();
    }

    const MAX_PER_MESSAGE_CHARS: usize = 600;
    const MAX_TOTAL_TRANSCRIPT_CHARS: usize = 12_000;

    let mut out = String::new();
    out.push_str("请将以下总控会话历史压缩为一份结构化、可续跑的上下文摘要，严格保留关键事实：\n");
    out.push_str("1. 当前目标与已确认需求\n");
    out.push_str("2. 涉及的项目、关键任务 ID / 分支与最新状态\n");
    out.push_str("3. 已达成的架构或实现决策与约束\n");
    out.push_str("4. 未完成事项、阻塞点与下一步建议\n\n");
    out.push_str(&format!(
        "<SESSION_TRANSCRIPT count=\"{}\">\n",
        messages.len()
    ));

    let mut used_chars = 0usize;
    let mut omitted = 0usize;
    for (idx, msg) in messages.iter().enumerate() {
        let role_lower = msg.role.trim().to_ascii_lowercase();
        let role = match role_lower.as_str() {
            "user" => "USER",
            "assistant" => "ASSISTANT",
            "system_event" | "system" => "SYSTEM",
            other => other,
        };
        let cleaned = msg.content.trim().replace('\r', "");
        let excerpt = truncate_chars(&cleaned, MAX_PER_MESSAGE_CHARS);
        let entry = format!("[#{} {}] {}\n", idx + 1, role, excerpt);
        let entry_chars = entry.chars().count();
        if used_chars + entry_chars > MAX_TOTAL_TRANSCRIPT_CHARS {
            omitted = messages.len().saturating_sub(idx);
            break;
        }
        out.push_str(&entry);
        used_chars += entry_chars;
    }

    if omitted > 0 {
        out.push_str(&format!(
            "... ({omitted} additional messages omitted due to compaction budget)\n"
        ));
    }
    out.push_str("</SESSION_TRANSCRIPT>\n");
    out.push_str("请直接输出压缩后的 Markdown 摘要，不要复述原始对话。");
    out
}

// ---------- Audit Logs & Telemetry Helpers ----------

pub fn record_audit_log(
    conn: &Connection,
    task_id: Option<&str>,
    action: &str,
    target: &str,
    decision: &str,
    detail: &str,
) -> Result<i64> {
    let now = Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO audit_logs (task_id, action, target, decision, detail, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![task_id, action, target, decision, detail, now],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list_audit_logs(
    conn: &Connection,
    task_id: Option<&str>,
    limit: i64,
) -> Result<Vec<AuditLogEntry>> {
    let limit = limit.max(1);
    let mut out = Vec::new();
    if let Some(tid) = task_id {
        let mut stmt = conn.prepare(
            "SELECT id, task_id, action, target, decision, detail, created_at
             FROM audit_logs
             WHERE task_id = ?1
             ORDER BY created_at DESC, id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![tid, limit], map_audit_log)?;
        for row in rows {
            out.push(row?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, task_id, action, target, decision, detail, created_at
             FROM audit_logs
             ORDER BY created_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], map_audit_log)?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

fn map_audit_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuditLogEntry> {
    Ok(AuditLogEntry {
        id: row.get(0)?,
        task_id: row.get(1)?,
        action: row.get(2)?,
        target: row.get(3)?,
        decision: row.get(4)?,
        detail: row.get(5)?,
        created_at: row.get(6)?,
    })
}

pub fn record_telemetry_run(conn: &Connection, run: &TelemetryRun) -> Result<()> {
    let id = if run.id.trim().is_empty() {
        Uuid::new_v4().to_string()
    } else {
        run.id.clone()
    };
    let total_tokens = if run.total_tokens > 0 {
        run.total_tokens
    } else {
        run.input_tokens.saturating_add(run.output_tokens)
    };
    if column_exists(conn, "telemetry_runs", "run_kind")? {
        conn.execute(
            "INSERT INTO telemetry_runs (
                id, run_kind, task_id, project_id, provider, model, status,
                input_tokens, output_tokens, total_tokens, duration_ms,
                stall_count, retry_count, auto_settled, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                id,
                run.run_kind.as_str(),
                run.task_id,
                run.project_id,
                run.provider,
                run.model,
                run.status,
                run.input_tokens,
                run.output_tokens,
                total_tokens,
                run.duration_ms.max(0),
                run.stall_count.max(0),
                run.retry_count.max(0),
                if run.auto_settled { 1_i64 } else { 0_i64 },
                run.created_at,
            ],
        )?;
    } else {
        conn.execute(
            "INSERT INTO telemetry_runs (
                id, task_id, project_id, provider, model, status,
                input_tokens, output_tokens, total_tokens, duration_ms, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                run.task_id,
                run.project_id,
                run.provider,
                run.model,
                run.status,
                run.input_tokens,
                run.output_tokens,
                total_tokens,
                run.duration_ms.max(0),
                run.created_at,
            ],
        )?;
    }
    Ok(())
}

pub fn record_mcp_tool_call(conn: &Connection, call: &McpToolCallTelemetry) -> Result<()> {
    if !table_exists(conn, "telemetry_tool_calls")? {
        return Ok(());
    }
    let id = if call.id.trim().is_empty() {
        Uuid::new_v4().to_string()
    } else {
        call.id.clone()
    };
    let created_at = if call.created_at > 0 {
        call.created_at
    } else {
        Utc::now().timestamp_millis()
    };
    conn.execute(
        "INSERT INTO telemetry_tool_calls (
            id, plane, tool_name, task_id, team_id, ok, error_kind, duration_ms, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            call.plane.trim(),
            call.tool_name.trim(),
            call.task_id,
            call.team_id,
            if call.ok { 1_i64 } else { 0_i64 },
            call.error_kind.trim(),
            call.duration_ms.max(0),
            created_at,
        ],
    )?;
    Ok(())
}

fn compute_rate(numerator: i64, denominator: i64) -> f64 {
    if denominator <= 0 {
        0.0
    } else {
        (numerator.max(0) as f64) / (denominator as f64)
    }
}

fn query_worker_telemetry(conn: &Connection, since_ms: Option<i64>) -> Result<WorkerTelemetryStats> {
    let has_v17 = column_exists(conn, "telemetry_runs", "run_kind")?;
    let sql = if has_v17 {
        "SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN lower(status) IN ('done', 'ok', 'success', 'completed') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('error', 'failed', 'timeout') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('stopped', 'cancelled', 'canceled') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(duration_ms), 0),
            COALESCE(MAX(duration_ms), 0),
            COALESCE(SUM(stall_count), 0),
            COALESCE(SUM(CASE WHEN stall_count > 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN auto_settled != 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(retry_count), 0),
            COALESCE(SUM(CASE WHEN retry_count > 0 THEN 1 ELSE 0 END), 0)
         FROM telemetry_runs
         WHERE lower(COALESCE(NULLIF(TRIM(run_kind), ''), 'worker')) = 'worker'
           AND (?1 IS NULL OR created_at >= ?1)"
    } else {
        "SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN lower(status) IN ('done', 'ok', 'success', 'completed') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('error', 'failed', 'timeout') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('stopped', 'cancelled', 'canceled') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(duration_ms), 0),
            COALESCE(MAX(duration_ms), 0),
            0, 0, 0, 0, 0
         FROM telemetry_runs
         WHERE (?1 IS NULL OR created_at >= ?1)"
    };

    conn.query_row(sql, params![since_ms], |row| {
        let total_runs: i64 = row.get(0)?;
        let success_runs: i64 = row.get(1)?;
        let error_runs: i64 = row.get(2)?;
        let stopped_runs: i64 = row.get(3)?;
        let total_duration_ms: i64 = row.get(4)?;
        let max_duration_ms: i64 = row.get(5)?;
        let total_stalls: i64 = row.get(6)?;
        let stalled_runs: i64 = row.get(7)?;
        let auto_settled_runs: i64 = row.get(8)?;
        let total_retries: i64 = row.get(9)?;
        let retried_runs: i64 = row.get(10)?;
        let avg_duration_ms = if total_runs > 0 {
            total_duration_ms / total_runs
        } else {
            0
        };
        Ok(WorkerTelemetryStats {
            total_runs,
            success_runs,
            error_runs,
            stopped_runs,
            failure_rate: compute_rate(error_runs, total_runs),
            total_duration_ms,
            avg_duration_ms,
            max_duration_ms,
            total_stalls,
            stalled_runs,
            auto_settled_runs,
            total_retries,
            retried_runs,
        })
    })
    .map_err(Into::into)
}

fn query_master_telemetry(conn: &Connection, since_ms: Option<i64>) -> Result<MasterTelemetryStats> {
    if !column_exists(conn, "telemetry_runs", "run_kind")? {
        return Ok(MasterTelemetryStats::default());
    }
    conn.query_row(
        "SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN lower(status) IN ('done', 'ok', 'success', 'completed') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('error', 'failed', 'timeout') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('stopped', 'cancelled', 'canceled') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(total_tokens), 0),
            COALESCE(SUM(duration_ms), 0),
            COALESCE(MAX(duration_ms), 0),
            COALESCE(SUM(retry_count), 0)
         FROM telemetry_runs
         WHERE lower(run_kind) = 'master'
           AND (?1 IS NULL OR created_at >= ?1)",
        params![since_ms],
        |row| {
            let total_turns: i64 = row.get(0)?;
            let success_turns: i64 = row.get(1)?;
            let error_turns: i64 = row.get(2)?;
            let cancelled_turns: i64 = row.get(3)?;
            let total_tokens: i64 = row.get(4)?;
            let total_duration_ms: i64 = row.get(5)?;
            let max_duration_ms: i64 = row.get(6)?;
            let total_retries: i64 = row.get(7)?;
            let avg_duration_ms = if total_turns > 0 {
                total_duration_ms / total_turns
            } else {
                0
            };
            Ok(MasterTelemetryStats {
                total_turns,
                success_turns,
                error_turns,
                cancelled_turns,
                failure_rate: compute_rate(error_turns, total_turns),
                total_tokens,
                total_duration_ms,
                avg_duration_ms,
                max_duration_ms,
                total_retries,
            })
        },
    )
    .map_err(Into::into)
}

fn query_mcp_tool_telemetry(conn: &Connection, since_ms: Option<i64>) -> Result<McpTelemetryStats> {
    if !table_exists(conn, "telemetry_tool_calls")? {
        return Ok(McpTelemetryStats::default());
    }

    let (
        total_calls,
        success_calls,
        error_calls,
        validation_error_calls,
        total_duration_ms,
        max_duration_ms,
    ): (i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN ok != 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN ok = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN ok = 0 AND lower(error_kind) IN ('validation', 'control_plane', 'unknown_tool') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(duration_ms), 0),
            COALESCE(MAX(duration_ms), 0)
         FROM telemetry_tool_calls
         WHERE (?1 IS NULL OR created_at >= ?1)",
        params![since_ms],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )?;

    let mut stmt = conn.prepare(
        "SELECT
            COALESCE(NULLIF(TRIM(plane), ''), 'master') AS p,
            COALESCE(NULLIF(TRIM(tool_name), ''), 'unknown') AS tn,
            COUNT(*) AS call_count,
            COALESCE(SUM(CASE WHEN ok != 0 THEN 1 ELSE 0 END), 0) AS success_count,
            COALESCE(SUM(CASE WHEN ok = 0 THEN 1 ELSE 0 END), 0) AS error_count,
            COALESCE(SUM(CASE WHEN ok = 0 AND lower(error_kind) IN ('validation', 'control_plane', 'unknown_tool') THEN 1 ELSE 0 END), 0) AS validation_error_count,
            COALESCE(SUM(duration_ms), 0) AS total_duration_ms,
            COALESCE(MAX(duration_ms), 0) AS max_duration_ms
         FROM telemetry_tool_calls
         WHERE (?1 IS NULL OR created_at >= ?1)
         GROUP BY p, tn
         ORDER BY call_count DESC, error_count DESC, p ASC, tn ASC",
    )?;
    let rows = stmt.query_map(params![since_ms], |row| {
        let call_count: i64 = row.get(2)?;
        let success_count: i64 = row.get(3)?;
        let error_count: i64 = row.get(4)?;
        let validation_error_count: i64 = row.get(5)?;
        let tool_total_duration_ms: i64 = row.get(6)?;
        let tool_max_duration_ms: i64 = row.get(7)?;
        let tool_avg_duration_ms = if call_count > 0 {
            tool_total_duration_ms / call_count
        } else {
            0
        };
        Ok(McpToolTelemetryBreakdown {
            plane: row.get(0)?,
            tool_name: row.get(1)?,
            call_count,
            success_count,
            error_count,
            validation_error_count,
            failure_rate: compute_rate(error_count, call_count),
            total_duration_ms: tool_total_duration_ms,
            avg_duration_ms: tool_avg_duration_ms,
            max_duration_ms: tool_max_duration_ms,
        })
    })?;
    let by_tool = rows.collect::<std::result::Result<Vec<_>, _>>()?;

    let avg_duration_ms = if total_calls > 0 {
        total_duration_ms / total_calls
    } else {
        0
    };

    Ok(McpTelemetryStats {
        total_calls,
        success_calls,
        error_calls,
        validation_error_calls,
        failure_rate: compute_rate(error_calls, total_calls),
        total_duration_ms,
        avg_duration_ms,
        max_duration_ms,
        by_tool,
    })
}

fn query_breakdown(
    conn: &Connection,
    group_expr: &str,
    since_ms: Option<i64>,
) -> Result<Vec<TelemetryBreakdown>> {
    let sql = format!(
        "SELECT
            {group_expr} AS bucket_key,
            COUNT(*) AS run_count,
            SUM(CASE WHEN lower(status) IN ('done', 'ok', 'success', 'completed') THEN 1 ELSE 0 END) AS success_count,
            SUM(CASE WHEN lower(status) IN ('error', 'failed', 'timeout') THEN 1 ELSE 0 END) AS error_count,
            COALESCE(SUM(input_tokens), 0) AS input_tokens,
            COALESCE(SUM(output_tokens), 0) AS output_tokens,
            COALESCE(SUM(total_tokens), 0) AS total_tokens,
            COALESCE(SUM(duration_ms), 0) AS total_duration_ms
         FROM telemetry_runs
         WHERE (?1 IS NULL OR created_at >= ?1)
         GROUP BY bucket_key
         ORDER BY total_tokens DESC, run_count DESC, bucket_key ASC"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![since_ms], |row| {
        let run_count: i64 = row.get(1)?;
        let total_duration_ms: i64 = row.get(7)?;
        let avg_duration_ms = if run_count > 0 {
            total_duration_ms / run_count
        } else {
            0
        };
        Ok(TelemetryBreakdown {
            key: row.get(0)?,
            run_count,
            success_count: row.get(2)?,
            error_count: row.get(3)?,
            input_tokens: row.get(4)?,
            output_tokens: row.get(5)?,
            total_tokens: row.get(6)?,
            total_duration_ms,
            avg_duration_ms,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// Computes overall and per-project / per-provider / per-model telemetry statistics.
pub fn summarize_telemetry(conn: &Connection, since_ms: Option<i64>) -> Result<TelemetrySummary> {
    let (
        total_runs,
        success_runs,
        error_runs,
        total_input_tokens,
        total_output_tokens,
        total_tokens,
        total_duration_ms,
    ): (i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN lower(status) IN ('done', 'ok', 'success', 'completed') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN lower(status) IN ('error', 'failed', 'timeout') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(total_tokens), 0),
            COALESCE(SUM(duration_ms), 0)
         FROM telemetry_runs
         WHERE (?1 IS NULL OR created_at >= ?1)",
        params![since_ms],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        },
    )?;

    let avg_duration_ms = if total_runs > 0 {
        total_duration_ms / total_runs
    } else {
        0
    };

    let by_project = query_breakdown(
        conn,
        "COALESCE(NULLIF(TRIM(project_id), ''), 'unassigned')",
        since_ms,
    )?;
    let by_provider = query_breakdown(
        conn,
        "COALESCE(NULLIF(TRIM(provider), ''), 'unknown')",
        since_ms,
    )?;
    let by_model = query_breakdown(
        conn,
        "COALESCE(NULLIF(TRIM(model), ''), 'default')",
        since_ms,
    )?;

    let worker = query_worker_telemetry(conn, since_ms)?;
    let master = query_master_telemetry(conn, since_ms)?;
    let mcp_tools = query_mcp_tool_telemetry(conn, since_ms)?;

    Ok(TelemetrySummary {
        total_runs,
        success_runs,
        error_runs,
        total_input_tokens,
        total_output_tokens,
        total_tokens,
        total_duration_ms,
        avg_duration_ms,
        by_project,
        by_provider,
        by_model,
        worker,
        master,
        mcp_tools,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v14_autonomy_migration_upgrade_and_idempotency() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v13: Vec<Migration> = all_migrations()
            .iter()
            .copied()
            .filter(|m| m.version <= 13)
            .collect();
        run_migration_list(&conn, &up_to_v13).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 13);

        // Pre-add one column manually to verify ensure_column idempotency during v14 upgrade
        conn.execute("ALTER TABLE projects ADD COLUMN verify_command TEXT", [])
            .unwrap();

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 13);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (14..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        // Verify all v14 columns on projects & tasks
        for col in ["verify_command", "delivery_policy", "autonomy_override"] {
            assert!(
                column_exists(&conn, "projects", col).unwrap(),
                "expected projects.{col}"
            );
        }
        for col in [
            "verify_retries_used",
            "inherit_workdir_from",
            "workflow_run_id",
            "workflow_step_id",
        ] {
            assert!(
                column_exists(&conn, "tasks", col).unwrap(),
                "expected tasks.{col}"
            );
        }

        // Verify all 4 new tables exist
        for tbl in [
            "task_verifications",
            "workflow_runs",
            "workflow_steps",
            "project_runbooks",
        ] {
            assert!(
                table_exists(&conn, tbl).unwrap(),
                "expected table {tbl}"
            );
        }

        // Verify default autonomy settings seeded
        for (k, expected) in [
            ("default_autonomy_level", "milestone"),
            ("max_auto_verify_retries", "2"),
            ("max_auto_orchestrator_hops", "5"),
            ("auto_settle_stalled_tools", "true"),
        ] {
            let val: String = conn
                .query_row(
                    "SELECT value FROM app_settings WHERE key = ?1",
                    params![k],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(val, expected);
        }

        // Re-running migrations is a pure no-op
        let second = run_migrations(&conn).unwrap();
        assert_eq!(second.from_version, LATEST_SCHEMA_VERSION);
        assert_eq!(second.to_version, LATEST_SCHEMA_VERSION);
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v15_consolidates_legacy_plan_and_accept_edits_to_auto() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v14: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 14)
            .collect();
        run_migration_list(&conn, &up_to_v14).unwrap();

        conn.execute(
            "INSERT OR REPLACE INTO app_settings (key, value) VALUES ('default_worker_mode', 'accept-edits')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, description, default_mode, created_at)
             VALUES ('p1', 'demo', '/tmp/demo', '', 'plan', 1),
                    ('p2', 'turbo-proj', '/tmp/t', '', 'turbo', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (id, project_id, title, prompt, status, mode, isolation_type, workdir, created_at, updated_at, last_activity_at)
             VALUES ('t1', 'p1', 'Plan task', 'audit', 'done', 'plan', 'direct', '/tmp/demo', 1, 1, 1),
                    ('t2', 'p1', 'Accept task', 'edit', 'done', 'accept-edits', 'direct', '/tmp/demo', 2, 2, 2),
                    ('t3', 'p2', 'Turbo task', 'ship', 'done', 'turbo', 'worktree', '/tmp/t', 3, 3, 3)",
            [],
        )
        .unwrap();

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 14);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (15..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        let default_mode: String = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'default_worker_mode'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(default_mode, "auto");

        let p1_mode: String = conn
            .query_row("SELECT default_mode FROM projects WHERE id = 'p1'", [], |r| r.get(0))
            .unwrap();
        let p2_mode: String = conn
            .query_row("SELECT default_mode FROM projects WHERE id = 'p2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(p1_mode, "auto");
        assert_eq!(p2_mode, "turbo");

        let t1_mode: String = conn
            .query_row("SELECT mode FROM tasks WHERE id = 't1'", [], |r| r.get(0))
            .unwrap();
        let t2_mode: String = conn
            .query_row("SELECT mode FROM tasks WHERE id = 't2'", [], |r| r.get(0))
            .unwrap();
        let t3_mode: String = conn
            .query_row("SELECT mode FROM tasks WHERE id = 't3'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(t1_mode, "auto");
        assert_eq!(t2_mode, "auto");
        assert_eq!(t3_mode, "turbo");
    }

    #[test]
    fn test_v16_project_backlog_and_pending_continuations_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v15: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 15)
            .collect();
        run_migration_list(&conn, &up_to_v15).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 15);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 15);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (16..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        assert!(table_exists(&conn, "project_backlog_items").unwrap());
        assert!(table_exists(&conn, "pending_continuations").unwrap());
        for col in [
            "id",
            "project_id",
            "title",
            "description",
            "status",
            "priority",
            "user_commitment",
            "linked_task_id",
            "linked_team_id",
            "linked_workflow_run_id",
            "sort_order",
            "created_at",
            "updated_at",
            "completed_at",
        ] {
            assert!(
                column_exists(&conn, "project_backlog_items", col).unwrap(),
                "expected project_backlog_items.{col}"
            );
        }
        for col in [
            "id",
            "session_id",
            "trigger_ids_json",
            "goal",
            "backlog_item_id",
            "created_at",
            "updated_at",
        ] {
            assert!(
                column_exists(&conn, "pending_continuations", col).unwrap(),
                "expected pending_continuations.{col}"
            );
        }

        // Re-running is idempotent
        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v17_observability_telemetry_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v16: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 16)
            .collect();
        run_migration_list(&conn, &up_to_v16).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 16);

        // Seed a legacy v16 telemetry_runs row to verify lossless upgrade defaults
        conn.execute(
            "INSERT INTO telemetry_runs (id, task_id, project_id, provider, model, status, input_tokens, output_tokens, total_tokens, duration_ms, created_at)
             VALUES ('legacy-run-1', 't-old', 'p-old', 'agy', 'gemini', 'done', 100, 50, 150, 1200, 500)",
            [],
        )
        .unwrap();

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 16);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (17..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        for col in ["run_kind", "stall_count", "retry_count", "auto_settled"] {
            assert!(
                column_exists(&conn, "telemetry_runs", col).unwrap(),
                "expected telemetry_runs.{col}"
            );
        }
        assert!(table_exists(&conn, "telemetry_tool_calls").unwrap());

        let (kind, stalls, retries, settled): (String, i64, i64, i64) = conn
            .query_row(
                "SELECT run_kind, stall_count, retry_count, auto_settled FROM telemetry_runs WHERE id = 'legacy-run-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(kind, "worker");
        assert_eq!(stalls, 0);
        assert_eq!(retries, 0);
        assert_eq!(settled, 0);

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v18_task_ci_states_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v17: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 17)
            .collect();
        run_migration_list(&conn, &up_to_v17).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 17);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 17);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (18..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        assert!(table_exists(&conn, "task_ci_states").unwrap());
        for col in [
            "task_id",
            "pr_url",
            "head_sha",
            "status",
            "total_checks",
            "passed_checks",
            "failed_checks",
            "pending_checks",
            "failed_check_names_json",
            "failure_summary",
            "run_id",
            "heal_blocked_reason",
            "heal_attempts_for_sha",
            "last_healed_sha",
            "checked_at",
            "updated_at",
        ] {
            assert!(
                column_exists(&conn, "task_ci_states", col).unwrap(),
                "expected task_ci_states.{col}"
            );
        }

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v19_backfill_self_closing_ui_cards_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v18: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 18)
            .collect();
        run_migration_list(&conn, &up_to_v18).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 18);

        // Seed a persisted assistant message where `<ui_cards type="tasks" ids="..." />`
        // leaked into `content`, plus a user message and a backticked mention that must stay intact.
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, created_at)
             VALUES (?1, 'assistant', ?2, '[\"team:tm-1\"]', '[]', '[{\"type\":\"projects\"}]', '[{\"label\":\"查看\",\"prompt\":\"查看\",\"send\":true}]', 100)",
            params![
                "msg-leaked",
                "已为你整理相关任务。\n<ui_cards type=\"tasks\" ids=\"t-1,t-2\" />"
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, created_at)
             VALUES (?1, 'user', ?2, '[]', '[]', '[]', '[]', 101)",
            params!["msg-user", "请修复 <ui_cards type=\"tasks\" ids=\"t-1\" /> 问题"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, ui_cards_json, next_actions_json, created_at)
             VALUES (?1, 'assistant', ?2, '[]', '[]', '[]', '[]', 102)",
            params![
                "msg-backticked",
                "已在解析器中兼容 `<ui_cards type=\"tasks\" ids=\"t-1\" />` 语法。"
            ],
        )
        .unwrap();

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 18);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (19..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        let (clean_content, cards_raw, actions_raw): (String, String, String) = conn
            .query_row(
                "SELECT content, ui_cards_json, next_actions_json FROM master_messages WHERE id = 'msg-leaked'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(clean_content, "已为你整理相关任务。");
        let cards: Vec<serde_json::Value> = serde_json::from_str(&cards_raw).unwrap();
        assert_eq!(
            cards,
            vec![
                serde_json::json!({ "type": "tasks", "taskIds": ["t-1", "t-2"] }),
                serde_json::json!({ "type": "projects" }),
            ]
        );
        let actions: Vec<serde_json::Value> = serde_json::from_str(&actions_raw).unwrap();
        assert_eq!(actions.len(), 1);

        let user_content: String = conn
            .query_row(
                "SELECT content FROM master_messages WHERE id = 'msg-user'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(user_content.contains("<ui_cards type=\"tasks\" ids=\"t-1\" />"));

        let backticked_content: String = conn
            .query_row(
                "SELECT content FROM master_messages WHERE id = 'msg-backticked'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(backticked_content.contains("`<ui_cards type=\"tasks\" ids=\"t-1\" />`"));

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v20_task_workspace_baseline_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v19: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 19)
            .collect();
        run_migration_list(&conn, &up_to_v19).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 19);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 19);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (20..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        for col in [
            "baseline_head_sha",
            "baseline_tree_hash",
            "workspace_mutated",
        ] {
            assert!(
                column_exists(&conn, "tasks", col).unwrap(),
                "expected tasks.{col}"
            );
        }

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v21_ui_action_stats_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v20: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 20)
            .collect();
        run_migration_list(&conn, &up_to_v20).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 20);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 20);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (21..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        assert!(table_exists(&conn, "ui_action_stats").unwrap());
        for col in ["action_id", "surface", "click_count", "last_clicked_at"] {
            assert!(
                column_exists(&conn, "ui_action_stats", col).unwrap(),
                "expected ui_action_stats.{col}"
            );
        }

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v22_team_conclusion_and_workspace_access_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v21: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 21)
            .collect();
        run_migration_list(&conn, &up_to_v21).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 21);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 21);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (22..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        for col in [
            "conclusion_markdown",
            "conclusion_source",
            "conclusion_author",
            "conclusion_updated_at",
        ] {
            assert!(
                column_exists(&conn, "teams", col).unwrap(),
                "expected teams.{col}"
            );
        }
        assert!(
            column_exists(&conn, "team_messages", "is_conclusion").unwrap(),
            "expected team_messages.is_conclusion"
        );
        for col in ["access_mode", "mounted_task_ids_json"] {
            assert!(
                column_exists(&conn, "tasks", col).unwrap(),
                "expected tasks.{col}"
            );
        }

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v23_worktree_cleanup_queue_and_merged_pr_sha_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v22: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 22)
            .collect();
        run_migration_list(&conn, &up_to_v22).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 22);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 22);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (23..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        assert!(column_exists(&conn, "tasks", "merged_pr_head_sha").unwrap());
        assert!(table_exists(&conn, "pending_worktree_cleanups").unwrap());
        for col in [
            "id",
            "project_id",
            "team_id",
            "workdir",
            "branch_name",
            "base_branch",
            "owner_task_ids_json",
            "member_task_ids_json",
            "member_labels_json",
            "status",
            "reason",
            "attempts",
            "created_at",
            "updated_at",
        ] {
            assert!(
                column_exists(&conn, "pending_worktree_cleanups", col).unwrap(),
                "expected pending_worktree_cleanups.{col}"
            );
        }

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }

    #[test]
    fn test_v24_task_context_refs_migration_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        let up_to_v23: Vec<Migration> = MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= 23)
            .collect();
        run_migration_list(&conn, &up_to_v23).unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), 23);

        let report = run_migrations(&conn).unwrap();
        assert_eq!(report.from_version, 23);
        assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
        assert_eq!(
            report.applied_versions,
            (24..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
        );

        assert!(table_exists(&conn, "task_context_refs").unwrap());
        for col in ["task_id", "source_kind", "source_id", "created_at"] {
            assert!(
                column_exists(&conn, "task_context_refs", col).unwrap(),
                "expected task_context_refs.{col}"
            );
        }

        let second = run_migrations(&conn).unwrap();
        assert!(second.applied_versions.is_empty());
    }
}
