use crate::db::Database;
use crate::diagnostics::DiagnosticExportResult;
use crate::guardrails::{self, AuditEntry, GuardrailDecision, GuardrailMode, GuardrailPolicy};
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::master;
use crate::migrations::{MasterSession, TelemetrySummary, UiActionStat};
use crate::models::data_dir;
use crate::orchestrator::Orchestrator;
use crate::scheduler::{SchedulerSnapshot, TaskScheduler};
use crate::services::master_session_service::MasterSessionService;
use crate::services::settings_service::SettingsService;
use crate::system_profile::SystemProfile;
use anyhow::{anyhow, Result};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;

pub struct DiagnosticsService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    scheduler: Arc<TaskScheduler>,
    settings_service: Arc<SettingsService>,
    master_session_service: Arc<MasterSessionService>,
    master_lock: Arc<AsyncMutex<()>>,
}

impl DiagnosticsService {
    pub fn new(
        db: Arc<Database>,
        host: Arc<dyn HostBridge>,
        scheduler: Arc<TaskScheduler>,
        settings_service: Arc<SettingsService>,
        master_session_service: Arc<MasterSessionService>,
        master_lock: Arc<AsyncMutex<()>>,
    ) -> Self {
        Self {
            db,
            host,
            scheduler,
            settings_service,
            master_session_service,
            master_lock,
        }
    }

    pub fn export_diagnostics(&self) -> Result<DiagnosticExportResult> {
        logging::flush();
        let providers = self.settings_service.detect_providers();
        let health = self.settings_service.check_health();
        let providers_json = serde_json::json!({
            "health": health,
            "providers": providers,
            "scheduler": self.scheduler.snapshot(),
            "systemProfile": SystemProfile::current(),
        });
        let log_path = logging::log_file_path();
        let output_dir = data_dir().join("diagnostics");
        self.db
            .export_diagnostics(Some(log_path.as_path()), &providers_json, &output_dir)
    }

    pub fn get_telemetry_summary(&self, since_ms: Option<i64>) -> Result<TelemetrySummary> {
        self.db.summarize_telemetry(since_ms)
    }

    pub fn record_ui_action_click(&self, action_id: &str, surface: &str) -> Result<()> {
        self.db.record_ui_action_click(action_id, surface)
    }

    pub fn list_ui_action_stats(&self) -> Result<Vec<UiActionStat>> {
        self.db.list_ui_action_stats()
    }

    pub fn clear_ui_action_stats(&self) -> Result<usize> {
        self.db.clear_ui_action_stats()
    }

    pub fn get_scheduler_snapshot(&self) -> SchedulerSnapshot {
        self.scheduler.snapshot()
    }

    pub fn get_system_profile(&self) -> SystemProfile {
        SystemProfile::current()
    }

    pub fn list_master_sessions(&self, include_archived: bool) -> Result<Vec<MasterSession>> {
        self.db.list_master_sessions(include_archived)
    }

    fn sync_active_session_conversation_id(&self) {
        let Ok(Some(active_id)) = self.db.get_setting("active_master_session_id") else {
            return;
        };
        let active_id = active_id.trim();
        if active_id.is_empty() {
            return;
        }
        let Ok(cur_settings) = self.db.load_settings() else {
            return;
        };
        if let Ok(Some(cur_session)) = self.db.get_master_session(active_id) {
            if cur_session.conversation_id != cur_settings.master_conversation_id {
                let _ = self.db.update_master_session_conversation_id(
                    active_id,
                    cur_settings.master_conversation_id.as_deref(),
                );
            }
        }
    }

    pub async fn create_master_session(
        &self,
        orch: &Arc<Orchestrator>,
        title: Option<String>,
    ) -> Result<MasterSession> {
        let _guard = self.master_lock.lock().await;

        // Preserve any legacy unscoped messages inside an initial default session before creating a new one,
        // or sync the currently active session's latest conversation_id back to master_sessions.
        let existing = self.db.list_master_sessions(true)?;
        if existing.is_empty() {
            let cur_settings = self.db.load_settings().unwrap_or_default();
            let default_session = self
                .db
                .create_master_session("默认会话", cur_settings.master_conversation_id.as_deref())?;
            let _ = self
                .db
                .assign_unscoped_messages_to_session(&default_session.id);
        } else {
            self.sync_active_session_conversation_id();
        }

        let session_title = title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("新会话");
        let session = self.db.create_master_session(session_title, None)?;
        self.db
            .set_setting("active_master_session_id", &session.id)?;

        let mut settings = self.db.load_settings()?;
        settings.master_conversation_id = None;
        self.db.save_settings(&settings)?;
        self.master_session_service.clear_context_usage();
        master::drop_warm_master(orch).await;
        emit_serialized(self.host.as_ref(), "settings-updated", &settings);
        if let Ok(msgs) = self.db.list_master_messages(200) {
            emit_serialized(self.host.as_ref(), "master-messages-updated", &msgs);
        }
        orch.emit_continuations_changed();
        Ok(session)
    }

    pub async fn switch_master_session(
        &self,
        orch: &Arc<Orchestrator>,
        session_id: &str,
    ) -> Result<MasterSession> {
        let _guard = self.master_lock.lock().await;
        let trimmed = session_id.trim();

        // Persist the outgoing session's latest conversation_id before switching
        self.sync_active_session_conversation_id();

        let session = self
            .db
            .get_master_session(trimmed)?
            .ok_or_else(|| anyhow!("找不到会话: {}", trimmed))?;
        self.db
            .set_setting("active_master_session_id", &session.id)?;

        let mut settings = self.db.load_settings()?;
        settings.master_conversation_id = session.conversation_id.clone();
        self.db.save_settings(&settings)?;
        self.master_session_service.clear_context_usage();
        master::drop_warm_master(orch).await;
        emit_serialized(self.host.as_ref(), "settings-updated", &settings);
        if let Ok(msgs) = self.db.list_master_messages(200) {
            emit_serialized(self.host.as_ref(), "master-messages-updated", &msgs);
        }
        orch.emit_continuations_changed();
        Ok(session)
    }

    pub fn evaluate_command_guardrail(
        &self,
        task_id: Option<&str>,
        project_id: Option<&str>,
        action: &str,
        command: &str,
        workdir: &Path,
    ) -> GuardrailDecision {
        let policy = GuardrailPolicy::balanced();
        let decision = guardrails::evaluate_command(command, workdir, &policy);

        let audit_entry = AuditEntry::new(
            task_id.map(str::to_string),
            project_id.map(str::to_string),
            command,
            workdir,
            decision.clone(),
            GuardrailMode::Balanced,
        );
        if let Err(e) = self.db.record_guardrail_audit(&audit_entry) {
            logging::warn("guardrails", &format!("写入 guardrail 审计记录失败: {}", e));
        }

        let (decision_label, detail) = match &decision {
            GuardrailDecision::Allow => ("allow", "command passed guardrail policy".to_string()),
            GuardrailDecision::RequireApproval {
                rule_id,
                severity,
                reason,
            } => (
                "require_approval",
                format!("[{}:{}] {}", rule_id, severity.as_str(), reason),
            ),
            GuardrailDecision::Block {
                rule_id,
                severity,
                reason,
            } => (
                "block",
                format!("[{}:{}] {}", rule_id, severity.as_str(), reason),
            ),
        };
        let _ = self
            .db
            .record_audit_log(task_id, action, command, decision_label, &detail);

        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use std::sync::Mutex;
    use uuid::Uuid;

    struct RecordingHost(Arc<Mutex<Vec<(String, serde_json::Value)>>>);
    impl HostBridge for RecordingHost {
        fn emit_event(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push((event.to_string(), payload));
        }
        fn notify(&self, _title: &str, _body: &str) {}
    }

    #[tokio::test]
    async fn master_session_reset_create_and_switch_emit_settings_updated() {
        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-master-settings-sync-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let events = Arc::new(Mutex::new(Vec::<(String, serde_json::Value)>::new()));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost(Arc::clone(&events))),
            tokio::runtime::Handle::current(),
        );

        // Seed an initial master conversation ID
        let mut seeded = db.load_settings().unwrap();
        seeded.master_conversation_id = Some("conv-alpha".to_string());
        db.save_settings(&seeded).unwrap();

        // 1. reset_master_context clears master_conversation_id and emits settings-updated
        orch.reset_master_context().await.unwrap();
        {
            let recorded = events.lock().unwrap();
            let last_settings = recorded
                .iter()
                .rev()
                .find(|(ev, _)| ev == "settings-updated")
                .map(|(_, payload)| payload.clone())
                .expect("reset_master_context must emit settings-updated");
            assert_eq!(last_settings["masterConversationId"], serde_json::Value::Null);
        }

        // Re-seed conversation id before creating a new master session
        let mut seeded2 = db.load_settings().unwrap();
        seeded2.master_conversation_id = Some("conv-default".to_string());
        db.save_settings(&seeded2).unwrap();
        events.lock().unwrap().clear();

        // 2. create_master_session clears master_conversation_id and emits settings-updated
        let new_session = orch
            .create_master_session(Some("Session B".to_string()))
            .await
            .unwrap();
        {
            let recorded = events.lock().unwrap();
            let last_settings = recorded
                .iter()
                .rev()
                .find(|(ev, _)| ev == "settings-updated")
                .map(|(_, payload)| payload.clone())
                .expect("create_master_session must emit settings-updated");
            assert_eq!(last_settings["masterConversationId"], serde_json::Value::Null);
        }

        // Give Session B a conversation ID, then switch back to the preserved default session
        db.update_master_session_conversation_id(&new_session.id, Some("conv-b"))
            .unwrap();
        let all_sessions = orch.list_master_sessions(true).unwrap();
        let default_session = all_sessions
            .iter()
            .find(|s| s.id != new_session.id)
            .expect("default session should be preserved");

        events.lock().unwrap().clear();
        orch.switch_master_session(&default_session.id)
            .await
            .unwrap();
        {
            let recorded = events.lock().unwrap();
            let last_settings = recorded
                .iter()
                .rev()
                .find(|(ev, _)| ev == "settings-updated")
                .map(|(_, payload)| payload.clone())
                .expect("switch_master_session must emit settings-updated");
            assert_eq!(
                last_settings["masterConversationId"],
                serde_json::Value::String("conv-default".to_string())
            );
        }

        let _ = std::fs::remove_file(&tmp);
    }
}
