//! Master context window estimation, CLI telemetry parsing, auto-compaction evaluation,
//! and MCP session binding reconciliation.

use super::compaction::{build_deterministic_compaction_digest, slice_uncompacted_messages};
use super::{
    AUTO_COMPACT_ABS_TOKEN_CAP, AUTO_COMPACT_EMERGENCY_RATIO_THRESHOLD,
    AUTO_COMPACT_FALLBACK_MESSAGE_COUNT, AUTO_COMPACT_FALLBACK_VISIBLE_TOKENS,
    AUTO_COMPACT_MIN_ACTIVE_MESSAGES, AUTO_COMPACT_RATIO_THRESHOLD, MASTER_COMPACTED_SUMMARY_KEY,
    MASTER_CONTEXT_USED_TOKENS_KEY, MASTER_CONTEXT_WINDOW_KEY, MASTER_SESSION_BINDING_KEY,
};
use crate::i18n;
use crate::logging;
use crate::models::{normalize_provider_id, MasterMessage};
use crate::orchestrator::Orchestrator;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// Ensures a persisted `master_conversation_id` is still bound to the live `(mcp_url, ws)`.
///
/// If the embedded MCP server port/secret or master workspace path changed (e.g. first upgrade
/// from an ephemeral port, data-dir migration, or rare preferred-port conflict), any resumed
/// CLI session would fail with `connection refused` against the stale cached MCP endpoint.
/// In that case we seamlessly rotate `master_conversation_id` and seed a concise deterministic
/// digest of recent chat history into `MASTER_COMPACTED_SUMMARY_KEY` so continuity is preserved
/// without deleting any UI messages or surfacing an MCP port error to the user.
pub fn reconcile_master_session_mcp_binding(
    orch: &Orchestrator,
    ws: &Path,
    mcp_url: &str,
) -> Option<String> {
    let current_fp = crate::mcp::compute_mcp_binding_fingerprint(mcp_url, ws);
    let saved_sid = orch
        .db
        .load_settings()
        .ok()
        .and_then(|s| s.master_conversation_id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let saved_fp = orch
        .db
        .get_setting(MASTER_SESSION_BINDING_KEY)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(sid) = saved_sid else {
        let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &current_fp);
        return None;
    };

    if saved_fp.as_deref() == Some(current_fp.as_str()) {
        return Some(sid);
    }

    // Stale MCP port/secret/workspace binding detected — seamlessly rotate CLI session
    let existing_summary = orch
        .db
        .get_setting(MASTER_COMPACTED_SUMMARY_KEY)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if existing_summary.is_none() {
        if let Ok(recent) = orch.db.list_master_messages(40) {
            let (uncompacted, prior) = slice_uncompacted_messages(&recent, 24);
            if !uncompacted.is_empty() {
                let locale = i18n::normalize_locale(
                    &orch
                        .db
                        .load_settings()
                        .map(|s| s.language)
                        .unwrap_or_default(),
                );
                let digest =
                    build_deterministic_compaction_digest(uncompacted, prior.as_deref(), locale);
                if !digest.trim().is_empty() {
                    let _ = orch.db.set_setting(MASTER_COMPACTED_SUMMARY_KEY, &digest);
                }
            }
        }
    }

    let _ = orch.db.set_setting("master_conversation_id", "");
    let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &current_fp);
    let _ = orch.db.set_setting(MASTER_CONTEXT_USED_TOKENS_KEY, "");
    let _ = orch.db.set_setting(MASTER_CONTEXT_WINDOW_KEY, "");
    logging::info(
        "master-acp",
        "检测到本地 MCP 端口或工作区变更，已自动重建总控底层连接并无缝延续近期对话要点",
    );
    None
}

/// Authoritative backend snapshot of Master's underlying CLI context occupancy &
/// auto-compaction readiness (single source of truth; no latency heuristics).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterContextUsage {
    /// Real current session context tokens reported by the underlying CLI, if available.
    pub used_tokens: Option<i64>,
    /// Context window capacity (tokens) reported by CLI or inferred from model spec.
    pub context_window: Option<i64>,
    /// Real occupancy ratio `used_tokens / context_window`, if both are known.
    pub usage_ratio: Option<f64>,
    /// True when `used_tokens` came directly from live CLI telemetry.
    pub is_exact: bool,
    /// Effective auto-compaction ratio threshold (e.g. `0.65`).
    pub auto_compact_ratio_threshold: f64,
    /// Effective absolute token cap (e.g. `110_000`) so 1M-window sessions compact before degrading.
    pub auto_compact_token_cap: i64,
    /// Active uncompacted messages accumulated since the latest `📦` compaction divider.
    pub active_message_count: usize,
    /// Whether backend policy recommends / triggers automatic session compaction now.
    pub should_auto_compact: bool,
}

impl Default for MasterContextUsage {
    fn default() -> Self {
        Self {
            used_tokens: None,
            context_window: None,
            usage_ratio: None,
            is_exact: false,
            auto_compact_ratio_threshold: AUTO_COMPACT_RATIO_THRESHOLD,
            auto_compact_token_cap: AUTO_COMPACT_ABS_TOKEN_CAP,
            active_message_count: 0,
            should_auto_compact: false,
        }
    }
}

/// Resolves a conservative context window fallback when a CLI reports `used_tokens`
/// without explicitly sending its model context window (e.g. `codex exec --json`).
pub fn infer_context_window(provider_id: &str, model: &str) -> i64 {
    let lower_model = model.trim().to_ascii_lowercase();
    if lower_model.contains("[1m]") || lower_model.contains("1m") {
        return 1_000_000;
    }
    match normalize_provider_id(provider_id).as_str() {
        "agy" => 1_048_576,
        "claude" => 200_000,
        "codex" if lower_model.contains("gpt-5") => 272_000,
        _ => 200_000,
    }
}

fn is_cjk_char(c: char) -> bool {
    let cp = c as u32;
    (0x3000..=0x303f).contains(&cp)
        || (0x3040..=0x30ff).contains(&cp)
        || (0x3400..=0x4dbf).contains(&cp)
        || (0x4e00..=0x9fff).contains(&cp)
        || (0xac00..=0xd7af).contains(&cp)
        || (0xff00..=0xffef).contains(&cp)
}

/// Fast CJK-aware visible token estimator used strictly as a last-resort fallback when
/// a CLI engine emits no native token usage telemetry at all.
pub(crate) fn estimate_messages_tokens(messages: &[MasterMessage]) -> i64 {
    let mut total: i64 = 0;
    for msg in messages {
        let mut cjk: usize = 0;
        let mut non_cjk: usize = 0;
        for ch in msg.content.chars() {
            if is_cjk_char(ch) {
                cjk += 1;
            } else {
                non_cjk += 1;
            }
        }
        let text_tokens = ((cjk as f64) / 1.5 + (non_cjk as f64) / 4.0).ceil() as i64;
        let attachment_tokens = (msg.attachments.len() as i64) * 512;
        total += text_tokens + attachment_tokens + 12;
    }
    total
}

/// Evaluates Master's underlying context usage and auto-compaction trigger solely from
/// real CLI context occupancy (ratio + absolute cap), falling back to visible-token /
/// message-count bounds only when no CLI telemetry is present. Zero latency heuristics.
pub fn evaluate_master_context_usage(
    used_tokens: Option<i64>,
    context_window: Option<i64>,
    provider_id: &str,
    model: &str,
    active_messages: &[MasterMessage],
) -> MasterContextUsage {
    let clean_used = used_tokens.filter(|&u| u > 0);
    let effective_window = context_window
        .filter(|&w| w > 0)
        .or_else(|| clean_used.map(|_| infer_context_window(provider_id, model)));
    let usage_ratio = match (clean_used, effective_window) {
        (Some(u), Some(w)) if w > 0 => Some((u as f64) / (w as f64)),
        _ => None,
    };
    let active_count = active_messages.len();

    let should_auto_compact = match clean_used {
        Some(used) => {
            let ratio_hit = usage_ratio
                .map(|r| r >= AUTO_COMPACT_RATIO_THRESHOLD)
                .unwrap_or(false);
            let emergency_hit = usage_ratio
                .map(|r| r >= AUTO_COMPACT_EMERGENCY_RATIO_THRESHOLD)
                .unwrap_or(false);
            let cap_hit = used >= AUTO_COMPACT_ABS_TOKEN_CAP;
            emergency_hit
                || (active_count >= AUTO_COMPACT_MIN_ACTIVE_MESSAGES && (ratio_hit || cap_hit))
        }
        None => {
            active_count >= AUTO_COMPACT_FALLBACK_MESSAGE_COUNT
                || estimate_messages_tokens(active_messages) >= AUTO_COMPACT_FALLBACK_VISIBLE_TOKENS
        }
    };

    MasterContextUsage {
        used_tokens: clean_used,
        context_window: effective_window,
        usage_ratio,
        is_exact: clean_used.is_some(),
        auto_compact_ratio_threshold: AUTO_COMPACT_RATIO_THRESHOLD,
        auto_compact_token_cap: AUTO_COMPACT_ABS_TOKEN_CAP,
        active_message_count: active_count,
        should_auto_compact,
    }
}

/// Formats a compact human-readable token count (`112K`, `1.0M`, `850`).
pub fn format_compact_tokens_label(tokens: i64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", (tokens as f64) / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{}K", ((tokens as f64) / 1_000.0).round() as i64)
    } else {
        tokens.max(0).to_string()
    }
}

/// Parses protocol-verified real context occupancy and window size from raw NDJSON
/// lines emitted by `claude -p --output-format stream-json --verbose` or `codex exec --json`.
pub(crate) fn extract_provider_line_usage(
    provider_id: &str,
    raw_line: &str,
    observed_used: &mut Option<i64>,
    observed_window: &mut Option<i64>,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw_line) else {
        return;
    };
    let pid = normalize_provider_id(provider_id);
    match pid.as_str() {
        "claude" => {
            let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if kind == "assistant" {
                // Each assistant message carries the live context occupancy for that API call;
                // keeping the latest assistant event avoids summing multi-step tool loops.
                if let Some(usage) = val.get("message").and_then(|m| m.get("usage")) {
                    let input = usage
                        .get("input_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let cache_read = usage
                        .get("cache_read_input_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let cache_create = usage
                        .get("cache_creation_input_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let output = usage
                        .get("output_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let total = input + cache_read + cache_create + output;
                    if total > 0 {
                        *observed_used = Some(total);
                    }
                }
            } else if kind == "result" {
                // `modelUsage.<model>.contextWindow` gives exact context window capacity.
                if let Some(model_map) = val.get("modelUsage").and_then(|v| v.as_object()) {
                    for entry in model_map.values() {
                        if let Some(cw) = entry.get("contextWindow").and_then(|v| v.as_i64()) {
                            if cw > 0 {
                                *observed_window = Some(
                                    observed_window.map(|prev| prev.max(cw)).unwrap_or(cw),
                                );
                            }
                        }
                    }
                }
                // Fallback to result.usage only if no assistant-turn usage was captured.
                if observed_used.is_none() {
                    if let Some(usage) = val.get("usage") {
                        let input = usage
                            .get("input_tokens")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let cache_read = usage
                            .get("cache_read_input_tokens")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let cache_create = usage
                            .get("cache_creation_input_tokens")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let output = usage
                            .get("output_tokens")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let total = input + cache_read + cache_create + output;
                        if total > 0 {
                            *observed_used = Some(total);
                        }
                    }
                }
            }
        }
        "codex" if val.get("type").and_then(|v| v.as_str()) == Some("turn.completed") => {
            if let Some(usage) = val.get("usage") {
                // Verified against codex-cli 0.180.0: `cached_input_tokens` is a subset of `input_tokens`.
                let input = usage
                    .get("input_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let output = usage
                    .get("output_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let total = input + output;
                if total > 0 {
                    *observed_used = Some(total);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_master_msg(role: &str, content: &str, created_at: i64) -> MasterMessage {
        MasterMessage {
            id: uuid::Uuid::new_v4().to_string(),
            role: role.to_string(),
            content: content.to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at,
        }
    }

    #[tokio::test]
    async fn test_reconcile_master_session_mcp_binding_rotates_stale_session_and_preserves_digest() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "baton-mcp-binding-test-{}.db",
            uuid::Uuid::new_v4()
        ));
        let ws = std::env::temp_dir().join(format!("baton-ws-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&ws).unwrap();

        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let old_url = "http://127.0.0.1:51525/mcp/oldsecret";
        let new_url = "http://127.0.0.1:55504/mcp/newsecret";

        // 1. Seed a saved session bound to old_url + recent user/assistant messages
        db.set_setting("master_conversation_id", "conv-old-51525")
            .unwrap();
        db.set_setting(
            MASTER_SESSION_BINDING_KEY,
            &crate::mcp::compute_mcp_binding_fingerprint(old_url, &ws),
        )
        .unwrap();
        db.append_master_message(&MasterMessage {
            id: "m-bind-1".to_string(),
            role: "user".to_string(),
            content: "合入压缩会话优化到 main".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 1,
        })
        .unwrap();
        db.append_master_message(&MasterMessage {
            id: "m-bind-2".to_string(),
            role: "assistant".to_string(),
            content: "准备合入压缩会话优化分支。".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 2,
        })
        .unwrap();

        // 2. Same URL keeps the conversation intact
        assert_eq!(
            reconcile_master_session_mcp_binding(&orch, &ws, old_url).as_deref(),
            Some("conv-old-51525")
        );

        // 3. Port/token change rotates conversation ID and seeds deterministic digest without deleting messages
        assert!(reconcile_master_session_mcp_binding(&orch, &ws, new_url).is_none());
        let settings_after = db.load_settings().unwrap();
        assert!(settings_after.master_conversation_id.is_none());
        let seeded_digest = db
            .get_setting(MASTER_COMPACTED_SUMMARY_KEY)
            .unwrap()
            .unwrap_or_default();
        assert!(seeded_digest.contains("合入压缩会话优化到 main"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_extract_provider_line_usage_matches_live_claude_and_codex_protocols() {
        // 1. Claude Code stream-json: latest assistant occupancy + modelUsage.contextWindow
        let mut used = None;
        let mut window = None;
        extract_provider_line_usage(
            "claude",
            r#"{"type":"assistant","message":{"usage":{"input_tokens":10000,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"output_tokens":100}}}"#,
            &mut used,
            &mut window,
        );
        assert_eq!(used, Some(10_800));
        // Second assistant turn in multi-step tool loop overwrites (does NOT sum!)
        extract_provider_line_usage(
            "claude",
            r#"{"type":"assistant","message":{"usage":{"input_tokens":21253,"cache_read_input_tokens":512,"cache_creation_input_tokens":0,"output_tokens":63}}}"#,
            &mut used,
            &mut window,
        );
        assert_eq!(used, Some(21_828));
        extract_provider_line_usage(
            "claude",
            r#"{"type":"result","usage":{"input_tokens":50000,"output_tokens":500},"modelUsage":{"deepseek-flash[1m]":{"contextWindow":1000000}}}"#,
            &mut used,
            &mut window,
        );
        // Keeps latest assistant occupancy (21828) and captures exact 1M window
        assert_eq!(used, Some(21_828));
        assert_eq!(window, Some(1_000_000));

        // 2. Codex exec --json: cached_input_tokens is a subset of input_tokens
        let mut codex_used = None;
        let mut codex_window = None;
        extract_provider_line_usage(
            "codex",
            r#"{"type":"turn.completed","usage":{"input_tokens":18517,"cached_input_tokens":10368,"output_tokens":5}}"#,
            &mut codex_used,
            &mut codex_window,
        );
        assert_eq!(codex_used, Some(18_522));
        assert_eq!(codex_window, None);
    }

    #[test]
    fn test_evaluate_master_context_usage_ratio_and_cap_without_latency_noise() {
        let msgs: Vec<MasterMessage> = (0..6)
            .map(|i| make_master_msg(if i % 2 == 0 { "user" } else { "assistant" }, "短对话", i))
            .collect();

        // 16k / 1M = 1.56% -> no auto-compact
        let low = evaluate_master_context_usage(Some(16_390), Some(1_048_576), "agy", "", &msgs);
        assert!(low.is_exact);
        assert!(!low.should_auto_compact);
        assert!(low.usage_ratio.unwrap() < 0.02);

        // 115k / 1M = 11% -> triggers via absolute 110k cap so 1M window doesn't bloat
        let cap_hit =
            evaluate_master_context_usage(Some(115_000), Some(1_048_576), "agy", "", &msgs);
        assert!(cap_hit.should_auto_compact);

        // 135k / 200k = 67.5% -> triggers via 65% ratio threshold
        let ratio_hit =
            evaluate_master_context_usage(Some(135_000), Some(200_000), "claude", "", &msgs);
        assert!(ratio_hit.should_auto_compact);

        // Too few active messages (< 6) doesn't compact at 65%, unless emergency >= 85%
        let two_msgs = &msgs[..2];
        let small_count =
            evaluate_master_context_usage(Some(135_000), Some(200_000), "claude", "", two_msgs);
        assert!(!small_count.should_auto_compact);
        let emergency =
            evaluate_master_context_usage(Some(175_000), Some(200_000), "claude", "", two_msgs);
        assert!(emergency.should_auto_compact);
    }
}
