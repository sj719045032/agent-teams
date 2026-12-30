//! Key-value `app_settings` persistence and typed `AppSettings` load/save on `Database`.

use super::Database;
use crate::models::{
    clamp_auto_orchestrator_hops, clamp_auto_verify_retries, AppSettings, AutonomyLevel,
};
use crate::scheduler::{MAX_CONCURRENCY, MIN_CONCURRENCY};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

impl Database {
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
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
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
        let max_auto_verify_retries =
            clamp_auto_verify_retries(s.max_auto_verify_retries).to_string();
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project, Task};

    #[test]
    fn test_db_settings_language_and_provider_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-db-w1-{}", uuid::Uuid::new_v4()));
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
        let fetched = db.get_task("task-1").unwrap().unwrap();
        assert_eq!(fetched.provider, "codex");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
