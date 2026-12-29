//! Master Chief-of-Staff runtime: ACP client, CLI provider runner, live workspace state,
//! context occupancy tracking, compaction, and turn orchestration.

mod acp;
mod compaction;
mod context_usage;
mod provider_runner;
mod turn;
mod workspace;

pub use acp::{
    build_master_acp_mcp_servers, PersistentMasterAcp, PromptError, PromptOutcome,
    MASTER_ACP_MCP_SERVER_NAME,
};
pub use compaction::distill_master_session_summary;
pub(crate) use compaction::{
    build_deterministic_compaction_digest, slice_uncompacted_messages,
};
pub use context_usage::{
    evaluate_master_context_usage, format_compact_tokens_label, infer_context_window,
    reconcile_master_session_mcp_binding, MasterContextUsage,
};
pub use turn::{
    drop_warm_master, prewarm_master, reset_warm_master, run_master_turn, sync_master_model,
};
pub use workspace::prepare_master_workspace;

use crate::i18n;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(super) const ACP_RPC_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const ACP_PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
pub(super) const MASTER_STREAM_THROTTLE: Duration = Duration::from_millis(90);
pub(super) const MASTER_THOUGHT_THROTTLE: Duration = Duration::from_millis(400);
pub(super) const COMPACTION_LLM_TIMEOUT: Duration = Duration::from_secs(25);
pub(super) const AUTO_COMPACTION_LLM_TIMEOUT: Duration = Duration::from_secs(18);
pub const COMPACTED_SUMMARY_MAX_CHARS: usize = 1200;
pub(super) const COMPACTION_HOT_TAIL_MAX_MESSAGES: usize = 6;
pub(super) const COMPACTION_HOT_TAIL_PER_MSG_CHARS: usize = 600;
pub(super) const COMPACTION_HOT_TAIL_TOTAL_CHARS: usize = 2800;
pub const AUTO_COMPACT_RATIO_THRESHOLD: f64 = 0.65;
pub const AUTO_COMPACT_EMERGENCY_RATIO_THRESHOLD: f64 = 0.85;
pub const AUTO_COMPACT_ABS_TOKEN_CAP: i64 = 110_000;
pub const AUTO_COMPACT_MIN_ACTIVE_MESSAGES: usize = 6;
pub const AUTO_COMPACT_FALLBACK_VISIBLE_TOKENS: i64 = 24_000;
pub const AUTO_COMPACT_FALLBACK_MESSAGE_COUNT: usize = 80;
pub(super) const DEFAULT_AGY_MASTER_FAST_MODEL: &str = "gemini-4-hydrogen-low";
pub const MASTER_COMPACTED_SUMMARY_KEY: &str = "master_compacted_summary";
pub const MASTER_SESSION_BINDING_KEY: &str = "master_session_mcp_binding";
pub const MASTER_CONTEXT_USED_TOKENS_KEY: &str = "master_context_used_tokens";
pub const MASTER_CONTEXT_WINDOW_KEY: &str = "master_context_window";
pub const COMPACTION_DIVIDER_PREFIX: &str = "📦 ";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterBusyEvent {
    pub busy: bool,
    pub status_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterStreamEvent {
    pub active: bool,
    pub role: String, // assistant | system_event
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterTraceStep {
    pub id: String,
    pub title: String,
    pub status: String, // running | done | error
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterTraceEvent {
    pub active: bool,
    pub steps: Vec<MasterTraceStep>,
}

/// Snapshot of Master's live execution state for frontend hydration on reload / reconnect.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterRuntimeState {
    pub busy: bool,
    pub status_text: String,
    pub stream: MasterStreamEvent,
    pub trace: MasterTraceEvent,
    #[serde(default)]
    pub context_usage: MasterContextUsage,
}

impl Default for MasterRuntimeState {
    fn default() -> Self {
        Self {
            busy: false,
            status_text: String::new(),
            stream: MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            },
            trace: MasterTraceEvent {
                active: false,
                steps: vec![],
            },
            context_usage: MasterContextUsage::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStreamEvent {
    pub task_id: String,
    pub active: bool,
    pub text: String,
}

pub(super) fn friendly_master_tool_title(raw: &str, locale: i18n::Locale) -> String {
    i18n::master_tool_title(raw, locale)
}

pub(super) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        if max_chars <= 1 {
            return "…".to_string();
        }
        let prefix: String = taken.chars().take(max_chars - 1).collect();
        format!("{}…", prefix)
    } else {
        taken
    }
}
