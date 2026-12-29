use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::i18n;
use crate::logging;
use crate::master;
use crate::models::{
    clamp_auto_orchestrator_hops, clamp_auto_verify_retries, default_terminal_command_val,
    normalize_mode, normalize_provider_id, resolve_default_agy_path, AppSettings, AutonomyLevel,
    HealthStatus, ModelInfo,
};
use crate::orchestrator::Orchestrator;
use crate::scheduler::{SchedulerConfig, TaskScheduler, MAX_CONCURRENCY, MIN_CONCURRENCY};
use crate::worker::provider::ProviderBinaryStatus;
use crate::worker::registry::ProviderRegistry;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub struct SettingsService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    provider_registry: Arc<ProviderRegistry>,
    scheduler: Arc<TaskScheduler>,
    mcp_url: Arc<Mutex<String>>,
    master_acp_pid: Arc<AtomicU32>,
    cached_models: Mutex<HashMap<String, Vec<ModelInfo>>>,
    cached_providers: Mutex<Option<Vec<ProviderBinaryStatus>>>,
}

impl SettingsService {
    pub fn new(
        db: Arc<Database>,
        host: Arc<dyn HostBridge>,
        provider_registry: Arc<ProviderRegistry>,
        scheduler: Arc<TaskScheduler>,
        mcp_url: Arc<Mutex<String>>,
        master_acp_pid: Arc<AtomicU32>,
    ) -> Self {
        Self {
            db,
            host,
            provider_registry,
            scheduler,
            mcp_url,
            master_acp_pid,
            cached_models: Mutex::new(HashMap::new()),
            cached_providers: Mutex::new(None),
        }
    }

    fn emit_event<T: serde::Serialize>(&self, event: &str, payload: T) {
        emit_serialized(self.host.as_ref(), event, &payload);
    }

    fn emit_projects_changed(&self) {
        if let Ok(projects) = self.db.list_projects() {
            self.emit_event("projects-updated", projects);
        }
    }

    pub fn emit_health_changed(&self) {
        let status = self.check_health();
        self.emit_event("health-updated", status);
    }

    pub fn check_health(&self) -> HealthStatus {
        let settings = self.db.load_settings().unwrap_or_default();
        let master_provider_id = normalize_provider_id(&settings.master_provider);
        let custom_paths = self.effective_provider_paths(&settings);
        let statuses = self.provider_registry.detect_all_providers(&custom_paths);
        let active_master = statuses
            .iter()
            .find(|s| s.provider_id == master_provider_id);
        let master_found = active_master.map(|s| s.installed).unwrap_or(false);
        let resolved_master_path = active_master
            .and_then(|s| s.resolved_path.clone())
            .unwrap_or_else(|| {
                if master_provider_id == "agy" {
                    self.resolve_agy_binary_path(&settings)
                } else {
                    custom_paths
                        .get(&master_provider_id)
                        .cloned()
                        .unwrap_or_else(|| master_provider_id.clone())
                }
            });
        let mcp_ready = !self
            .mcp_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty();
        let master_connected = if master_provider_id == "agy" {
            self.master_acp_pid.load(Ordering::SeqCst) > 0
        } else {
            master_found && mcp_ready
        };
        let mut warnings = Vec::new();
        if !master_found {
            warnings.push(format!(
                "未检测到当前总控 CLI {} ({})，请在设置中切换其他可用引擎或检查安装路径。",
                master_provider_id, resolved_master_path
            ));
        }
        if !mcp_ready {
            warnings.push("内置 MCP 控制面尚未就绪，总控工具调度不可用。".to_string());
        }
        HealthStatus {
            agy_found: master_found,
            agy_path: resolved_master_path,
            mcp_ready,
            master_connected,
            log_file: logging::log_file_path().to_string_lossy().to_string(),
            warnings,
        }
    }

    pub fn set_default_worker_mode(
        &self,
        mode: &str,
        apply_to_existing_projects: bool,
    ) -> Result<AppSettings> {
        let normalized = normalize_mode(mode).to_string();
        let mut settings = self.db.load_settings()?;
        settings.default_worker_mode = normalized.clone();
        self.db.save_settings(&settings)?;
        if apply_to_existing_projects {
            self.db.update_all_projects_default_mode(&normalized)?;
            self.emit_projects_changed();
        }
        self.emit_event("settings-updated", settings.clone());
        Ok(settings)
    }

    pub fn set_default_autonomy_level(&self, level: AutonomyLevel) -> Result<AppSettings> {
        let mut settings = self.db.load_settings()?;
        settings.default_autonomy_level = level;
        self.db.save_settings(&settings)?;
        self.emit_event("settings-updated", settings.clone());
        Ok(settings)
    }

    pub async fn set_master_model(
        &self,
        orch: &Arc<Orchestrator>,
        model: &str,
    ) -> Result<AppSettings> {
        let mut settings = self.db.load_settings()?;
        settings.master_model = model.trim().to_string();
        self.db.save_settings(&settings)?;
        master::sync_master_model(orch, &settings.master_model).await;
        self.emit_event("settings-updated", settings.clone());
        Ok(settings)
    }

    pub(crate) fn effective_provider_paths(&self, settings: &AppSettings) -> HashMap<String, String> {
        let mut custom_paths: HashMap<String, String> = settings
            .provider_paths
            .iter()
            .filter_map(|(k, v)| {
                let key = k.trim();
                let val = v.trim();
                if key.is_empty() || val.is_empty() {
                    None
                } else {
                    Some((key.to_string(), val.to_string()))
                }
            })
            .collect();
        if !settings.agy_path.trim().is_empty() && !custom_paths.contains_key("agy") {
            custom_paths.insert("agy".to_string(), settings.agy_path.trim().to_string());
        }
        custom_paths
    }

    pub fn resolve_agy_binary_path(&self, settings: &AppSettings) -> String {
        if let Some(p) = settings
            .provider_paths
            .get("agy")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return p.to_string();
        }
        let legacy = settings.agy_path.trim();
        if !legacy.is_empty() {
            return legacy.to_string();
        }
        resolve_default_agy_path()
    }

    pub fn detect_providers(&self) -> Vec<ProviderBinaryStatus> {
        let settings = self.db.load_settings().unwrap_or_default();
        let custom_paths = self.effective_provider_paths(&settings);
        let statuses = self.provider_registry.detect_all_providers(&custom_paths);
        *self
            .cached_providers
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(statuses.clone());
        statuses
    }

    pub fn get_installed_provider_ids(&self) -> Vec<String> {
        let cached = self
            .cached_providers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let statuses = cached.unwrap_or_else(|| self.detect_providers());
        statuses
            .into_iter()
            .filter(|p| p.installed)
            .map(|p| p.provider_id)
            .collect()
    }

    pub fn list_models_for_provider(
        &self,
        provider_id: Option<&str>,
        force_refresh: bool,
    ) -> Vec<ModelInfo> {
        let settings = self.db.load_settings().unwrap_or_default();
        let custom_paths = self.effective_provider_paths(&settings);
        let canonical_id = provider_id
            .map(normalize_provider_id)
            .unwrap_or_else(|| "agy".to_string());

        if !force_refresh {
            if let Some(cached) = self
                .cached_models
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&canonical_id)
                .cloned()
            {
                if !cached.is_empty() {
                    return cached;
                }
            }
        }

        let provider = self
            .provider_registry
            .resolve_provider(Some(&canonical_id), &custom_paths);

        let models = match provider {
            Some(p) => {
                let bin_override = custom_paths
                    .get(p.id())
                    .map(|s| s.as_str())
                    .filter(|s| !s.trim().is_empty());
                p.list_models(bin_override)
            }
            None => vec![],
        };

        self.cached_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(canonical_id, models.clone());
        models
    }

    pub fn update_settings<F>(
        &self,
        mut settings: AppSettings,
        on_promoted: F,
    ) -> Result<AppSettings>
    where
        F: Fn(&str),
    {
        let prev = self.db.load_settings().ok();
        if settings.master_conversation_id.is_none() {
            if let Some(ref cur) = prev {
                settings.master_conversation_id = cur.master_conversation_id.clone();
            }
        }
        settings.default_worker_mode = normalize_mode(&settings.default_worker_mode).to_string();
        settings.language = i18n::normalize_locale(&settings.language)
            .as_code()
            .to_string();
        settings.default_worker_provider = normalize_provider_id(&settings.default_worker_provider);
        settings.master_provider = normalize_provider_id(&settings.master_provider);
        settings.terminal_command = {
            let trimmed = settings.terminal_command.trim();
            if trimmed.is_empty() {
                default_terminal_command_val()
            } else {
                trimmed.to_string()
            }
        };
        settings.provider_paths = settings
            .provider_paths
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim();
                let val = v.trim();
                if key.is_empty() || val.is_empty() {
                    None
                } else {
                    Some((normalize_provider_id(key), val.to_string()))
                }
            })
            .collect();
        if let Some(agy_override) = settings.provider_paths.get("agy").cloned() {
            settings.agy_path = agy_override;
        } else {
            let trimmed_agy = settings.agy_path.trim();
            settings.agy_path = if trimmed_agy.is_empty() {
                resolve_default_agy_path()
            } else {
                trimmed_agy.to_string()
            };
        }
        if settings.max_concurrent_workers_auto {
            settings.max_concurrent_workers =
                crate::system_profile::SystemProfile::current().recommended_max_concurrent_workers;
        } else {
            settings.max_concurrent_workers = settings
                .max_concurrent_workers
                .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
        }
        settings.max_auto_verify_retries =
            clamp_auto_verify_retries(settings.max_auto_verify_retries);
        settings.max_auto_orchestrator_hops =
            clamp_auto_orchestrator_hops(settings.max_auto_orchestrator_hops);

        // Guard against stale cross-CLI worker_model / master_model / master_conversation_id
        let mut should_emit_health = false;
        if let Some(ref cur) = prev {
            let prev_worker_prov = normalize_provider_id(&cur.default_worker_provider);
            if prev_worker_prov != settings.default_worker_provider
                && !settings.worker_model.trim().is_empty()
                && settings.worker_model == cur.worker_model
            {
                settings.worker_model.clear();
            }

            let prev_master_prov = normalize_provider_id(&cur.master_provider);
            if prev_master_prov != settings.master_provider {
                should_emit_health = true;
                settings.master_conversation_id = None;
                if !settings.master_model.trim().is_empty()
                    && settings.master_model == cur.master_model
                {
                    settings.master_model.clear();
                }
            }

            if cur.agy_path != settings.agy_path || cur.provider_paths != settings.provider_paths {
                should_emit_health = true;
                *self
                    .cached_providers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                self.cached_models
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
            }
        }

        self.db.save_settings(&settings)?;

        let promoted = self.scheduler.update_config(SchedulerConfig::new(
            settings.max_concurrent_workers,
            settings.max_concurrent_workers,
        ));
        for task in promoted {
            on_promoted(&task.task_id);
        }

        if should_emit_health {
            self.emit_health_changed();
        }

        self.emit_event("settings-updated", settings.clone());
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use uuid::Uuid;

    struct NoopHost;
    impl HostBridge for NoopHost {
        fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
        fn notify(&self, _title: &str, _body: &str) {}
    }

    #[tokio::test]
    async fn test_update_settings_normalizes_terminal_and_provider_paths() {
        let tmp = std::env::temp_dir().join(format!("agent-teams-settings-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        // Blank terminal_command falls back to "Terminal"; provider_paths trims & prunes blanks
        let mut s = db.load_settings().unwrap();
        s.terminal_command = "   ".to_string();
        s.provider_paths
            .insert("claude-code".to_string(), " /usr/local/bin/claude ".to_string());
        s.provider_paths
            .insert("codex".to_string(), "   ".to_string());
        s.provider_paths
            .insert("agy".to_string(), "/custom/bin/agy".to_string());

        let saved = orch.update_settings(s).unwrap();
        assert_eq!(saved.terminal_command, "Terminal");
        assert_eq!(saved.agy_path, "/custom/bin/agy");
        assert_eq!(orch.resolve_agy_binary_path(&saved), "/custom/bin/agy");
        assert_eq!(
            saved.provider_paths.get("claude").map(String::as_str),
            Some("/usr/local/bin/claude")
        );
        assert!(!saved.provider_paths.contains_key("codex"));

        // Explicit terminal_command persists cleanly
        let mut s2 = saved.clone();
        s2.terminal_command = "  iTerm2  ".to_string();
        s2.provider_paths.remove("agy");
        s2.agy_path = "".to_string();
        let saved2 = orch.update_settings(s2).unwrap();
        assert_eq!(saved2.terminal_command, "iTerm2");
        assert!(!saved2.agy_path.is_empty());
        assert!(!saved2.provider_paths.contains_key("agy"));

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_update_settings_clamps_autonomy_budgets_and_sets_level() {
        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-settings-autonomy-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let mut s = db.load_settings().unwrap();
        assert_eq!(s.default_autonomy_level, AutonomyLevel::Milestone);
        assert_eq!(s.max_auto_verify_retries, 2);
        assert_eq!(s.max_auto_orchestrator_hops, 5);
        assert!(s.auto_settle_stalled_tools);

        // Exceed upper bounds -> clamped to 5 and 12
        s.default_autonomy_level = AutonomyLevel::HandsFree;
        s.max_auto_verify_retries = 42;
        s.max_auto_orchestrator_hops = 99;
        s.auto_settle_stalled_tools = false;
        let saved = orch.update_settings(s).unwrap();
        assert_eq!(saved.default_autonomy_level, AutonomyLevel::HandsFree);
        assert_eq!(saved.max_auto_verify_retries, 5);
        assert_eq!(saved.max_auto_orchestrator_hops, 12);
        assert!(!saved.auto_settle_stalled_tools);

        // Zero retry allowed (0..=5), zero hops clamped up to 1 (1..=12)
        let mut s2 = saved.clone();
        s2.max_auto_verify_retries = 0;
        s2.max_auto_orchestrator_hops = 0;
        let saved2 = orch.update_settings(s2).unwrap();
        assert_eq!(saved2.max_auto_verify_retries, 0);
        assert_eq!(saved2.max_auto_orchestrator_hops, 1);

        // Dedicated control-plane autonomy setter persists cleanly
        let saved3 = orch
            .set_default_autonomy_level(AutonomyLevel::Supervised)
            .unwrap();
        assert_eq!(saved3.default_autonomy_level, AutonomyLevel::Supervised);
        assert_eq!(
            db.load_settings().unwrap().default_autonomy_level,
            AutonomyLevel::Supervised
        );

        let _ = std::fs::remove_file(tmp);
    }
}
