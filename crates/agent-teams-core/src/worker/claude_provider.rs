#![allow(dead_code)]
//! Anthropic Claude Code (`claude`) CLI provider adapter.
//!
//! Invokes `claude -p --output-format stream-json --verbose`, supporting
//! `--resume <session_id>`, `--model`, `--permission-mode`,
//! `--dangerously-skip-permissions`, `--mcp-config`, and normalizing Claude
//! Code NDJSON events (`system/init`, `stream_event`, `assistant`, `user`,
//! `result`, `error`).

use crate::attachments;
use crate::models::ModelInfo;
use crate::worker::provider::{
    append_image_attachment_instructions, default_provider_env, localize_tool_label,
    normalize_worker_mode, select_program_binary, split_model_and_effort, truncate_hint,
    AgentCliKind, AgentCliProvider, AgentProviderCapabilities, NormalizedStreamEvent,
    PermissionModeMapping, ProviderCommandSpec, ProviderRunRequest,
};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct ClaudeProvider;

impl ClaudeProvider {
    pub fn new() -> Self {
        Self
    }

    fn resolve_claude_home() -> Option<PathBuf> {
        if let Ok(raw) = std::env::var("CLAUDE_CONFIG_DIR") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        dirs::home_dir().map(|h| h.join(".claude"))
    }

    /// Dynamically discovers real Claude Code models configured in
    /// `~/.claude/settings.json` and `~/.claude/settings.local.json`
    /// (including custom gateway models & alias overrides).
    pub fn discover_models_from_dir(claude_home: &Path) -> Vec<ModelInfo> {
        let mut results: Vec<ModelInfo> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut env_map: HashMap<String, String> = HashMap::new();
        let mut explicit_top_model: Option<String> = None;

        for fname in ["settings.json", "settings.local.json"] {
            let Ok(raw) = std::fs::read_to_string(claude_home.join(fname)) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if let Some(m) = val
                .get("model")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                explicit_top_model = Some(m.to_string());
            }
            if let Some(obj) = val.get("env").and_then(|v| v.as_object()) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        env_map.insert(k.clone(), s.to_string());
                    }
                }
            }
        }

        let push_unique =
            |results: &mut Vec<ModelInfo>, seen: &mut HashSet<String>, id: &str, label: String| {
                let trimmed = id.trim();
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    results.push(ModelInfo {
                        id: trimmed.to_string(),
                        label,
                    });
                }
            };

        // 1. User's active configured default model first
        if let Some(ref m) = explicit_top_model {
            push_unique(
                &mut results,
                &mut seen,
                m,
                format!("{} (Claude 配置默认)", m),
            );
        } else if let Some(m) = env_map.get("ANTHROPIC_MODEL") {
            push_unique(
                &mut results,
                &mut seen,
                m,
                format!("{} (Claude 配置默认)", m),
            );
        }

        // 2. Any other concrete models configured in settings.json env
        let extra_env_keys = [
            ("ANTHROPIC_REASONING_MODEL", "Reasoning"),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "Opus 映射"),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", "Sonnet 映射"),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "Haiku 映射"),
            ("CLAUDE_CODE_SUBAGENT_MODEL", "Subagent"),
            ("ANTHROPIC_SMALL_FAST_MODEL", "Fast"),
        ];
        for (key, tag) in extra_env_keys {
            if let Some(m) = env_map.get(key) {
                push_unique(&mut results, &mut seen, m, format!("{} ({})", m, tag));
            }
        }

        let has_custom_config = !results.is_empty();

        // 3. Always expose Claude Code's 3 standard aliases (showing mapped target if overridden!)
        let alias_defs = [
            (
                "sonnet",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "Claude Sonnet (Latest Alias)",
            ),
            (
                "opus",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "Claude Opus (Latest Alias)",
            ),
            (
                "haiku",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "Claude Haiku (Latest Alias)",
            ),
        ];
        for (alias, env_key, default_label) in alias_defs {
            let label = if let Some(mapped) = env_map.get(env_key) {
                format!("{} → {}", alias, mapped)
            } else {
                default_label.to_string()
            };
            push_unique(&mut results, &mut seen, alias, label);
        }

        // 4. Only append canonical Anthropic fallback IDs if no custom models were configured
        if !has_custom_config {
            push_unique(
                &mut results,
                &mut seen,
                "claude-sonnet-4-6",
                "Claude Sonnet 4.6".to_string(),
            );
            push_unique(
                &mut results,
                &mut seen,
                "claude-opus-4-6",
                "Claude Opus 4.6".to_string(),
            );
        }

        results
    }

    /// Fallback Claude Code model aliases and canonical IDs.
    pub fn default_models() -> Vec<ModelInfo> {
        vec![
            ModelInfo {
                id: "sonnet".into(),
                label: "Claude Sonnet (Latest Alias)".into(),
            },
            ModelInfo {
                id: "opus".into(),
                label: "Claude Opus (Latest Alias)".into(),
            },
            ModelInfo {
                id: "haiku".into(),
                label: "Claude Haiku (Latest Alias)".into(),
            },
            ModelInfo {
                id: "claude-sonnet-4-6".into(),
                label: "Claude Sonnet 4.6".into(),
            },
            ModelInfo {
                id: "claude-opus-4-6".into(),
                label: "Claude Opus 4.6".into(),
            },
        ]
    }
}

fn extract_claude_usage_tokens(usage: &Value) -> Option<i64> {
    if let Some(total) = usage.get("total_tokens").and_then(|v| v.as_i64()) {
        return Some(total);
    }
    let input = usage
        .get("input_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let output = usage
        .get("output_tokens")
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
    let sum = input + output + cache_read + cache_create;
    if sum > 0 { Some(sum) } else { None }
}

fn extract_claude_tool_hint(input: &Value) -> String {
    let raw = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .or_else(|| input.get("command"))
        .or_else(|| input.get("pattern"))
        .or_else(|| input.get("query"))
        .or_else(|| input.get("url"))
        .or_else(|| input.get("description"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    truncate_hint(raw, 64)
}

impl AgentCliProvider for ClaudeProvider {
    fn kind(&self) -> AgentCliKind {
        AgentCliKind::ClaudeCode
    }

    fn id(&self) -> &str {
        "claude"
    }

    fn display_name(&self) -> &str {
        "Claude Code (claude)"
    }

    fn capabilities(&self) -> AgentProviderCapabilities {
        AgentProviderCapabilities {
            supports_mcp: true,
            supports_session_resume: true,
            supports_images: true,
            supports_model_list: true,
            supports_permission_modes: true,
            supports_acp: false,
        }
    }

    fn default_binary_candidates(&self) -> Vec<String> {
        let mut candidates = Vec::new();
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local/bin/claude").to_string_lossy().to_string());
            candidates.push(
                home.join(".claude/local/claude")
                    .to_string_lossy()
                    .to_string(),
            );
        }
        candidates.push("/opt/homebrew/bin/claude".to_string());
        candidates.push("/usr/local/bin/claude".to_string());
        candidates.push("claude".to_string());
        candidates
    }

    fn list_models(&self, _binary_path: Option<&str>) -> Vec<ModelInfo> {
        if let Some(dir) = Self::resolve_claude_home() {
            let discovered = Self::discover_models_from_dir(&dir);
            if !discovered.is_empty() {
                return discovered;
            }
        }
        Self::default_models()
    }

    fn map_permission_mode(&self, mode: &str, skip_permissions: bool) -> PermissionModeMapping {
        let normalized = normalize_worker_mode(mode);
        if skip_permissions || normalized == "turbo" {
            return PermissionModeMapping {
                normalized_mode: normalized.to_string(),
                cli_args: vec![
                    "--permission-mode".to_string(),
                    "bypassPermissions".to_string(),
                    "--dangerously-skip-permissions".to_string(),
                ],
                auto_skip_permissions: true,
                description:
                    "Full autonomous bypass (--permission-mode bypassPermissions --dangerously-skip-permissions)"
                        .to_string(),
            };
        }

        let (claude_mode, desc) = match normalized {
            "accept-edits" => (
                "acceptEdits",
                "Auto-accept file edits (--permission-mode acceptEdits)",
            ),
            "plan" => ("plan", "Read-only planning mode (--permission-mode plan)"),
            _ => ("auto", "Claude Code auto permission mode (--permission-mode auto)"),
        };

        PermissionModeMapping {
            normalized_mode: normalized.to_string(),
            cli_args: vec!["--permission-mode".to_string(), claude_mode.to_string()],
            auto_skip_permissions: false,
            description: desc.to_string(),
        }
    }

    fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
        if req.workdir.trim().is_empty() {
            return Err(anyhow!("claude worker workdir cannot be empty"));
        }

        let program = select_program_binary(
            req.binary_override.as_deref(),
            &self.default_binary_candidates(),
            "claude",
        );

        let effective_prompt =
            append_image_attachment_instructions(&req.prompt, &req.attachment_paths, "Read");

        let perm = self.map_permission_mode(&req.mode, req.skip_permissions);

        let mut args = vec![
            "-p".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
            "--disable-slash-commands".to_string(),
        ];
        args.extend(perm.cli_args);

        let (base_model, reasoning_effort) = split_model_and_effort(&req.model);
        if !base_model.is_empty() {
            args.push("--model".to_string());
            args.push(base_model.to_string());
        }
        if let Some(effort) = reasoning_effort {
            args.push("--effort".to_string());
            args.push(effort.to_string());
        }

        if let Some(ref sid) = req.session_id {
            let trimmed = sid.trim();
            if !trimmed.is_empty() {
                args.push("--resume".to_string());
                args.push(trimmed.to_string());
            }
        }

        let mut cleanup_files = Vec::new();
        if let Some(mcp_url) = req
            .mcp_url
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            let cfg_guard = crate::mcp::write_secure_mcp_config_file("orchestrator", mcp_url)?;
            let cfg_path = cfg_guard.into_path();
            args.push("--mcp-config".to_string());
            args.push(cfg_path.to_string_lossy().to_string());
            cleanup_files.push(cfg_path);
            // Isolate Master/MCP runs from unrelated global MCP servers that may hang on startup.
            args.push("--strict-mcp-config".to_string());
        }

        let mut added_dirs: HashSet<String> = HashSet::new();
        if !req.attachment_paths.is_empty() {
            let att_dir = attachments::attachments_dir().to_string_lossy().to_string();
            if added_dirs.insert(att_dir.clone()) {
                args.push("--add-dir".to_string());
                args.push(att_dir);
            }
            for att in &req.attachment_paths {
                if let Some(parent) = Path::new(att).parent() {
                    let p_str = parent.to_string_lossy().to_string();
                    if !p_str.is_empty() && added_dirs.insert(p_str.clone()) {
                        args.push("--add-dir".to_string());
                        args.push(p_str);
                    }
                }
            }
        }
        for dir in &req.extra_dirs {
            let trimmed = dir.trim();
            if !trimmed.is_empty() && added_dirs.insert(trimmed.to_string()) {
                args.push("--add-dir".to_string());
                args.push(trimmed.to_string());
            }
        }

        // Always emit `--` before the positional prompt so variadic options like
        // `--mcp-config <configs...>` and `--add-dir <directories...>` never swallow it.
        args.push("--".to_string());
        args.push(effective_prompt);

        Ok(ProviderCommandSpec {
            program,
            args,
            env: default_provider_env(),
            stdin_payload: None,
            workdir: req.workdir.clone(),
            cleanup_files,
        })
    }

    fn parse_stream_line(&self, line: &str) -> Vec<NormalizedStreamEvent> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return vec![];
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            return vec![];
        };

        let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match msg_type {
            "system" => {
                let subtype = val.get("subtype").and_then(|v| v.as_str()).unwrap_or("");
                if subtype == "init" {
                    let Some(sid) = val.get("session_id").and_then(|v| v.as_str()) else {
                        return vec![];
                    };
                    let model = val
                        .get("model")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    return vec![NormalizedStreamEvent::Init {
                        session_id: sid.to_string(),
                        model,
                    }];
                }
                if subtype == "api_retry" {
                    let attempt = val.get("attempt").and_then(|v| v.as_i64()).unwrap_or(1);
                    let max_retries = val
                        .get("max_retries")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let status = val
                        .get("error_status")
                        .and_then(|v| v.as_i64())
                        .map(|s| format!("HTTP {}", s))
                        .unwrap_or_else(|| {
                            val.get("error")
                                .and_then(|v| v.as_str())
                                .unwrap_or("api_error")
                                .to_string()
                        });
                    let summary = if max_retries > 0 {
                        format!("⚠ API 重试 ({}/{}): {}", attempt, max_retries, status)
                    } else {
                        format!("⚠ API 重试 #{}: {}", attempt, status)
                    };
                    return vec![NormalizedStreamEvent::Step {
                        step_index: None,
                        step_type: "api_retry".to_string(),
                        summary_text: summary,
                        raw_content: trimmed.to_string(),
                        total_tokens: None,
                    }];
                }
                vec![]
            }
            "stream_event" => {
                let Some(inner) = val.get("event") else {
                    return vec![];
                };
                if inner.get("type").and_then(|v| v.as_str()) == Some("content_block_delta") {
                    if let Some(delta_obj) = inner.get("delta") {
                        let delta_type = delta_obj
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        match delta_type {
                            "text_delta" => {
                                if let Some(text) = delta_obj.get("text").and_then(|v| v.as_str()) {
                                    if !text.is_empty() {
                                        return vec![NormalizedStreamEvent::TextDelta {
                                            step_index: inner.get("index").and_then(|v| v.as_i64()),
                                            delta: text.to_string(),
                                            is_final: false,
                                        }];
                                    }
                                }
                            }
                            "thinking_delta" => {
                                let text = delta_obj
                                    .get("thinking")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                return vec![NormalizedStreamEvent::Thinking { text }];
                            }
                            _ => {}
                        }
                    }
                }
                vec![]
            }
            "assistant" => {
                let Some(message) = val.get("message") else {
                    return vec![];
                };
                let total_tokens = message.get("usage").and_then(extract_claude_usage_tokens);
                let Some(blocks) = message.get("content").and_then(|v| v.as_array()) else {
                    return vec![];
                };

                let mut events = Vec::new();
                for block in blocks {
                    let btype = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    match btype {
                        "thinking" => {
                            let text = block
                                .get("thinking")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            events.push(NormalizedStreamEvent::Thinking { text });
                        }
                        "text" => {
                            if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                                if !text.is_empty() {
                                    events.push(NormalizedStreamEvent::TextDelta {
                                        step_index: None,
                                        delta: text.to_string(),
                                        is_final: true,
                                    });
                                }
                            }
                        }
                        "tool_use" => {
                            let tool_name = block
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool")
                                .to_string();
                            let call_id = block
                                .get("id")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            let hint = block
                                .get("input")
                                .map(extract_claude_tool_hint)
                                .unwrap_or_default();
                            let label = localize_tool_label(&tool_name);
                            let summary = if hint.is_empty() {
                                format!("{} (active)", label)
                            } else {
                                format!("{}: {}", label, hint)
                            };
                            let raw = format!("[tool:{} ACTIVE] {}", tool_name, hint);
                            events.push(NormalizedStreamEvent::ToolUse {
                                step_index: None,
                                call_id,
                                tool_name,
                                state: "ACTIVE".to_string(),
                                summary_text: summary,
                                raw_content: raw,
                                is_error: false,
                                total_tokens,
                            });
                        }
                        _ => {}
                    }
                }
                events
            }
            "user" => {
                let Some(blocks) = val
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                else {
                    return vec![];
                };
                let mut events = Vec::new();
                for block in blocks {
                    if block.get("type").and_then(|v| v.as_str()) != Some("tool_result") {
                        continue;
                    }
                    let is_error = block
                        .get("is_error")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !is_error {
                        continue;
                    }
                    let call_id = block
                        .get("tool_use_id")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    let detail = block
                        .get("content")
                        .and_then(|c| c.as_str())
                        .map(|s| truncate_hint(s, 64))
                        .unwrap_or_else(|| "工具调用被拒绝或失败".to_string());
                    events.push(NormalizedStreamEvent::ToolUse {
                        step_index: None,
                        call_id,
                        tool_name: "tool_result".to_string(),
                        state: "ERROR".to_string(),
                        summary_text: format!("⚠ 工具执行失败: {}", detail),
                        raw_content: format!("[tool:tool_result ERROR] {}", detail),
                        is_error: true,
                        total_tokens: None,
                    });
                }
                events
            }
            "result" => {
                let is_error = val
                    .get("is_error")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let subtype = val
                    .get("subtype")
                    .and_then(|v| v.as_str())
                    .unwrap_or("success");

                if is_error || subtype.starts_with("error") {
                    let message = val
                        .get("result")
                        .or_else(|| val.get("error"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Claude Code 执行失败")
                        .to_string();
                    return vec![NormalizedStreamEvent::Error { message }];
                }

                let response = val
                    .get("result")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let total_tokens = val.get("usage").and_then(extract_claude_usage_tokens);
                let session_id = val
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let denied_actions: Vec<String> = val
                    .get("permission_denials")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|item| {
                                item.as_str()
                                    .map(|s| s.to_string())
                                    .or_else(|| {
                                        item.get("tool_name")
                                            .or_else(|| item.get("tool"))
                                            .or_else(|| item.get("reason"))
                                            .and_then(|x| x.as_str())
                                            .map(|s| s.to_string())
                                    })
                                    .unwrap_or_else(|| item.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                vec![NormalizedStreamEvent::Result {
                    response,
                    total_tokens,
                    denied_actions,
                    session_id,
                }]
            }
            "error" => {
                let message = val
                    .get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .or_else(|| val.get("message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Claude Code 返回错误")
                    .to_string();
                vec![NormalizedStreamEvent::Error { message }]
            }
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_req() -> ProviderRunRequest {
        ProviderRunRequest {
            task_id: "task-3".into(),
            run_id: 21,
            workdir: "/tmp/claude-repo".into(),
            prompt: "重构路由层".into(),
            mode: "accept-edits".into(),
            model: "sonnet".into(),
            session_id: None,
            fresh_retry_prompt: None,
            skip_permissions: false,
            attachment_paths: vec![],
            mcp_url: None,
            extra_dirs: vec![],
            binary_override: Some("/Users/test/.local/bin/claude".into()),
        }
    }

    #[test]
    fn test_claude_permission_mode_mapping() {
        let provider = ClaudeProvider::new();

        let turbo = provider.map_permission_mode("turbo", false);
        assert!(turbo.auto_skip_permissions);
        assert_eq!(
            turbo.cli_args,
            vec![
                "--permission-mode",
                "bypassPermissions",
                "--dangerously-skip-permissions"
            ]
        );

        let auto = provider.map_permission_mode("auto", false);
        assert!(!auto.auto_skip_permissions);
        assert_eq!(auto.cli_args, vec!["--permission-mode", "auto"]);

        let accept = provider.map_permission_mode("accept-edits", false);
        assert_eq!(accept.cli_args, vec!["--permission-mode", "acceptEdits"]);

        let plan = provider.map_permission_mode("plan", false);
        assert_eq!(plan.cli_args, vec!["--permission-mode", "plan"]);
    }

    #[test]
    fn test_claude_build_worker_command_with_resume_and_mcp() {
        let provider = ClaudeProvider::new();
        let mut req = sample_req();
        req.mode = "turbo".into();
        req.session_id = Some("sess-uuid-42".into());
        req.mcp_url = Some("http://127.0.0.1:44123/mcp".into());
        req.attachment_paths = vec!["/tmp/shots/ui.png".into()];

        let spec = provider.build_worker_command(&req).unwrap();
        assert_eq!(spec.program, "/Users/test/.local/bin/claude");
        assert!(spec.args.contains(&"-p".to_string()));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"]));
        assert!(spec.args.contains(&"--verbose".to_string()));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--permission-mode", "bypassPermissions"]));
        assert!(spec
            .args
            .contains(&"--dangerously-skip-permissions".to_string()));
        assert!(spec.args.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--resume", "sess-uuid-42"]));
        let mcp_idx = spec
            .args
            .iter()
            .position(|a| a == "--mcp-config")
            .expect("expected --mcp-config");
        let cfg_path = std::path::PathBuf::from(&spec.args[mcp_idx + 1]);
        assert_eq!(spec.cleanup_files, vec![cfg_path.clone()]);
        assert!(!spec.args.iter().any(|a| a.contains("http://127.0.0.1:44123/mcp")));
        let mcp_raw = std::fs::read_to_string(&cfg_path).unwrap();
        let mcp_val: Value = serde_json::from_str(&mcp_raw).unwrap();
        assert_eq!(
            mcp_val["mcpServers"]["orchestrator"]["url"],
            "http://127.0.0.1:44123/mcp"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_file(&cfg_path);
        assert!(spec.args.contains(&"--strict-mcp-config".to_string()));
        assert!(spec.args.windows(2).any(|w| w == ["--add-dir", "/tmp/shots"]));
        // Must place `--` right before the positional prompt so variadic `--add-dir` / `--mcp-config` cannot swallow it
        let len = spec.args.len();
        assert_eq!(spec.args[len - 2], "--");
        assert!(spec.args[len - 1].contains("请先调用 Read 工具查看附件内容"));
    }

    #[test]
    fn test_claude_parse_stream_lines() {
        let provider = ClaudeProvider::new();

        let init = provider.parse_stream_line(
            r#"{"type":"system","subtype":"init","session_id":"cc-sess-1","model":"claude-sonnet-4-6"}"#,
        );
        assert_eq!(
            init,
            vec![NormalizedStreamEvent::Init {
                session_id: "cc-sess-1".into(),
                model: Some("claude-sonnet-4-6".into()),
            }]
        );

        let assistant_multi = provider.parse_stream_line(
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Inspecting files"},{"type":"text","text":"先查看入口文件"},{"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"src/main.rs"}}],"usage":{"input_tokens":500,"output_tokens":120}}}"#,
        );
        assert_eq!(assistant_multi.len(), 3);
        assert_eq!(
            assistant_multi[0],
            NormalizedStreamEvent::Thinking {
                text: Some("Inspecting files".into()),
            }
        );
        assert_eq!(
            assistant_multi[1],
            NormalizedStreamEvent::TextDelta {
                step_index: None,
                delta: "先查看入口文件".into(),
                is_final: true,
            }
        );
        assert_eq!(
            assistant_multi[2],
            NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id: Some("toolu_1".into()),
                tool_name: "Read".into(),
                state: "ACTIVE".into(),
                summary_text: "读取文件: src/main.rs".into(),
                raw_content: "[tool:Read ACTIVE] src/main.rs".into(),
                is_error: false,
                total_tokens: Some(620),
            }
        );

        let partial = provider.parse_stream_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"流式片段"}}}"#,
        );
        assert_eq!(
            partial,
            vec![NormalizedStreamEvent::TextDelta {
                step_index: Some(1),
                delta: "流式片段".into(),
                is_final: false,
            }]
        );

        let tool_err = provider.parse_stream_line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","is_error":true,"content":"Permission denied for Bash"}]}}"#,
        );
        assert_eq!(tool_err.len(), 1);
        match &tool_err[0] {
            NormalizedStreamEvent::ToolUse {
                is_error,
                call_id,
                summary_text,
                ..
            } => {
                assert!(*is_error);
                assert_eq!(call_id.as_deref(), Some("toolu_1"));
                assert!(summary_text.contains("Permission denied for Bash"));
            }
            other => panic!("expected ToolUse error, got {:?}", other),
        }

        let res = provider.parse_stream_line(
            r#"{"type":"result","subtype":"success","is_error":false,"result":"路由重构完成","session_id":"cc-sess-1","usage":{"input_tokens":1000,"output_tokens":400,"cache_read_input_tokens":100},"permission_denials":[{"tool_name":"Bash"}]}"#,
        );
        assert_eq!(
            res,
            vec![NormalizedStreamEvent::Result {
                response: "路由重构完成".into(),
                total_tokens: Some(1500),
                denied_actions: vec!["Bash".into()],
                session_id: Some("cc-sess-1".into()),
            }]
        );

        let err = provider.parse_stream_line(
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"API key invalid"}"#,
        );
        assert_eq!(
            err,
            vec![NormalizedStreamEvent::Error {
                message: "API key invalid".into(),
            }]
        );
    }

    #[test]
    fn test_claude_edge_cases_and_stream_thinking() {
        let provider = ClaudeProvider::new();

        let mut bad_req = sample_req();
        bad_req.workdir = " ".into();
        assert!(provider.build_worker_command(&bad_req).is_err());

        // skip_permissions overrides plan mode
        let skip_plan = provider.map_permission_mode("plan", true);
        assert!(skip_plan.auto_skip_permissions);
        assert_eq!(
            skip_plan.cli_args,
            vec![
                "--permission-mode",
                "bypassPermissions",
                "--dangerously-skip-permissions"
            ]
        );

        // Dash-prefixed prompt gets `--` guard
        let mut dash_req = sample_req();
        dash_req.prompt = "- check logs".into();
        let dash_spec = provider.build_worker_command(&dash_req).unwrap();
        let len = dash_spec.args.len();
        assert_eq!(dash_spec.args[len - 2], "--");
        assert_eq!(dash_spec.args[len - 1], "- check logs");

        let thinking_delta = provider.parse_stream_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"规划修改步骤"}}}"#,
        );
        assert_eq!(
            thinking_delta,
            vec![NormalizedStreamEvent::Thinking {
                text: Some("规划修改步骤".into()),
            }]
        );

        let top_err = provider.parse_stream_line(
            r#"{"type":"error","error":{"message":"overloaded_error"}}"#,
        );
        assert_eq!(
            top_err,
            vec![NormalizedStreamEvent::Error {
                message: "overloaded_error".into(),
            }]
        );
    }

    #[test]
    fn test_claude_discover_models_from_settings() {
        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-claude-models-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(
            tmp.join("settings.json"),
            r#"{
              "env": {
                "ANTHROPIC_MODEL": "deepseek-flash[1m]",
                "ANTHROPIC_REASONING_MODEL": "claude-opus-4-6",
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "deepseek-flash",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "deepseek-flash",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "deepseek-flash"
              }
            }"#,
        )
        .unwrap();

        let models = ClaudeProvider::discover_models_from_dir(&tmp);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids[0], "deepseek-flash[1m]");
        assert!(ids.contains(&"claude-opus-4-6"));
        assert!(ids.contains(&"deepseek-flash"));
        assert!(ids.contains(&"sonnet"));
        assert!(ids.contains(&"opus"));
        assert!(ids.contains(&"haiku"));
        let sonnet = models.iter().find(|m| m.id == "sonnet").unwrap();
        assert_eq!(sonnet.label, "sonnet → deepseek-flash");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
