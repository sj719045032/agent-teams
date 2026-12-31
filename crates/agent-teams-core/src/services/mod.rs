use crate::db::Database;
use crate::host::HostBridge;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub mod approval_service;
pub mod backlog_service;
pub mod callback_service;
pub mod continuation_service;
pub mod delivery_service;
pub mod diagnostics_service;
pub mod file_preview;
pub mod git_service;
pub mod local_merge_sync_service;
pub mod master_session_service;
pub mod native_swarm;
pub mod pr_content;
pub mod pr_discovery;
pub mod pr_sync_service;
pub mod project_binding;
pub mod project_service;
pub mod recovery_service;
pub mod report_batch;
pub mod settings_service;
pub mod task_context_service;
pub mod task_service;
pub mod team_service;
pub mod verification_service;
pub mod watchdog;
pub mod worker_event_service;
pub mod workflow_service;
pub mod workspace_deliverable_service;
pub mod worktree_cleanup_service;

/// Thread-safe per-key mutex registry shared across domain services (e.g. per-project Git locks
/// and per-team lifecycle locks) without relying on process-global statics.
#[derive(Default)]
pub struct KeyedLockMap {
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl KeyedLockMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(key.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }
}

/// Sends a desktop notification via `host` unless the user has disabled notifications in settings.
pub(crate) fn send_native_notification_if_enabled(
    db: &Database,
    host: &dyn HostBridge,
    title: &str,
    body: &str,
) {
    let enabled = db
        .load_settings()
        .map(|s| s.notifications_enabled)
        .unwrap_or(true);
    if !enabled {
        return;
    }
    host.notify(title, body);
}
