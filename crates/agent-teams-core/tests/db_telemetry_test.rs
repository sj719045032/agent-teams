use agent_teams_core::dag::{build_handoff_context, TaskDag, UpstreamTaskResult};
use agent_teams_core::diagnostics::{
    collect_diagnostic_bundle, export_diagnostic_bundle, render_diagnostic_markdown,
    sanitize_json_value, sanitize_sensitive_text, DiagnosticBundle, DEFAULT_RECENT_LOG_LINES,
};
use agent_teams_core::migrations::{
    all_migrations, assign_unscoped_messages_to_session, build_compaction_prompt, column_exists,
    create_master_session, current_schema_version, delete_master_session, ensure_column,
    get_master_session, list_audit_logs, list_master_sessions, record_audit_log,
    record_mcp_tool_call, record_telemetry_run, run_migration_list, run_migrations,
    summarize_telemetry, table_exists, update_master_session, McpToolCallTelemetry, Migration,
    SessionMessage, TelemetryRun, TelemetryRunKind, LATEST_SCHEMA_VERSION,
};
use rusqlite::{params, Connection};
use serde_json::json;
use std::collections::HashMap;
use uuid::Uuid;

// =========================================================================
// 1. Migrations, Master Sessions & Telemetry Tests
// =========================================================================

#[test]
fn test_fresh_db_migrates_v0_to_latest() {
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(current_schema_version(&conn).unwrap(), 0);
    assert_eq!(all_migrations().len(), LATEST_SCHEMA_VERSION as usize);

    let report = run_migrations(&conn).unwrap();
    assert_eq!(report.from_version, 0);
    assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(report.latest_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        report.applied_versions,
        (1..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    assert_eq!(report.applied_names.len(), LATEST_SCHEMA_VERSION as usize);
    assert_eq!(current_schema_version(&conn).unwrap(), LATEST_SCHEMA_VERSION);

    // Core + v3 + v4 + v5 tables exist
    for table in [
        "projects",
        "tasks",
        "task_events",
        "master_messages",
        "attachments",
        "app_settings",
        "master_sessions",
        "task_dependencies",
        "teams",
        "team_messages",
        "audit_logs",
        "telemetry_runs",
    ] {
        assert!(
            table_exists(&conn, table).unwrap(),
            "expected table {table} to exist"
        );
    }

    // v2 & v6 task columns
    for col in [
        "provider",
        "duration_ms",
        "estimated_cost_usd",
        "parent_task_id",
        "pr_url",
    ] {
        assert!(
            column_exists(&conn, "tasks", col).unwrap(),
            "expected tasks.{col} to exist"
        );
    }

    // v3 master_messages.session_id & v7 team_messages.attachments_json
    assert!(column_exists(&conn, "master_messages", "session_id").unwrap());
    assert!(column_exists(&conn, "team_messages", "attachments_json").unwrap());

    // v2/v13 default settings seeded (v13 upgrades legacy "4" -> "auto")
    for (key, expected) in [
        ("language", "zh-CN"),
        ("default_worker_provider", "agy"),
        ("master_provider", "agy"),
        ("max_concurrent_workers", "auto"),
    ] {
        let val: String = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(val, expected);
    }

    // ensure_column is idempotent on existing columns
    assert!(!ensure_column(&conn, "tasks", "provider", "TEXT NOT NULL DEFAULT 'agy'").unwrap());
}

#[test]
fn test_legacy_db_upgrades_losslessly() {
    let conn = Connection::open_in_memory().unwrap();

    // Simulate an old pre-migration v0 database missing newer baseline columns
    // (projects.default_instructions, tasks.model, master_messages.attachments_json, task_events.attachments_json).
    conn.execute_batch(
        "
        CREATE TABLE projects (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            path TEXT NOT NULL UNIQUE,
            description TEXT NOT NULL DEFAULT '',
            default_mode TEXT NOT NULL DEFAULT 'turbo',
            init_script TEXT,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE tasks (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            title TEXT NOT NULL,
            prompt TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'queued',
            mode TEXT NOT NULL DEFAULT 'turbo',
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

        CREATE TABLE task_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id TEXT NOT NULL,
            event_type TEXT NOT NULL,
            step_index INTEGER,
            step_type TEXT,
            content TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE master_messages (
            id TEXT PRIMARY KEY,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            related_task_ids TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        ",
    )
    .unwrap();

    // Seed pre-existing user data that must survive migration completely untouched
    conn.execute(
        "INSERT INTO projects (id, name, path, description, default_mode, created_at)
         VALUES ('proj-legacy', 'Legacy App', '/tmp/legacy-app', 'old repo', 'auto', 1000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tasks (id, project_id, title, prompt, status, mode, isolation_type, workdir, total_tokens, last_activity_at, created_at, updated_at)
         VALUES ('task-legacy', 'proj-legacy', 'Old Task', 'fix bug', 'done', 'turbo', 'direct', '/tmp/legacy-app', 2500, 1001, 1000, 1001)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO master_messages (id, role, content, related_task_ids, created_at)
         VALUES ('msg-legacy', 'user', 'hello legacy master', '[\"task-legacy\"]', 1002)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO app_settings (key, value) VALUES ('language', 'en-US')",
        [],
    )
    .unwrap();

    let report = run_migrations(&conn).unwrap();
    assert_eq!(report.from_version, 0);
    assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        report.applied_versions,
        (1..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );

    // Verify existing project & task rows survived and gained default values for new columns
    let (proj_name, default_instructions): (String, String) = conn
        .query_row(
            "SELECT name, default_instructions FROM projects WHERE id = 'proj-legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(proj_name, "Legacy App");
    assert_eq!(default_instructions, "");

    let (title, model, provider, duration_ms, est_cost, total_tokens): (
        String,
        String,
        String,
        i64,
        f64,
        i64,
    ) = conn
        .query_row(
            "SELECT title, model, provider, duration_ms, estimated_cost_usd, total_tokens FROM tasks WHERE id = 'task-legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(title, "Old Task");
    assert_eq!(model, "");
    assert_eq!(provider, "agy");
    assert_eq!(duration_ms, 0);
    assert!((est_cost - 0.0).abs() < f64::EPSILON);
    assert_eq!(total_tokens, 2500);

    // Existing custom setting was NOT overwritten, while missing settings were seeded
    let lang: String = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'language'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(lang, "en-US");

    let max_workers: String = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'max_concurrent_workers'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_workers, "auto");

    // Legacy message survived and can be adopted into a new session
    let session = create_master_session(&conn, "Default Session", None).unwrap();
    let adopted = assign_unscoped_messages_to_session(&conn, &session.id).unwrap();
    assert_eq!(adopted, 1);

    let msg_session_id: Option<String> = conn
        .query_row(
            "SELECT session_id FROM master_messages WHERE id = 'msg-legacy'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(msg_session_id.as_deref(), Some(session.id.as_str()));
}

#[test]
fn test_migrations_idempotency_rollback_and_future_version_guard() {
    let conn = Connection::open_in_memory().unwrap();
    let first = run_migrations(&conn).unwrap();
    assert_eq!(
        first.applied_versions,
        (1..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );

    let second = run_migrations(&conn).unwrap();
    assert_eq!(second.from_version, LATEST_SCHEMA_VERSION);
    assert_eq!(second.to_version, LATEST_SCHEMA_VERSION);
    assert!(second.applied_versions.is_empty());
    assert!(second.applied_names.is_empty());

    // Simulate a v5 database that ALREADY had `pr_url` added manually before v6+v7 run:
    // migration v5 -> v7 must succeed idempotently without failing on duplicate column.
    let pre_altered = Connection::open_in_memory().unwrap();
    let up_to_v5: Vec<Migration> = all_migrations()
        .iter()
        .copied()
        .filter(|m| m.version <= 5)
        .collect();
    run_migration_list(&pre_altered, &up_to_v5).unwrap();
    assert_eq!(current_schema_version(&pre_altered).unwrap(), 5);
    assert!(!column_exists(&pre_altered, "tasks", "pr_url").unwrap());
    assert!(!column_exists(&pre_altered, "team_messages", "attachments_json").unwrap());
    pre_altered
        .execute("ALTER TABLE tasks ADD COLUMN pr_url TEXT", [])
        .unwrap();
    assert!(column_exists(&pre_altered, "tasks", "pr_url").unwrap());
    let upgraded = run_migrations(&pre_altered).unwrap();
    assert_eq!(upgraded.from_version, 5);
    assert_eq!(upgraded.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        upgraded.applied_versions,
        (6..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    assert!(column_exists(&pre_altered, "master_messages", "quoted_message_id").unwrap());
    assert!(column_exists(&pre_altered, "tasks", "pr_url").unwrap());
    assert!(column_exists(&pre_altered, "team_messages", "attachments_json").unwrap());
    assert!(column_exists(&pre_altered, "master_messages", "client_message_id").unwrap());
    assert!(column_exists(&pre_altered, "master_messages", "ui_cards_json").unwrap());
    assert!(column_exists(&pre_altered, "master_messages", "next_actions_json").unwrap());
    assert!(column_exists(&pre_altered, "projects", "kind").unwrap());

    // Simulate a v6 database that ALREADY had `team_messages.attachments_json` added manually:
    // migration v6 -> v9 must succeed idempotently without failing on duplicate column.
    let pre_v7 = Connection::open_in_memory().unwrap();
    let up_to_v6: Vec<Migration> = all_migrations()
        .iter()
        .copied()
        .filter(|m| m.version <= 6)
        .collect();
    run_migration_list(&pre_v7, &up_to_v6).unwrap();
    assert_eq!(current_schema_version(&pre_v7).unwrap(), 6);
    assert!(!column_exists(&pre_v7, "team_messages", "attachments_json").unwrap());
    pre_v7
        .execute(
            "ALTER TABLE team_messages ADD COLUMN attachments_json TEXT NOT NULL DEFAULT '[]'",
            [],
        )
        .unwrap();
    let upgraded_v7 = run_migrations(&pre_v7).unwrap();
    assert_eq!(upgraded_v7.from_version, 6);
    assert_eq!(upgraded_v7.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        upgraded_v7.applied_versions,
        (7..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    assert!(column_exists(&pre_v7, "team_messages", "attachments_json").unwrap());
    assert!(column_exists(&pre_v7, "master_messages", "client_message_id").unwrap());
    assert!(column_exists(&pre_v7, "master_messages", "ui_cards_json").unwrap());

    // Simulate a v7 database upgrading to v9 (idempotent when client_message_id already exists)
    let pre_v8 = Connection::open_in_memory().unwrap();
    let up_to_v7: Vec<Migration> = all_migrations()
        .iter()
        .copied()
        .filter(|m| m.version <= 7)
        .collect();
    run_migration_list(&pre_v8, &up_to_v7).unwrap();
    assert_eq!(current_schema_version(&pre_v8).unwrap(), 7);
    assert!(!column_exists(&pre_v8, "master_messages", "client_message_id").unwrap());
    pre_v8
        .execute("ALTER TABLE master_messages ADD COLUMN client_message_id TEXT", [])
        .unwrap();
    let upgraded_v8 = run_migrations(&pre_v8).unwrap();
    assert_eq!(upgraded_v8.from_version, 7);
    assert_eq!(upgraded_v8.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        upgraded_v8.applied_versions,
        (8..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    assert!(column_exists(&pre_v8, "master_messages", "client_message_id").unwrap());
    assert!(column_exists(&pre_v8, "master_messages", "ui_cards_json").unwrap());
    assert!(column_exists(&pre_v8, "master_messages", "next_actions_json").unwrap());

    // Simulate a v8 database with legacy XML directive tags + UTF-8 Chinese text + backticked mention:
    // migration v8 -> v9 must losslessly backfill `ui_cards_json` / `next_actions_json` and clean `content`.
    let pre_v9 = Connection::open_in_memory().unwrap();
    let up_to_v8: Vec<Migration> = all_migrations()
        .iter()
        .copied()
        .filter(|m| m.version <= 8)
        .collect();
    run_migration_list(&pre_v9, &up_to_v8).unwrap();
    assert_eq!(current_schema_version(&pre_v9).unwrap(), 8);
    assert!(!column_exists(&pre_v9, "master_messages", "ui_cards_json").unwrap());

    pre_v9
        .execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, created_at)
             VALUES (?1, 'assistant', ?2, '[]', '[]', 100)",
            rusqlite::params![
                "legacy-assistant",
                "禁止在 `<next_actions>` 中引导新建 worktree，完成后会自动回调汇报。\n<ui_cards>[{\"type\":\"tasks\",\"filter\":\"active\"}]</ui_cards>\n<next_actions>[{\"label\":\"查看进展\",\"prompt\":\"查看当前进展\",\"send\":true}]</next_actions>"
            ],
        )
        .unwrap();
    pre_v9
        .execute(
            "INSERT INTO master_messages (id, role, content, related_task_ids, attachments_json, created_at)
             VALUES (?1, 'user', ?2, '[]', '[]', 101)",
            rusqlite::params![
                "legacy-user",
                "请不要改我贴的 <ui_cards>[{\"type\":\"tasks\"}]</ui_cards>"
            ],
        )
        .unwrap();

    let upgraded_v9 = run_migrations(&pre_v9).unwrap();
    assert_eq!(upgraded_v9.from_version, 8);
    assert_eq!(upgraded_v9.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        upgraded_v9.applied_versions,
        (9..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    assert!(column_exists(&pre_v9, "projects", "kind").unwrap());
    assert!(column_exists(&pre_v9, "tasks", "latest_step_kind").unwrap());

    // Verify v10 -> v11 migration losslessly strips legacy "💭 " emoji prefix and sets latest_step_kind = 'thinking'
    let pre_v11 = Connection::open_in_memory().unwrap();
    let up_to_v10: Vec<Migration> = all_migrations()
        .iter()
        .copied()
        .filter(|m| m.version <= 10)
        .collect();
    run_migration_list(&pre_v11, &up_to_v10).unwrap();
    assert_eq!(current_schema_version(&pre_v11).unwrap(), 10);
    pre_v11
        .execute(
            "INSERT INTO projects (id, name, path, description, default_mode, default_instructions, created_at, kind)
             VALUES ('p-v10', 'demo', '/tmp/demo', '', 'turbo', '', 1, 'user')",
            [],
        )
        .unwrap();
    pre_v11
        .execute(
            "INSERT INTO tasks (id, project_id, title, prompt, status, mode, model, provider, isolation_type, workdir, latest_step_text, total_tokens, diff_files_count, diff_additions, diff_deletions, last_activity_at, created_at, updated_at)
             VALUES ('t-thinking', 'p-v10', 't', 'p', 'running', 'turbo', '', 'agy', 'direct', '/tmp/demo', '💭 CoreDNS rewrite rules', 0, 0, 0, 0, 1, 1, 1)",
            [],
        )
        .unwrap();
    pre_v11
        .execute(
            "INSERT INTO tasks (id, project_id, title, prompt, status, mode, model, provider, isolation_type, workdir, latest_step_text, total_tokens, diff_files_count, diff_additions, diff_deletions, last_activity_at, created_at, updated_at)
             VALUES ('t-step', 'p-v10', 't2', 'p2', 'running', 'turbo', '', 'agy', 'direct', '/tmp/demo', '执行命令: cargo test', 0, 0, 0, 0, 1, 1, 1)",
            [],
        )
        .unwrap();
    let upgraded_v11 = run_migrations(&pre_v11).unwrap();
    assert_eq!(
        upgraded_v11.applied_versions,
        (11..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    let (think_text, think_kind): (String, String) = pre_v11
        .query_row(
            "SELECT latest_step_text, latest_step_kind FROM tasks WHERE id = 't-thinking'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(think_text, "CoreDNS rewrite rules");
    assert_eq!(think_kind, "thinking");
    let (step_text, step_kind): (String, String) = pre_v11
        .query_row(
            "SELECT latest_step_text, latest_step_kind FROM tasks WHERE id = 't-step'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(step_text, "执行命令: cargo test");
    assert_eq!(step_kind, "step");

    let (a_content, a_cards_json, a_actions_json): (String, String, String) = pre_v9
        .query_row(
            "SELECT content, ui_cards_json, next_actions_json FROM master_messages WHERE id = 'legacy-assistant'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        a_content,
        "禁止在 `<next_actions>` 中引导新建 worktree，完成后会自动回调汇报。"
    );
    let a_cards: Vec<serde_json::Value> = serde_json::from_str(&a_cards_json).unwrap();
    let a_actions: Vec<agent_teams_core::directives::NextActionChip> =
        serde_json::from_str(&a_actions_json).unwrap();
    assert_eq!(a_cards.len(), 1);
    assert_eq!(a_cards[0]["type"], "tasks");
    assert_eq!(a_actions.len(), 1);
    assert_eq!(a_actions[0].label, "查看进展");

    let (u_content, u_cards_json, u_actions_json): (String, String, String) = pre_v9
        .query_row(
            "SELECT content, ui_cards_json, next_actions_json FROM master_messages WHERE id = 'legacy-user'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(u_content.contains("<ui_cards>"));
    assert_eq!(u_cards_json, "[]");
    assert_eq!(u_actions_json, "[]");

    // Atomic rollback test: a failing next migration must leave both table and user_version untouched
    fn failing_next(conn: &Connection) -> anyhow::Result<()> {
        conn.execute("CREATE TABLE should_roll_back (id INTEGER PRIMARY KEY)", [])?;
        anyhow::bail!("simulated migration failure")
    }
    let custom = [Migration {
        version: LATEST_SCHEMA_VERSION + 1,
        name: "failing_next",
        up: failing_next,
    }];
    let err = run_migration_list(&conn, &custom).unwrap_err();
    assert!(err.to_string().contains("rolled back"));
    assert_eq!(current_schema_version(&conn).unwrap(), LATEST_SCHEMA_VERSION);
    assert!(!table_exists(&conn, "should_roll_back").unwrap());

    // Future schema version guard
    conn.execute_batch("PRAGMA user_version = 99;").unwrap();
    let err = run_migrations(&conn).unwrap_err();
    assert!(err.to_string().contains("newer than supported"));
}

#[test]
fn test_master_sessions_crud_and_compaction_prompt() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();

    let s1 = create_master_session(&conn, "  架构规划会话  ", Some("conv-1")).unwrap();
    assert_eq!(s1.title, "架构规划会话");
    assert_eq!(s1.conversation_id.as_deref(), Some("conv-1"));
    assert!(!s1.archived);

    let s2 = create_master_session(&conn, "", None).unwrap();
    assert_eq!(s2.title, "未命名会话");

    // Get & update
    let fetched = get_master_session(&conn, &s1.id).unwrap().unwrap();
    assert_eq!(fetched.id, s1.id);

    let updated = update_master_session(
        &conn,
        &s1.id,
        Some("Wave 2 总控会话"),
        Some("已完成迁移与 DAG 讨论"),
        Some(Some("conv-1-updated")),
        Some(true),
    )
    .unwrap();
    assert!(updated);

    let after = get_master_session(&conn, &s1.id).unwrap().unwrap();
    assert_eq!(after.title, "Wave 2 总控会话");
    assert_eq!(after.summary, "已完成迁移与 DAG 讨论");
    assert_eq!(after.conversation_id.as_deref(), Some("conv-1-updated"));
    assert!(after.archived);

    // List active vs including archived
    let active_only = list_master_sessions(&conn, false).unwrap();
    assert_eq!(active_only.len(), 1);
    assert_eq!(active_only[0].id, s2.id);

    let all_sessions = list_master_sessions(&conn, true).unwrap();
    assert_eq!(all_sessions.len(), 2);

    // Delete session
    assert!(delete_master_session(&conn, &s1.id).unwrap());
    assert!(!delete_master_session(&conn, &s1.id).unwrap());
    assert!(get_master_session(&conn, &s1.id).unwrap().is_none());

    // Compaction prompt builder
    assert_eq!(build_compaction_prompt(&[]), "");

    let long_chinese = "这是一段很长的中文讨论内容。".repeat(80);
    let msgs = vec![
        SessionMessage {
            role: "user".to_string(),
            content: "请为 Agent Teams 设计 v4 schema 和 DAG 引擎".to_string(),
            created_at: 100,
        },
        SessionMessage {
            role: "assistant".to_string(),
            content: long_chinese,
            created_at: 200,
        },
        SessionMessage {
            role: "system_event".to_string(),
            content: "Task T-101 completed on branch feat/migrations".to_string(),
            created_at: 300,
        },
    ];
    let prompt = build_compaction_prompt(&msgs);
    assert!(prompt.contains("<SESSION_TRANSCRIPT count=\"3\">"));
    assert!(prompt.contains("[#1 USER]"));
    assert!(prompt.contains("[#2 ASSISTANT]"));
    assert!(prompt.contains("...(truncated)"));
    assert!(prompt.contains("[#3 SYSTEM]"));
    assert!(prompt.contains("</SESSION_TRANSCRIPT>"));
}

#[test]
fn test_audit_logs_and_telemetry_summary() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();

    // Audit logs
    let id1 = record_audit_log(
        &conn,
        Some("task-1"),
        "shell_exec",
        "rm -rf /",
        "denied",
        "blocked by destructive command guardrail",
    )
    .unwrap();
    let id2 = record_audit_log(
        &conn,
        Some("task-2"),
        "shell_exec",
        "cargo test",
        "allowed",
        "safe test command",
    )
    .unwrap();
    assert!(id2 > id1);

    let task1_logs = list_audit_logs(&conn, Some("task-1"), 10).unwrap();
    assert_eq!(task1_logs.len(), 1);
    assert_eq!(task1_logs[0].decision, "denied");
    assert_eq!(task1_logs[0].action, "shell_exec");
    assert_eq!(task1_logs[0].target, "rm -rf /");
    assert_eq!(task1_logs[0].task_id.as_deref(), Some("task-1"));
    assert!(!task1_logs[0].detail.is_empty());
    assert!(task1_logs[0].created_at > 0);
    assert_eq!(task1_logs[0].id, id1);

    let all_logs = list_audit_logs(&conn, None, 10).unwrap();
    assert_eq!(all_logs.len(), 2);

    // Telemetry runs
    let runs = [
        TelemetryRun {
            id: "run-1".to_string(),
            task_id: Some("task-1".to_string()),
            project_id: Some("proj-a".to_string()),
            provider: "agy".to_string(),
            model: "gemini-2.5-pro".to_string(),
            status: "done".to_string(),
            input_tokens: 1000,
            output_tokens: 500,
            total_tokens: 1500,
            duration_ms: 4000,
            created_at: 1000,
            ..Default::default()
        },
        TelemetryRun {
            id: "run-2".to_string(),
            task_id: Some("task-2".to_string()),
            project_id: Some("proj-a".to_string()),
            provider: "claude".to_string(),
            model: "claude-sonnet-4".to_string(),
            status: "done".to_string(),
            input_tokens: 2000,
            output_tokens: 1000,
            total_tokens: 0, // should auto-sum to 3000
            duration_ms: 6000,
            created_at: 2000,
            ..Default::default()
        },
        TelemetryRun {
            id: "run-3".to_string(),
            task_id: Some("task-3".to_string()),
            project_id: Some("proj-b".to_string()),
            provider: "agy".to_string(),
            model: "gemini-2.5-pro".to_string(),
            status: "error".to_string(),
            input_tokens: 400,
            output_tokens: 100,
            total_tokens: 500,
            duration_ms: 2000,
            created_at: 3000,
            ..Default::default()
        },
    ];
    for r in &runs {
        record_telemetry_run(&conn, r).unwrap();
    }

    let summary = summarize_telemetry(&conn, None).unwrap();
    assert_eq!(summary.total_runs, 3);
    assert_eq!(summary.success_runs, 2);
    assert_eq!(summary.error_runs, 1);
    assert_eq!(summary.total_input_tokens, 3400);
    assert_eq!(summary.total_output_tokens, 1600);
    assert_eq!(summary.total_tokens, 5000);
    assert_eq!(summary.total_duration_ms, 12000);
    assert_eq!(summary.avg_duration_ms, 4000);

    // By project: proj-a (4500 tokens) before proj-b (500 tokens)
    assert_eq!(summary.by_project.len(), 2);
    assert_eq!(summary.by_project[0].key, "proj-a");
    assert_eq!(summary.by_project[0].run_count, 2);
    assert_eq!(summary.by_project[0].total_tokens, 4500);
    assert_eq!(summary.by_project[0].avg_duration_ms, 5000);
    assert_eq!(summary.by_project[1].key, "proj-b");
    assert_eq!(summary.by_project[1].error_count, 1);

    // By provider: claude (3000) before agy (2000)
    assert_eq!(summary.by_provider.len(), 2);
    assert_eq!(summary.by_provider[0].key, "claude");
    assert_eq!(summary.by_provider[0].total_tokens, 3000);
    assert_eq!(summary.by_provider[1].key, "agy");
    assert_eq!(summary.by_provider[1].run_count, 2);
    assert_eq!(summary.by_provider[1].success_count, 1);
    assert_eq!(summary.by_provider[1].error_count, 1);
    assert_eq!(summary.by_provider[1].input_tokens, 1400);
    assert_eq!(summary.by_provider[1].output_tokens, 600);
    assert_eq!(summary.by_provider[1].total_duration_ms, 6000);

    // By model
    assert_eq!(summary.by_model.len(), 2);
    assert_eq!(summary.by_model[0].key, "claude-sonnet-4");
    assert_eq!(summary.by_model[1].key, "gemini-2.5-pro");

    // Time window filter
    let recent = summarize_telemetry(&conn, Some(2000)).unwrap();
    assert_eq!(recent.total_runs, 2);
    assert_eq!(recent.total_tokens, 3500);
}

// =========================================================================
// 2. Task DAG & Upstream Handoff Tests
// =========================================================================

#[test]
fn test_dag_cycle_detection_self_direct_and_three_node() {
    let mut dag = TaskDag::new();

    // Reject empty IDs and self-cycle
    assert!(dag.add_dependency("", "A").is_err());
    let self_err = dag.add_dependency("A", "A").unwrap_err();
    assert!(self_err.to_string().contains("cannot depend on itself"));

    // Direct 2-node cycle: B depends on A; then A depends on B must fail
    dag.add_dependency("B", "A").unwrap();
    // Duplicate edge is idempotent
    dag.add_dependency("B", "A").unwrap();
    let direct_err = dag.add_dependency("A", "B").unwrap_err();
    assert!(direct_err.to_string().contains("cyclic dependency"));

    // 3-node cycle: C depends on B (so C -> B -> A); adding A -> C must fail
    dag.add_dependency("C", "B").unwrap();
    let three_hop_err = dag.add_dependency("A", "C").unwrap_err();
    assert!(three_hop_err.to_string().contains("cyclic dependency"));
    assert_eq!(dag.dependencies_of("A"), Vec::<String>::new());
    assert_eq!(dag.dependents_of("A"), vec!["B".to_string()]);

    // Valid diamond is allowed: D depends on B and C
    dag.add_dependency("D", "B").unwrap();
    dag.add_dependency("D", "C").unwrap();
    assert_eq!(dag.dependencies_of("D"), vec!["B".to_string(), "C".to_string()]);

    // Removing edge allows reversing without cycle
    assert!(dag.remove_dependency("C", "B"));
    assert!(!dag.remove_dependency("C", "B"));
    dag.add_dependency("B", "C").unwrap();
}

#[test]
fn test_dag_ready_tasks_and_topological_order() {
    let mut dag = TaskDag::new();
    dag.add_task("E"); // standalone
    dag.add_dependency("B", "A").unwrap();
    dag.add_dependency("C", "A").unwrap();
    dag.add_dependency("D", "B").unwrap();
    dag.add_dependency("D", "C").unwrap();

    let topo = dag.topological_order().unwrap();
    let pos = |id: &str| topo.iter().position(|x| x == id).unwrap();
    assert!(pos("A") < pos("B"));
    assert!(pos("A") < pos("C"));
    assert!(pos("B") < pos("D"));
    assert!(pos("C") < pos("D"));

    let mut statuses: HashMap<String, String> = [
        ("A", "queued"),
        ("B", "queued"),
        ("C", "queued"),
        ("D", "queued"),
        ("E", "queued"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    // Initially only roots A and E are ready
    assert_eq!(dag.ready_tasks(&statuses), vec!["A", "E"]);

    // Once A is done and E is running, B and C unlock
    statuses.insert("A".to_string(), "done".to_string());
    statuses.insert("E".to_string(), "running".to_string());
    assert_eq!(dag.ready_tasks(&statuses), vec!["B", "C"]);

    // B done, C still running -> D still waits on C
    statuses.insert("B".to_string(), "done".to_string());
    statuses.insert("C".to_string(), "running".to_string());
    assert!(dag.ready_tasks(&statuses).is_empty());

    // C done -> D becomes ready
    statuses.insert("C".to_string(), "done".to_string());
    assert_eq!(dag.ready_tasks(&statuses), vec!["D"]);
}

#[test]
fn test_dag_failed_blockers_direct_and_transitive() {
    let mut dag = TaskDag::new();
    // Chain: A <- B <- C, plus D depends on A and E
    dag.add_dependency("B", "A").unwrap();
    dag.add_dependency("C", "B").unwrap();
    dag.add_dependency("D", "A").unwrap();
    dag.add_dependency("D", "E").unwrap();

    let mut statuses: HashMap<String, String> = [
        ("A", "error"),
        ("B", "queued"),
        ("C", "queued"),
        ("D", "queued"),
        ("E", "done"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    assert_eq!(dag.failed_blockers("B", &statuses), vec!["A"]);
    assert_eq!(dag.failed_blockers("C", &statuses), vec!["A"]);
    assert_eq!(dag.failed_blockers("D", &statuses), vec!["A"]);
    assert!(dag.failed_blockers("A", &statuses).is_empty());

    let blocked = dag.blocked_downstream_tasks(&statuses);
    assert_eq!(blocked.len(), 3);
    assert_eq!(blocked.get("B").unwrap(), &vec!["A".to_string()]);
    assert_eq!(blocked.get("C").unwrap(), &vec!["A".to_string()]);
    assert_eq!(blocked.get("D").unwrap(), &vec!["A".to_string()]);

    // Stopped upstream also blocks downstream
    statuses.insert("A".to_string(), "done".to_string());
    statuses.insert("E".to_string(), "stopped".to_string());
    assert!(dag.failed_blockers("B", &statuses).is_empty());
    assert_eq!(dag.failed_blockers("D", &statuses), vec!["E"]);
}

#[test]
fn test_build_handoff_context() {
    assert_eq!(build_handoff_context(&[]), "");

    let long_summary = "完成了核心接口实现与单元测试。".repeat(200);
    let upstreams = vec![
        UpstreamTaskResult {
            task_id: "task-01".to_string(),
            title: "实现版本化 DB 迁移".to_string(),
            status: "done".to_string(),
            branch_name: Some("feat/db-migrations".to_string()),
            diff_files_count: 3,
            diff_additions: 420,
            diff_deletions: 12,
            final_summary: Some(long_summary),
            changed_files: vec![
                "src-tauri/src/migrations.rs".to_string(),
                "src-tauri/tests/db_telemetry_test.rs".to_string(),
            ],
        },
        UpstreamTaskResult {
            task_id: "task-02".to_string(),
            title: "补齐后端配置".to_string(),
            status: "done".to_string(),
            branch_name: None,
            diff_files_count: 1,
            diff_additions: 15,
            diff_deletions: 0,
            final_summary: None,
            changed_files: vec![],
        },
    ];

    let handoff = build_handoff_context(&upstreams);
    assert!(handoff.starts_with("<UPSTREAM_HANDOFF>"));
    assert!(handoff.ends_with("</UPSTREAM_HANDOFF>"));
    assert!(handoff.contains("实现版本化 DB 迁移 (id: task-01)"));
    assert!(handoff.contains("Branch: feat/db-migrations"));
    assert!(handoff.contains("3 files changed, +420 / -12"));
    assert!(handoff.contains("src-tauri/src/migrations.rs"));
    assert!(handoff.contains("...(truncated)"));
    assert!(handoff.contains("Branch: (direct / none)"));
    assert!(handoff.contains("(no final summary recorded)"));
}

// =========================================================================
// 3. Diagnostics Redaction & Export Tests
// =========================================================================

#[test]
fn test_sanitize_sensitive_text_redacts_secrets_and_paths() {
    let raw = concat!(
        "OPENAI_API_KEY=sk-proj-AbCdEf1234567890XYZ\n",
        "anthropic key sk-ant-api03-SecretValue987654321\n",
        "github ghp_1234567890abcdefABCDEF123456 and gho_abcdef1234567890\n",
        "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.supersecret.signature\n",
        "url=https://api.example.com/v1?token=my_query_secret_42&page=1\n",
        "{\"api_key\": \"json-secret-value-99\", \"total_tokens\": 4521}\n",
        "config api_key=plain_secret_abc password=hunter2\n",
        "mac path /Users/tinystone/Projects/agent-teams/src-tauri\n",
        "linux path /home/alice/.config/secrets.json\n",
        "win path C:\\Users\\bob\\workspace\\repo\n",
        "metrics total_tokens=4521 input_tokens: 1200 binary=/usr/local/bin/agy\n",
    );

    let sanitized = sanitize_sensitive_text(raw);

    // Ensure ZERO leaked secrets or usernames
    for forbidden in [
        "AbCdEf1234567890XYZ",
        "SecretValue987654321",
        "1234567890abcdefABCDEF123456",
        "abcdef1234567890",
        "eyJhbGciOiJIUzI1NiJ9",
        "supersecret",
        "my_query_secret_42",
        "json-secret-value-99",
        "plain_secret_abc",
        "hunter2",
        "tinystone",
        "alice",
        "bob",
    ] {
        assert!(
            !sanitized.contains(forbidden),
            "secret/user '{forbidden}' leaked in sanitized output:\n{sanitized}"
        );
    }

    // Ensure expected redaction forms
    assert!(sanitized.contains("OPENAI_API_KEY=[REDACTED]"));
    assert!(sanitized.contains("sk-ant-[REDACTED]"));
    assert!(sanitized.contains("ghp_[REDACTED]"));
    assert!(sanitized.contains("gho_[REDACTED]"));
    assert!(sanitized.contains("Authorization: Bearer [REDACTED]"));
    assert!(sanitized.contains("token=[REDACTED]&page=1"));
    assert!(sanitized.contains("\"api_key\": \"[REDACTED]\""));
    assert!(sanitized.contains("password=[REDACTED]"));
    assert!(sanitized.contains("~/Projects/agent-teams/src-tauri"));
    assert!(sanitized.contains("~/.config/secrets.json"));
    assert!(sanitized.contains("~\\workspace\\repo"));

    // Ensure normal metrics & system paths are preserved untouched
    assert!(sanitized.contains("\"total_tokens\": 4521"));
    assert!(sanitized.contains("total_tokens=4521"));
    assert!(sanitized.contains("input_tokens: 1200"));
    assert!(sanitized.contains("/usr/local/bin/agy"));
}

#[test]
fn test_export_diagnostic_bundle_creates_sanitized_md_and_json() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();

    // Populate sample project, task, and telemetry data
    conn.execute(
        "INSERT INTO projects (id, name, path, description, default_mode, created_at)
         VALUES ('p1', 'AgentTeams', '/Users/tinystone/code/agent-teams', 'workbench', 'turbo', 100)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tasks (id, project_id, title, prompt, status, mode, isolation_type, workdir, total_tokens, last_activity_at, created_at, updated_at)
         VALUES ('t1', 'p1', 'Diagnostics', 'export', 'done', 'turbo', 'direct', '/Users/tinystone/code/agent-teams', 1200, 200, 100, 200)",
        [],
    )
    .unwrap();
    record_telemetry_run(
        &conn,
        &TelemetryRun {
            id: "tr-1".to_string(),
            task_id: Some("t1".to_string()),
            project_id: Some("p1".to_string()),
            provider: "agy".to_string(),
            model: "gemini-2.5-pro".to_string(),
            status: "done".to_string(),
            input_tokens: 800,
            output_tokens: 400,
            total_tokens: 1200,
            duration_ms: 3500,
            created_at: 200,
            ..Default::default()
        },
    )
    .unwrap();

    let tmp_dir = std::env::temp_dir().join(format!("agent-teams-diag-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Write 250 log lines including secrets in the tail window
    let log_file = tmp_dir.join("agent-teams.log");
    let mut log_content = String::new();
    for i in 1..=250 {
        if i == 248 {
            log_content.push_str(
                "line-248 [INFO] auth Bearer eyJhbGciOiJIUzI1NiJ9.tailsecret.xyz key=sk-1234567890abcdef\n",
            );
        } else if i == 249 {
            log_content.push_str(
                "line-249 [WARN] gh ghp_0987654321fedcba987654 path=/Users/tinystone/dev/secret\n",
            );
        } else if i == 250 {
            log_content.push_str("line-250 [INFO] req api_key=my_tail_api_key_value total_tokens=1200\n");
        } else {
            log_content.push_str(&format!("line-{i:03} [INFO] worker heartbeat ok\n"));
        }
    }
    std::fs::write(&log_file, &log_content).unwrap();

    let providers_json = json!({
        "agy": {
            "installed": true,
            "binaryPath": "/Users/tinystone/.local/bin/agy",
            "apiKey": "super-secret-provider-key",
            "totalTokens": 1200
        },
        "claude": {
            "installed": true,
            "authHeader": "Bearer claude_secret_bearer_token",
            "access_token": "raw-access-token-value"
        }
    });

    // Directly test sanitize_json_value + collect_diagnostic_bundle + render_diagnostic_markdown + export
    let sanitized_providers = sanitize_json_value(&providers_json);
    assert_eq!(sanitized_providers["agy"]["apiKey"], "[REDACTED]");
    assert_eq!(sanitized_providers["agy"]["totalTokens"], 1200);
    assert_eq!(sanitized_providers["agy"]["binaryPath"], "~/.local/bin/agy");
    assert_eq!(sanitized_providers["claude"]["access_token"], "[REDACTED]");

    let bundle_preview =
        collect_diagnostic_bundle(&conn, Some(&log_file), &providers_json).unwrap();
    assert_eq!(bundle_preview.recent_logs.len(), DEFAULT_RECENT_LOG_LINES);
    let md_preview = render_diagnostic_markdown(&bundle_preview);
    assert!(md_preview.contains("# Agent Teams Diagnostic Report"));

    let out_dir = tmp_dir.join("exports");
    let exported =
        export_diagnostic_bundle(&conn, Some(&log_file), &providers_json, &out_dir).unwrap();

    assert!(exported.markdown_path.exists());
    assert!(exported.json_path.exists());
    assert_eq!(
        exported.bundle.database.schema_version,
        LATEST_SCHEMA_VERSION
    );
    assert_eq!(exported.bundle.telemetry.total_runs, 1);
    assert_eq!(exported.bundle.telemetry.total_tokens, 1200);
    assert_eq!(exported.bundle.log_total_lines_read, 250);
    assert_eq!(exported.bundle.recent_logs.len(), 200);
    assert!(exported.bundle.recent_logs[0].starts_with("line-051"));
    assert!(exported.bundle.recent_logs[199].starts_with("line-250"));

    let md_text = std::fs::read_to_string(&exported.markdown_path).unwrap();
    let json_text = std::fs::read_to_string(&exported.json_path).unwrap();

    // Parse exported JSON back into DiagnosticBundle
    let parsed: DiagnosticBundle = serde_json::from_str(&json_text).unwrap();
    assert_eq!(parsed.system.app_version, exported.bundle.system.app_version);
    assert_eq!(parsed.telemetry.by_provider.len(), 1);
    assert_eq!(parsed.telemetry.by_provider[0].provider, "agy");

    // Verify ZERO secret leakage across both exported artifacts
    for secret in [
        "tailsecret",
        "1234567890abcdef",
        "0987654321fedcba987654",
        "my_tail_api_key_value",
        "super-secret-provider-key",
        "claude_secret_bearer_token",
        "raw-access-token-value",
        "tinystone",
    ] {
        assert!(
            !md_text.contains(secret),
            "secret '{secret}' leaked into exported Markdown!"
        );
        assert!(
            !json_text.contains(secret),
            "secret '{secret}' leaked into exported JSON!"
        );
    }

    assert!(md_text.contains("## 1. System Information"));
    assert!(md_text.contains("## 2. Database Summary"));
    assert!(md_text.contains("## 3. Telemetry & Token / Latency Report"));
    assert!(md_text.contains("## 4. Provider Health (Sanitized)"));
    assert!(md_text.contains("## 5. Recent Logs (last 200 of 250 lines"));

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_diagnostics_handles_missing_log_and_pre_v4_db_gracefully() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL);
        CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT NOT NULL, total_tokens INTEGER NOT NULL);
        INSERT INTO projects VALUES ('p1', 'Legacy');
        INSERT INTO tasks VALUES ('t1', 'done', 777);
        ",
    )
    .unwrap();

    let missing_path = std::env::temp_dir().join("nonexistent-agent-teams-diag.log");
    let bundle = collect_diagnostic_bundle(&conn, Some(&missing_path), &json!({})).unwrap();
    assert_eq!(bundle.database.schema_version, 0);
    assert_eq!(bundle.telemetry.total_runs, 1);
    assert_eq!(bundle.telemetry.total_tokens, 777);
    assert!(bundle.recent_logs.is_empty());
    assert!(bundle.log_source.contains("(not found)"));

    let bundle_none = collect_diagnostic_bundle(&conn, None, &json!({})).unwrap();
    assert_eq!(bundle_none.log_source, "<none>");
}

#[test]
fn test_v13_migration_preserves_custom_concurrency_and_upgrades_legacy_default_4() {
    // 1. Existing v12 DB still on legacy default "4" upgrades to "auto".
    let conn_default = Connection::open_in_memory().unwrap();
    let v12_slice: Vec<_> = all_migrations()
        .iter()
        .copied()
        .filter(|m| m.version <= 12)
        .collect();
    run_migration_list(&conn_default, &v12_slice).unwrap();
    let before: String = conn_default
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'max_concurrent_workers'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, "4");

    let report = run_migrations(&conn_default).unwrap();
    assert_eq!(report.from_version, 12);
    assert_eq!(report.to_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        report.applied_versions,
        (13..=LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    let after: String = conn_default
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'max_concurrent_workers'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after, "auto");

    // 2. Existing v12 DB with an explicit custom setting (e.g. "12") is NOT overwritten.
    let conn_custom = Connection::open_in_memory().unwrap();
    run_migration_list(&conn_custom, &v12_slice).unwrap();
    conn_custom
        .execute(
            "UPDATE app_settings SET value = '12' WHERE key = 'max_concurrent_workers'",
            [],
        )
        .unwrap();
    run_migrations(&conn_custom).unwrap();
    let preserved: String = conn_custom
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'max_concurrent_workers'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved, "12");
}

#[test]
fn test_observability_phase1_worker_master_mcp_telemetry_and_diagnostics_export() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();

    // Seed worker runs (duration, stalls, auto_settled, retries, error)
    let runs = [
        TelemetryRun {
            id: "w-1".to_string(),
            run_kind: TelemetryRunKind::Worker,
            task_id: Some("t-1".to_string()),
            project_id: Some("p-1".to_string()),
            provider: "agy".to_string(),
            model: "gemini-4".to_string(),
            status: "done".to_string(),
            input_tokens: 500,
            output_tokens: 500,
            total_tokens: 1000,
            duration_ms: 12_000,
            stall_count: 1,
            retry_count: 0,
            auto_settled: true,
            created_at: 1000,
        },
        TelemetryRun {
            id: "w-2".to_string(),
            run_kind: TelemetryRunKind::Worker,
            task_id: Some("t-2".to_string()),
            project_id: Some("p-1".to_string()),
            provider: "claude".to_string(),
            model: "claude-sonnet".to_string(),
            status: "error".to_string(),
            input_tokens: 200,
            output_tokens: 100,
            total_tokens: 300,
            duration_ms: 30_000,
            stall_count: 2,
            retry_count: 1,
            auto_settled: false,
            created_at: 2000,
        },
        TelemetryRun {
            id: "w-3".to_string(),
            run_kind: TelemetryRunKind::Worker,
            task_id: Some("t-2".to_string()),
            project_id: Some("p-1".to_string()),
            provider: "claude".to_string(),
            model: "claude-sonnet".to_string(),
            status: "done".to_string(),
            input_tokens: 300,
            output_tokens: 200,
            total_tokens: 500,
            duration_ms: 18_000,
            stall_count: 0,
            retry_count: 1,
            auto_settled: false,
            created_at: 3000,
        },
        // Seed master orchestrator turns
        TelemetryRun {
            id: "m-1".to_string(),
            run_kind: TelemetryRunKind::Master,
            task_id: None,
            project_id: None,
            provider: "agy".to_string(),
            model: "gemini-4".to_string(),
            status: "done".to_string(),
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 800,
            duration_ms: 2_500,
            stall_count: 0,
            retry_count: 1,
            auto_settled: false,
            created_at: 1500,
        },
        TelemetryRun {
            id: "m-2".to_string(),
            run_kind: TelemetryRunKind::Master,
            task_id: None,
            project_id: None,
            provider: "agy".to_string(),
            model: "gemini-4".to_string(),
            status: "error".to_string(),
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
            duration_ms: 7_500,
            stall_count: 0,
            retry_count: 0,
            auto_settled: false,
            created_at: 2500,
        },
    ];
    for r in &runs {
        record_telemetry_run(&conn, r).unwrap();
    }

    // Seed MCP tool calls across master & team planes
    let tool_calls = [
        McpToolCallTelemetry {
            id: "mc-1".to_string(),
            plane: "master".to_string(),
            tool_name: "dispatch_task".to_string(),
            task_id: None,
            team_id: None,
            ok: true,
            error_kind: String::new(),
            duration_ms: 10,
            created_at: 1000,
        },
        McpToolCallTelemetry {
            id: "mc-2".to_string(),
            plane: "master".to_string(),
            tool_name: "dispatch_task".to_string(),
            task_id: None,
            team_id: None,
            ok: false,
            error_kind: "control_plane".to_string(),
            duration_ms: 4,
            created_at: 2000,
        },
        McpToolCallTelemetry {
            id: "mc-3".to_string(),
            plane: "team".to_string(),
            tool_name: "team_post".to_string(),
            task_id: Some("t-1".to_string()),
            team_id: Some("team-1".to_string()),
            ok: false,
            error_kind: "validation".to_string(),
            duration_ms: 6,
            created_at: 3000,
        },
        McpToolCallTelemetry {
            id: "mc-4".to_string(),
            plane: "team".to_string(),
            tool_name: "team_post".to_string(),
            task_id: Some("t-1".to_string()),
            team_id: Some("team-1".to_string()),
            ok: true,
            error_kind: String::new(),
            duration_ms: 20,
            created_at: 3500,
        },
    ];
    for c in &tool_calls {
        record_mcp_tool_call(&conn, c).unwrap();
    }

    let summary = summarize_telemetry(&conn, None).unwrap();
    assert_eq!(summary.total_runs, 5);

    // Worker stats
    assert_eq!(summary.worker.total_runs, 3);
    assert_eq!(summary.worker.success_runs, 2);
    assert_eq!(summary.worker.error_runs, 1);
    assert!((summary.worker.failure_rate - (1.0 / 3.0)).abs() < 1e-6);
    assert_eq!(summary.worker.total_duration_ms, 60_000);
    assert_eq!(summary.worker.avg_duration_ms, 20_000);
    assert_eq!(summary.worker.max_duration_ms, 30_000);
    assert_eq!(summary.worker.total_stalls, 3);
    assert_eq!(summary.worker.stalled_runs, 2);
    assert_eq!(summary.worker.auto_settled_runs, 1);
    assert_eq!(summary.worker.total_retries, 2);
    assert_eq!(summary.worker.retried_runs, 2);

    // Master stats
    assert_eq!(summary.master.total_turns, 2);
    assert_eq!(summary.master.success_turns, 1);
    assert_eq!(summary.master.error_turns, 1);
    assert!((summary.master.failure_rate - 0.5).abs() < 1e-6);
    assert_eq!(summary.master.total_tokens, 800);
    assert_eq!(summary.master.avg_duration_ms, 5_000);
    assert_eq!(summary.master.max_duration_ms, 7_500);
    assert_eq!(summary.master.total_retries, 1);

    // MCP tool call stats
    assert_eq!(summary.mcp_tools.total_calls, 4);
    assert_eq!(summary.mcp_tools.success_calls, 2);
    assert_eq!(summary.mcp_tools.error_calls, 2);
    assert_eq!(summary.mcp_tools.validation_error_calls, 2);
    assert!((summary.mcp_tools.failure_rate - 0.5).abs() < 1e-6);
    assert_eq!(summary.mcp_tools.avg_duration_ms, 10);
    assert_eq!(summary.mcp_tools.max_duration_ms, 20);
    assert_eq!(summary.mcp_tools.by_tool.len(), 2);

    // Time window filter applies consistently across all dimensions
    let recent = summarize_telemetry(&conn, Some(2500)).unwrap();
    assert_eq!(recent.worker.total_runs, 1);
    assert_eq!(recent.master.total_turns, 1);
    assert_eq!(recent.master.error_turns, 1);
    assert_eq!(recent.mcp_tools.total_calls, 2);

    // Verify diagnostic bundle + Markdown report include all Phase 1 dimensions & redact MCP URLs
    let bundle = collect_diagnostic_bundle(&conn, None, &json!({})).unwrap();
    assert_eq!(bundle.telemetry.worker.total_stalls, 3);
    assert_eq!(bundle.telemetry.master.total_turns, 2);
    assert_eq!(bundle.telemetry.mcp_tools.total_calls, 4);
    let md = render_diagnostic_markdown(&bundle);
    assert!(md.contains("### Worker Execution Metrics"));
    assert!(md.contains("### Master Orchestrator Metrics"));
    assert!(md.contains("### MCP Tool Call Metrics"));
    assert!(md.contains("`dispatch_task`"));
    assert!(md.contains("`team_post`"));

    // Verify MCP tokenized URL redaction in sanitize_sensitive_text (including trailing slash,
    // truncated hex team tokens, and preserving Bearer UUID team routes untouched)
    let team_hex_tok = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let mcp_raw = format!(
        "master=http://127.0.0.1:45678/mcp/0123456789abcdef0123456789abcdef \
         master_slash=http://127.0.0.1:45678/mcp/abcdef0123456789abcdef0123456789/ \
         team=http://127.0.0.1:45678/mcp/team/fedcba9876543210fedcba9876543210/team-1/task-2 \
         team_trunc_2seg=http://127.0.0.1:45678/mcp/team/{team_hex_tok}/team-1 \
         team_trunc_1seg=http://127.0.0.1:45678/mcp/team/{team_hex_tok} \
         bearer_uuid=http://127.0.0.1:45678/mcp/team/51e4688c-8142-45b5-aeb6-511de0d25246/task-2"
    );
    let mcp_sanitized = sanitize_sensitive_text(&mcp_raw);
    for secret in [
        "0123456789abcdef",
        "abcdef0123456789",
        "fedcba9876543210",
        team_hex_tok,
    ] {
        assert!(
            !mcp_sanitized.contains(secret),
            "MCP token '{secret}' leaked into sanitized output: {mcp_sanitized}"
        );
    }
    assert!(mcp_sanitized.contains("master=http://127.0.0.1:45678/mcp/[REDACTED] "));
    assert!(mcp_sanitized.contains("master_slash=http://127.0.0.1:45678/mcp/[REDACTED]/ "));
    assert!(mcp_sanitized.contains("team=http://127.0.0.1:45678/mcp/team/[REDACTED]/team-1/task-2"));
    assert!(mcp_sanitized.contains("team_trunc_2seg=http://127.0.0.1:45678/mcp/team/[REDACTED]/team-1"));
    assert!(mcp_sanitized.contains("team_trunc_1seg=http://127.0.0.1:45678/mcp/team/[REDACTED] "));
    assert!(mcp_sanitized.contains(
        "bearer_uuid=http://127.0.0.1:45678/mcp/team/51e4688c-8142-45b5-aeb6-511de0d25246/task-2"
    ));
}
