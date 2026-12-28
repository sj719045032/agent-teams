#![allow(dead_code)]
//! OpenAI Codex (`codex`) CLI provider adapter.
//!
//! Supports non-interactive `codex exec --json` and session resumption via
//! `codex exec resume --json <session_id> <prompt>`, mapping Agent Teams'
//! 4-tier permission model to Codex's `--ask-for-approval` and `--sandbox`
//! policies and normalizing Codex JSONL (`ThreadEvent`) output.

use crate::models::ModelInfo;
use crate::worker::provider::{
    default_provider_env, localize_tool_label, normalize_worker_mode, select_program_binary,
    split_model_and_effort, truncate_hint, AgentCliKind, AgentCliProvider,
    AgentProviderCapabilities, NormalizedStreamEvent, PermissionModeMapping, ProviderCommandSpec,
    ProviderRunRequest,
};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct CodexProvider;

impl CodexProvider {
    pub fn new() -> Self {
        Self
    }

    fn resolve_codex_home() -> Option<PathBuf> {
        if let Ok(raw) = std::env::var("CODEX_HOME") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        dirs::home_dir().map(|h| h.join(".codex"))
    }

    /// Dynamically discovers real Codex models from `$CODEX_HOME/config.toml` and
    /// `$CODEX_HOME/models_cache.json` (same sources used by Codex's own `/model` picker).
    pub fn discover_models_from_dir(codex_home: &Path) -> Vec<ModelInfo> {
        let mut results: Vec<ModelInfo> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        let mut push_unique = |id: &str, label: String| {
            let trimmed = id.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                results.push(ModelInfo {
                    id: trimmed.to_string(),
                    label,
                });
            }
        };

        // 1. Parse configured default model & [profiles.*].model from config.toml
        if let Ok(toml_raw) = std::fs::read_to_string(codex_home.join("config.toml")) {
            let mut current_section = String::new();
            for line in toml_raw.lines() {
                let cleaned = line.split('#').next().unwrap_or("").trim();
                if cleaned.is_empty() {
                    continue;
                }
                if cleaned.starts_with('[') && cleaned.ends_with(']') {
                    current_section = cleaned[1..cleaned.len() - 1].trim().to_string();
                    continue;
                }
                if let Some((key, val)) = cleaned.split_once('=') {
                    if key.trim() == "model" {
                        let raw_val = val.trim().trim_matches('"').trim_matches('\'').trim();
                        if !raw_val.is_empty() {
                            if current_section.is_empty() {
                                push_unique(raw_val, format!("{} (Codex 配置默认)", raw_val));
                            } else if let Some(prof) = current_section.strip_prefix("profiles.") {
                                push_unique(
                                    raw_val,
                                    format!("{} (profile: {})", raw_val, prof.trim_matches('"')),
                                );
                            }
                        }
                    }
                }
            }
        }

        // 2. Parse cached models from models_cache.json (sorted by priority)
        if let Ok(cache_raw) = std::fs::read_to_string(codex_home.join("models_cache.json")) {
            if let Ok(val) = serde_json::from_str::<Value>(&cache_raw) {
                let arr_opt = val.get("models").and_then(|v| v.as_array()).or_else(|| val.as_array());
                if let Some(arr) = arr_opt {
                    let mut entries: Vec<(i64, String, String, bool)> = Vec::new();
                    for item in arr {
                        let slug = item
                            .get("slug")
                            .or_else(|| item.get("id"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        if slug.is_empty() {
                            continue;
                        }
                        let display = item
                            .get("display_name")
                            .or_else(|| item.get("name"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(slug);
                        let priority = item
                            .get("priority")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(999);
                        let visibility = item
                            .get("visibility")
                            .and_then(|v| v.as_str())
                            .unwrap_or("list");
                        let hidden = visibility.eq_ignore_ascii_case("hide");
                        entries.push((priority, slug.to_string(), display.to_string(), hidden));
                    }
                    entries.sort_by_key(|(prio, _, _, _)| *prio);

                    let has_visible = entries.iter().any(|(_, _, _, hidden)| !hidden);
                    for (_, slug, display, hidden) in entries {
                        if has_visible && hidden {
                            continue;
                        }
                        let label = if display.eq_ignore_ascii_case(&slug) {
                            display
                        } else {
                            format!("{} ({})", display, slug)
                        };
                        push_unique(&slug, label);
                    }
                }
            }
        }

        results
    }

    /// Fallback Codex model list used only when neither `config.toml` nor `models_cache.json` exists.
    pub fn default_models() -> Vec<ModelInfo> {
        vec![
            ModelInfo {
                id: "gpt-5.4".into(),
                label: "GPT-5.4 (Codex Default)".into(),
            },
            ModelInfo {
                id: "gpt-5.3-codex".into(),
                label: "GPT-5.3 Codex".into(),
            },
            ModelInfo {
                id: "gpt-5.2-codex".into(),
                label: "GPT-5.2 Codex".into(),
            },
            ModelInfo {
                id: "o3".into(),
                label: "OpenAI o3".into(),
            },
            ModelInfo {
                id: "o4-mini".into(),
                label: "OpenAI o4-mini".into(),
            },
        ]
    }
}

fn map_codex_item_status(event_type: &str, item: &Value) -> (String, bool) {
    let raw_status = item.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let exit_code_err = item
        .get("exit_code")
        .and_then(|v| v.as_i64())
        .map(|code| code != 0)
        .unwrap_or(false);
    let has_error_obj = item
        .get("error")
        .map(|e| !e.is_null())
        .unwrap_or(false);

    if raw_status.eq_ignore_ascii_case("failed")
        || raw_status.eq_ignore_ascii_case("error")
        || exit_code_err
        || has_error_obj
    {
        return ("ERROR".to_string(), true);
    }
    if event_type == "item.completed" || raw_status.eq_ignore_ascii_case("completed") {
        return ("DONE".to_string(), false);
    }
    ("ACTIVE".to_string(), false)
}

fn parse_codex_item_event(event_type: &str, item: &Value) -> Vec<NormalizedStreamEvent> {
    let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let call_id = item
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    match item_type {
        "agent_message" | "assistant_message" => {
            let text = item
                .get("text")
                .or_else(|| item.get("content"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let is_final = event_type == "item.completed";
            if text.is_empty() && !is_final {
                return vec![];
            }
            vec![NormalizedStreamEvent::TextDelta {
                step_index: None,
                delta: text,
                is_final,
            }]
        }
        "reasoning" => {
            let text = item
                .get("text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            vec![NormalizedStreamEvent::Thinking { text }]
        }
        "command_execution" => {
            let command = item
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let hint = truncate_hint(command, 64);
            let (state, is_error) = map_codex_item_status(event_type, item);
            let label = localize_tool_label("command_execution");
            let summary = if hint.is_empty() {
                format!("{} ({})", label, state.to_lowercase())
            } else if is_error {
                format!("⚠ {} 失败: {}", label, hint)
            } else {
                format!("{}: {}", label, hint)
            };
            let raw = format!("[tool:command_execution {}] {}", state, hint);
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id,
                tool_name: "command_execution".to_string(),
                state,
                summary_text: summary,
                raw_content: raw,
                is_error,
                total_tokens: None,
            }]
        }
        "file_change" => {
            let paths: Vec<&str> = item
                .get("changes")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| c.get("path").and_then(|p| p.as_str()))
                        .collect()
                })
                .unwrap_or_default();
            let hint = truncate_hint(&paths.join(", "), 64);
            let (state, is_error) = map_codex_item_status(event_type, item);
            let label = localize_tool_label("file_change");
            let summary = if hint.is_empty() {
                format!("{} ({})", label, state.to_lowercase())
            } else if is_error {
                format!("⚠ {} 失败: {}", label, hint)
            } else {
                format!("{}: {}", label, hint)
            };
            let raw = format!("[tool:file_change {}] {}", state, hint);
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id,
                tool_name: "file_change".to_string(),
                state,
                summary_text: summary,
                raw_content: raw,
                is_error,
                total_tokens: None,
            }]
        }
        "mcp_tool_call" => {
            let server = item.get("server").and_then(|v| v.as_str()).unwrap_or("");
            let tool = item.get("tool").and_then(|v| v.as_str()).unwrap_or("mcp");
            let tool_name = if server.is_empty() {
                tool.to_string()
            } else {
                format!("{}:{}", server, tool)
            };
            let (state, is_error) = map_codex_item_status(event_type, item);
            let summary = if is_error {
                format!("⚠ {} 失败", tool_name)
            } else {
                format!("调用 MCP 工具: {}", tool_name)
            };
            let raw = format!("[tool:{} {}]", tool_name, state);
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id,
                tool_name,
                state,
                summary_text: summary,
                raw_content: raw,
                is_error,
                total_tokens: None,
            }]
        }
        "web_search" => {
            let query = item.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let hint = truncate_hint(query, 64);
            let (state, is_error) = map_codex_item_status(event_type, item);
            let label = localize_tool_label("web_search");
            let summary = if hint.is_empty() {
                format!("{} ({})", label, state.to_lowercase())
            } else {
                format!("{}: {}", label, hint)
            };
            let raw = format!("[tool:web_search {}] {}", state, hint);
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id,
                tool_name: "web_search".to_string(),
                state,
                summary_text: summary,
                raw_content: raw,
                is_error,
                total_tokens: None,
            }]
        }
        "error" => {
            // In Codex CLI `ThreadItem::Error`, `item.type == "error"` is used for
            // non-fatal turn notices (e.g. unrecognized `~/.codex/config.toml` keys,
            // deprecation warnings) while the turn continues normally. Fatal turn
            // failures are emitted via top-level `turn.failed`.
            let message = item
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Codex 提示警告")
                .to_string();
            let first_line = message.lines().next().unwrap_or(&message).trim();
            vec![NormalizedStreamEvent::Step {
                step_index: None,
                step_type: "warning".to_string(),
                summary_text: format!("⚠ {}", truncate_hint(first_line, 80)),
                raw_content: message,
                total_tokens: None,
            }]
        }
        _ => vec![],
    }
}

impl AgentCliProvider for CodexProvider {
    fn kind(&self) -> AgentCliKind {
        AgentCliKind::Codex
    }

    fn id(&self) -> &str {
        "codex"
    }

    fn display_name(&self) -> &str {
        "OpenAI Codex (codex)"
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
            candidates.push(home.join(".local/bin/codex").to_string_lossy().to_string());
        }
        candidates.push("/opt/homebrew/bin/codex".to_string());
        candidates.push("/usr/local/bin/codex".to_string());
        candidates.push("codex".to_string());
        candidates
    }

    fn list_models(&self, _binary_path: Option<&str>) -> Vec<ModelInfo> {
        if let Some(dir) = Self::resolve_codex_home() {
            let discovered = Self::discover_models_from_dir(&dir);
            if !discovered.is_empty() {
                return discovered;
            }
        }
        Self::default_models()
    }

    fn map_permission_mode(&self, mode: &str, skip_permissions: bool) -> PermissionModeMapping {
        let normalized = normalize_worker_mode(mode);
        // NOTE: In codex-cli 0.180+, `codex exec` / `codex exec resume` ignores top-level
        // `--ask-for-approval` and immediately rejects human approval prompts in non-interactive
        // mode ("interactive approval is not available in exec mode"). Passing
        // `--dangerously-bypass-approvals-and-sandbox` and/or `-c approval_policy=...` /
        // `-c sandbox_mode=...` directly on `exec` / `exec resume` enforces the exact policy
        // even when resuming an existing thread.
        if skip_permissions || normalized == "turbo" {
            return PermissionModeMapping {
                normalized_mode: normalized.to_string(),
                cli_args: vec![
                    "--dangerously-bypass-approvals-and-sandbox".to_string(),
                    "-c".to_string(),
                    r#"approval_policy="never""#.to_string(),
                ],
                auto_skip_permissions: true,
                description:
                    "Full autonomous without approval prompts or sandbox (--dangerously-bypass-approvals-and-sandbox -c approval_policy=\"never\")"
                        .to_string(),
            };
        }

        match normalized {
            "auto" => PermissionModeMapping {
                normalized_mode: "auto".to_string(),
                cli_args: vec![
                    "-c".to_string(),
                    r#"approval_policy="never""#.to_string(),
                    "-c".to_string(),
                    r#"sandbox_mode="workspace-write""#.to_string(),
                ],
                auto_skip_permissions: false,
                description:
                    "Workspace-sandboxed auto mode (-c approval_policy=\"never\" -c sandbox_mode=\"workspace-write\")"
                        .to_string(),
            },
            "accept-edits" => PermissionModeMapping {
                normalized_mode: "accept-edits".to_string(),
                cli_args: vec![
                    "-c".to_string(),
                    r#"approval_policy="on-request""#.to_string(),
                    "--approvals-reviewer".to_string(),
                    "auto-review".to_string(),
                    "-c".to_string(),
                    r#"sandbox_mode="workspace-write""#.to_string(),
                ],
                auto_skip_permissions: false,
                description:
                    "Workspace write with non-interactive auto-review approvals (-c approval_policy=\"on-request\" --approvals-reviewer auto-review -c sandbox_mode=\"workspace-write\")"
                        .to_string(),
            },
            "plan" => PermissionModeMapping {
                normalized_mode: "plan".to_string(),
                cli_args: vec![
                    "-c".to_string(),
                    r#"approval_policy="never""#.to_string(),
                    "-c".to_string(),
                    r#"sandbox_mode="read-only""#.to_string(),
                ],
                auto_skip_permissions: false,
                description:
                    "Read-only planning sandbox (-c approval_policy=\"never\" -c sandbox_mode=\"read-only\")"
                        .to_string(),
            },
            _ => PermissionModeMapping {
                normalized_mode: "auto".to_string(),
                cli_args: vec![
                    "-c".to_string(),
                    r#"approval_policy="never""#.to_string(),
                    "-c".to_string(),
                    r#"sandbox_mode="workspace-write""#.to_string(),
                ],
                auto_skip_permissions: false,
                description:
                    "Workspace-sandboxed auto mode (-c approval_policy=\"never\" -c sandbox_mode=\"workspace-write\")"
                        .to_string(),
            },
        }
    }

    fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
        if req.workdir.trim().is_empty() {
            return Err(anyhow!("codex worker workdir cannot be empty"));
        }

        let program = select_program_binary(
            req.binary_override.as_deref(),
            &self.default_binary_candidates(),
            "codex",
        );

        let perm = self.map_permission_mode(&req.mode, req.skip_permissions);
        let session_id = req
            .session_id
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());

        let (base_model, reasoning_effort) = split_model_and_effort(&req.model);

        // Place subcommand (`exec` / `exec resume`) first, then subcommand-scoped
        // approval/sandbox/config flags so `codex exec` and `codex exec resume`
        // both honor them (including overriding a resumed thread's saved policy).
        let mut args: Vec<String> = vec!["exec".to_string()];
        if session_id.is_some() {
            args.push("resume".to_string());
        }

        args.extend(perm.cli_args);

        if let Some(effort) = reasoning_effort {
            args.push("-c".to_string());
            args.push(format!("model_reasoning_effort=\"{}\"", effort));
        }

        let mut env = default_provider_env();
        if let Some(mcp_url) = req
            .mcp_url
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            if let Some((clean_url, token)) = crate::mcp::split_mcp_url_and_token(mcp_url) {
                if let Ok(toml_str) = serde_json::to_string(&clean_url) {
                    args.push("-c".to_string());
                    args.push(format!("mcp_servers.orchestrator.url={}", toml_str));
                    args.push("-c".to_string());
                    args.push(format!(
                        "mcp_servers.orchestrator.bearer_token_env_var=\"{}\"",
                        crate::mcp::CODEX_MCP_TOKEN_ENV_VAR
                    ));
                    env.insert(crate::mcp::CODEX_MCP_TOKEN_ENV_VAR.to_string(), token);
                }
            } else if let Ok(toml_str) = serde_json::to_string(mcp_url) {
                args.push("-c".to_string());
                args.push(format!("mcp_servers.orchestrator.url={}", toml_str));
            }
        }

        let is_image_path = |p: &str| -> bool {
            std::path::Path::new(p)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp" | "gif"
                    )
                })
                .unwrap_or(false)
        };
        let image_attachments: Vec<String> = req
            .attachment_paths
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty() && is_image_path(p))
            .collect();
        let file_attachments: Vec<String> = req
            .attachment_paths
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty() && !is_image_path(p))
            .collect();
        let effective_prompt = if file_attachments.is_empty() {
            req.prompt.clone()
        } else {
            crate::worker::provider::append_image_attachment_instructions(
                &req.prompt,
                &file_attachments,
                "read_file",
            )
        };

        if let Some(sid) = session_id {
            args.push("--json".to_string());
            args.push("--skip-git-repo-check".to_string());

            if !base_model.is_empty() {
                args.push("-m".to_string());
                args.push(base_model.to_string());
            }

            for img in &image_attachments {
                args.push("-i".to_string());
                args.push(img.clone());
            }

            // Always emit `--` before positional [SESSION_ID] [PROMPT] so variadic `-i`/`--image` or dash-prefixed prompts are parsed safely.
            args.push("--".to_string());
            args.push(sid.to_string());
            args.push(effective_prompt);
        } else {
            args.push("--json".to_string());
            args.push("--skip-git-repo-check".to_string());
            args.push("-C".to_string());
            args.push(req.workdir.clone());

            if !base_model.is_empty() {
                args.push("-m".to_string());
                args.push(base_model.to_string());
            }

            let mut added_dirs: HashSet<String> = HashSet::new();
            for f in &file_attachments {
                if let Some(parent) = std::path::Path::new(f).parent() {
                    let p_str = parent.to_string_lossy().to_string();
                    if !p_str.is_empty() && added_dirs.insert(p_str.clone()) {
                        args.push("--add-dir".to_string());
                        args.push(p_str);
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

            for img in &image_attachments {
                args.push("-i".to_string());
                args.push(img.clone());
            }

            // Always emit `--` before positional [PROMPT] so variadic `-i, --image <FILE>...` never swallows the prompt.
            args.push("--".to_string());
            args.push(effective_prompt);
        }

        Ok(ProviderCommandSpec {
            program,
            args,
            env,
            stdin_payload: None,
            workdir: req.workdir.clone(),
            cleanup_files: vec![],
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

        let event_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match event_type {
            "thread.started" => {
                let Some(tid) = val.get("thread_id").and_then(|v| v.as_str()) else {
                    return vec![];
                };
                let model = val
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                vec![NormalizedStreamEvent::Init {
                    session_id: tid.to_string(),
                    model,
                }]
            }
            "item.started" | "item.updated" | "item.completed" => {
                let Some(item) = val.get("item") else {
                    return vec![];
                };
                parse_codex_item_event(event_type, item)
            }
            "turn.completed" => {
                let total_tokens = val.get("usage").and_then(|u| {
                    if let Some(total) = u.get("total_tokens").and_then(|v| v.as_i64()) {
                        return Some(total);
                    }
                    let input = u.get("input_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                    let output = u.get("output_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                    let sum = input + output;
                    if sum > 0 { Some(sum) } else { None }
                });
                let response = val
                    .get("final_response")
                    .or_else(|| val.get("response"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let session_id = val
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                vec![NormalizedStreamEvent::Result {
                    response,
                    total_tokens,
                    denied_actions: vec![],
                    session_id,
                }]
            }
            "turn.failed" => {
                let message = val
                    .get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Codex 回合执行失败")
                    .to_string();
                vec![NormalizedStreamEvent::Error { message }]
            }
            "error" => {
                let message = val
                    .get("message")
                    .or_else(|| val.get("error").and_then(|e| e.get("message")))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Codex 执行出错")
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
            task_id: "task-2".into(),
            run_id: 11,
            workdir: "/tmp/codex-repo".into(),
            prompt: "实现单元测试".into(),
            mode: "auto".into(),
            model: "gpt-5.4".into(),
            session_id: None,
            fresh_retry_prompt: None,
            skip_permissions: false,
            attachment_paths: vec![],
            mcp_url: None,
            extra_dirs: vec![],
            binary_override: Some("/opt/homebrew/bin/codex".into()),
        }
    }

    #[test]
    fn test_codex_permission_mode_mapping() {
        let provider = CodexProvider::new();

        let turbo = provider.map_permission_mode("turbo", false);
        assert!(turbo.auto_skip_permissions);
        assert_eq!(
            turbo.cli_args,
            vec![
                "--dangerously-bypass-approvals-and-sandbox",
                "-c",
                r#"approval_policy="never""#,
            ]
        );

        let auto = provider.map_permission_mode("auto", false);
        assert!(!auto.auto_skip_permissions);
        assert_eq!(
            auto.cli_args,
            vec![
                "-c",
                r#"approval_policy="never""#,
                "-c",
                r#"sandbox_mode="workspace-write""#,
            ]
        );

        let accept = provider.map_permission_mode("accept-edits", false);
        assert_eq!(
            accept.cli_args,
            vec![
                "-c",
                r#"approval_policy="on-request""#,
                "--approvals-reviewer",
                "auto-review",
                "-c",
                r#"sandbox_mode="workspace-write""#,
            ]
        );

        let plan = provider.map_permission_mode("plan", false);
        assert_eq!(
            plan.cli_args,
            vec![
                "-c",
                r#"approval_policy="never""#,
                "-c",
                r#"sandbox_mode="read-only""#,
            ]
        );
    }

    #[test]
    fn test_codex_build_worker_command_fresh_and_resume() {
        let provider = CodexProvider::new();

        // Fresh exec with tokenized MCP URL: token must go via env var, never argv
        let mut req = sample_req();
        req.attachment_paths = vec!["/tmp/img1.png".into()];
        req.mcp_url = Some("http://127.0.0.1:43210/mcp/super-secret-master-token".into());
        let spec = provider.build_worker_command(&req).unwrap();

        assert_eq!(spec.program, "/opt/homebrew/bin/codex");
        assert_eq!(spec.workdir, "/tmp/codex-repo");
        assert_eq!(spec.args[0], "exec");
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["-c", r#"approval_policy="never""#]));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["-c", r#"sandbox_mode="workspace-write""#]));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["-c", r#"mcp_servers.orchestrator.url="http://127.0.0.1:43210/mcp""#]));
        assert!(spec.args.windows(2).any(|w| {
            w == [
                "-c",
                r#"mcp_servers.orchestrator.bearer_token_env_var="AGENT_TEAMS_MCP_TOKEN""#,
            ]
        }));
        assert!(!spec
            .args
            .iter()
            .any(|a| a.contains("super-secret-master-token")));
        assert_eq!(
            spec.env
                .get(crate::mcp::CODEX_MCP_TOKEN_ENV_VAR)
                .map(String::as_str),
            Some("super-secret-master-token")
        );
        assert!(spec.args.contains(&"--json".to_string()));
        assert!(spec.args.windows(2).any(|w| w == ["-C", "/tmp/codex-repo"]));
        assert!(spec.args.windows(2).any(|w| w == ["-m", "gpt-5.4"]));
        assert!(spec.args.windows(2).any(|w| w == ["-i", "/tmp/img1.png"]));
        let len = spec.args.len();
        assert_eq!(spec.args[len - 2], "--");
        assert_eq!(spec.args[len - 1], "实现单元测试");

        // Resume exec
        let mut resume_req = sample_req();
        resume_req.mode = "turbo".into();
        resume_req.session_id = Some("0196-thread-uuid".into());
        resume_req.attachment_paths = vec!["/tmp/img2.png".into()];
        let resume_spec = provider.build_worker_command(&resume_req).unwrap();

        assert_eq!(&resume_spec.args[..2], &["exec", "resume"]);
        assert!(resume_spec
            .args
            .contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert!(resume_spec
            .args
            .windows(2)
            .any(|w| w == ["-c", r#"approval_policy="never""#]));
        assert!(resume_spec.args.contains(&"--json".to_string()));
        assert!(!resume_spec.args.contains(&"-C".to_string()));
        assert_eq!(
            &resume_spec.args[resume_spec.args.len() - 3..],
            &[
                "--".to_string(),
                "0196-thread-uuid".to_string(),
                "实现单元测试".to_string()
            ]
        );
    }

    #[test]
    fn test_codex_parse_stream_lines() {
        let provider = CodexProvider::new();

        let init = provider.parse_stream_line(
            r#"{"type":"thread.started","thread_id":"0196-abc","model":"gpt-5.4"}"#,
        );
        assert_eq!(
            init,
            vec![NormalizedStreamEvent::Init {
                session_id: "0196-abc".into(),
                model: Some("gpt-5.4".into()),
            }]
        );

        let thinking = provider.parse_stream_line(
            r#"{"type":"item.completed","item":{"id":"item_0","type":"reasoning","text":"Checking Cargo.toml"}}"#,
        );
        assert_eq!(
            thinking,
            vec![NormalizedStreamEvent::Thinking {
                text: Some("Checking Cargo.toml".into()),
            }]
        );

        let cmd = provider.parse_stream_line(
            r#"{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"cargo test","status":"in_progress"}}"#,
        );
        assert_eq!(
            cmd,
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id: Some("item_1".into()),
                tool_name: "command_execution".into(),
                state: "ACTIVE".into(),
                summary_text: "执行命令: cargo test".into(),
                raw_content: "[tool:command_execution ACTIVE] cargo test".into(),
                is_error: false,
                total_tokens: None,
            }]
        );

        let file_change = provider.parse_stream_line(
            r#"{"type":"item.completed","item":{"id":"item_2","type":"file_change","status":"completed","changes":[{"path":"src/lib.rs","kind":"update"}]}}"#,
        );
        assert_eq!(
            file_change,
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id: Some("item_2".into()),
                tool_name: "file_change".into(),
                state: "DONE".into(),
                summary_text: "修改代码: src/lib.rs".into(),
                raw_content: "[tool:file_change DONE] src/lib.rs".into(),
                is_error: false,
                total_tokens: None,
            }]
        );

        let msg = provider.parse_stream_line(
            r#"{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"已修复全部问题。"}}"#,
        );
        assert_eq!(
            msg,
            vec![NormalizedStreamEvent::TextDelta {
                step_index: None,
                delta: "已修复全部问题。".into(),
                is_final: true,
            }]
        );

        let done = provider.parse_stream_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":800,"cached_input_tokens":200,"output_tokens":350}}"#,
        );
        assert_eq!(
            done,
            vec![NormalizedStreamEvent::Result {
                response: "".into(),
                total_tokens: Some(1150),
                denied_actions: vec![],
                session_id: None,
            }]
        );

        let fail = provider.parse_stream_line(
            r#"{"type":"turn.failed","error":{"message":"rate limit exceeded"}}"#,
        );
        assert_eq!(
            fail,
            vec![NormalizedStreamEvent::Error {
                message: "rate limit exceeded".into(),
            }]
        );
    }

    #[test]
    fn test_codex_edge_cases_and_error_events() {
        let provider = CodexProvider::new();

        let mut bad_req = sample_req();
        bad_req.workdir = "".into();
        assert!(provider.build_worker_command(&bad_req).is_err());

        // skip_permissions upgrades plan mode to bypass approvals & sandbox
        let skip_plan = provider.map_permission_mode("plan", true);
        assert!(skip_plan.auto_skip_permissions);
        assert_eq!(
            skip_plan.cli_args,
            vec![
                "--dangerously-bypass-approvals-and-sandbox",
                "-c",
                r#"approval_policy="never""#,
            ]
        );

        // Dash-prefixed prompt gets `--` guard
        let mut dash_req = sample_req();
        dash_req.prompt = "--explain why tests fail".into();
        let dash_spec = provider.build_worker_command(&dash_req).unwrap();
        let len = dash_spec.args.len();
        assert_eq!(dash_spec.args[len - 2], "--");
        assert_eq!(dash_spec.args[len - 1], "--explain why tests fail");

        // Non-zero exit_code command execution marks tool error
        let failed_cmd = provider.parse_stream_line(
            r#"{"type":"item.completed","item":{"id":"item_9","type":"command_execution","command":"cargo check","status":"completed","exit_code":101}}"#,
        );
        assert_eq!(
            failed_cmd,
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id: Some("item_9".into()),
                tool_name: "command_execution".into(),
                state: "ERROR".into(),
                summary_text: "⚠ 执行命令 失败: cargo check".into(),
                raw_content: "[tool:command_execution ERROR] cargo check".into(),
                is_error: true,
                total_tokens: None,
            }]
        );

        let mcp_call = provider.parse_stream_line(
            r#"{"type":"item.started","item":{"id":"item_10","type":"mcp_tool_call","server":"orchestrator","tool":"dispatch_task","status":"in_progress"}}"#,
        );
        assert_eq!(
            mcp_call,
            vec![NormalizedStreamEvent::ToolUse {
                step_index: None,
                call_id: Some("item_10".into()),
                tool_name: "orchestrator:dispatch_task".into(),
                state: "ACTIVE".into(),
                summary_text: "调用 MCP 工具: orchestrator:dispatch_task".into(),
                raw_content: "[tool:orchestrator:dispatch_task ACTIVE]".into(),
                is_error: false,
                total_tokens: None,
            }]
        );

        let top_err = provider.parse_stream_line(r#"{"type":"error","message":"auth failed"}"#);
        assert_eq!(
            top_err,
            vec![NormalizedStreamEvent::Error {
                message: "auth failed".into(),
            }]
        );

        // Non-fatal config warning emitted as `item.completed` with `item.type == "error"`
        // MUST map to a non-terminal warning Step so the Codex turn can keep running.
        let cfg_warn = provider.parse_stream_line(
            r#"{"type":"item.completed","item":{"id":"item_0","type":"error","message":"Codex is ignoring 1 unrecognized configuration setting.\n  user (~/.codex/config.toml): `mcp_servers.chrome-devtools.type` is ignored."}}"#,
        );
        assert!(matches!(
            cfg_warn.as_slice(),
            [NormalizedStreamEvent::Step { step_type, .. }] if step_type == "warning"
        ));
    }

    #[test]
    fn test_codex_discover_models_from_config_and_cache() {
        let dir = std::env::temp_dir().join(format!("codex-models-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "model = \"gpt-6.2-astra\"\n[profiles.fast]\nmodel = \"gpt-6-luna\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("models_cache.json"),
            r#"{
              "models": [
                {"slug":"gpt-reserve","display_name":"GPT-Reserve","visibility":"hide","priority":1},
                {"slug":"gpt-6-luna","display_name":"GPT-6-Luna","visibility":"list","priority":2},
                {"slug":"gpt-5.6-luna","display_name":"GPT-5.6-Luna","visibility":"list","priority":4}
              ]
            }"#,
        )
        .unwrap();

        let models = CodexProvider::discover_models_from_dir(&dir);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gpt-6.2-astra", "gpt-6-luna", "gpt-5.6-luna"]);
        assert!(models[0].label.contains("Codex 配置默认"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
