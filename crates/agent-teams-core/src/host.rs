//! Host UI bridge abstraction so `agent-teams-core` stays 100% free of any GUI framework
//! (`tauri`, SwiftUI, GPUI, Iced, Slint, or headless CLI daemon).

use serde::Serialize;
use serde_json::Value;

/// Platform/UI host callbacks implemented by the active desktop shell (e.g. `TauriHostBridge`)
/// or a test double (`NoopHostBridge`).
pub trait HostBridge: Send + Sync + 'static {
    /// Emits a structured real-time event to the host UI (e.g. `tasks-updated`, `teams-updated`).
    fn emit_event(&self, event: &str, payload: Value);

    /// Sends a native OS desktop notification (already gated by user `notifications_enabled`).
    fn notify(&self, title: &str, body: &str);
}

/// Helper extension for typed event emission.
pub fn emit_serialized<T: Serialize>(host: &dyn HostBridge, event: &str, payload: &T) {
    if let Ok(val) = serde_json::to_value(payload) {
        host.emit_event(event, val);
    }
}

/// No-op host bridge for headless runners, unit tests, and integration tests.
#[derive(Debug, Default)]
pub struct NoopHostBridge;

impl HostBridge for NoopHostBridge {
    fn emit_event(&self, _event: &str, _payload: Value) {}
    fn notify(&self, _title: &str, _body: &str) {}
}
