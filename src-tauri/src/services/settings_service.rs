use crate::i18n;
use crate::logging;
use crate::master;
use crate::models::{normalize_mode, normalize_provider_id, AppSettings, HealthStatus, ModelInfo};
use crate::orchestrator::Orchestrator;
use crate::scheduler::{SchedulerConfig, MAX_CONCURRENCY, MIN_CONCURRENCY};
use crate::worker::provider::ProviderBinaryStatus;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::Emitter;

impl Orchestrator {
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
                    settings.agy_path.clone()
                } else {
                    master_provider_id.clone()
                }
            });
        let mcp_ready = !self.get_mcp_url().is_empty();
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
        let _ = self.app.emit("settings-updated", settings.clone());
        Ok(settings)
    }

    pub async fn set_master_model(self: &Arc<Self>, model: &str) -> Result<AppSettings> {
        let mut settings = self.db.load_settings()?;
        settings.master_model = model.trim().to_string();
        self.db.save_settings(&settings)?;
        master::sync_master_model(self, &settings.master_model).await;
        let _ = self.app.emit("settings-updated", settings.clone());
        Ok(settings)
    }

    pub(crate) fn effective_provider_paths(&self, settings: &AppSettings) -> HashMap<String, String> {
        let mut custom_paths = settings.provider_paths.clone();
        if !settings.agy_path.trim().is_empty() && !custom_paths.contains_key("agy") {
            custom_paths.insert("agy".to_string(), settings.agy_path.clone());
        }
        custom_paths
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

    pub fn update_settings(&self, mut settings: AppSettings) -> Result<AppSettings> {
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
        settings.max_concurrent_workers = settings
            .max_concurrent_workers
            .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);

        // Guard against stale cross-CLI worker_model / master_model / master_conversation_id
        let mut master_provider_changed = false;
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
                master_provider_changed = true;
                settings.master_conversation_id = None;
                if !settings.master_model.trim().is_empty()
                    && settings.master_model == cur.master_model
                {
                    settings.master_model.clear();
                }
            }

            if cur.agy_path != settings.agy_path || cur.provider_paths != settings.provider_paths {
                *self
                    .cached_providers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }

        self.db.save_settings(&settings)?;

        let promoted = self.scheduler.update_config(SchedulerConfig::new(
            settings.max_concurrent_workers,
            settings.max_concurrent_workers,
        ));
        for task in promoted {
            self.launch_promoted_task(&task.task_id);
        }

        if master_provider_changed {
            self.emit_health_changed();
        }

        let _ = self.app.emit("settings-updated", settings.clone());
        Ok(settings)
    }
}
