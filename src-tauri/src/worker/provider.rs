#![allow(dead_code)]
//! Multi-CLI agent provider abstraction layer.
//!
//! Defines the provider-neutral types (`AgentCliKind`, `AgentProviderCapabilities`,
//! `ProviderBinaryStatus`, `ProviderRunRequest`, `ProviderCommandSpec`,
//! `NormalizedStreamEvent`) and the `AgentCliProvider` trait implemented by
//! concrete CLI adapters (`agy`, `codex`, `claude`, or custom CLIs).

use crate::models::ModelInfo;
use crate::worker::enriched_path_env;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Supported agent CLI backends.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentCliKind {
    Agy,
    Codex,
    ClaudeCode,
    Custom(String),
}

impl AgentCliKind {
    /// Canonical lowercase provider identifier.
    pub fn id(&self) -> &str {
        match self {
            AgentCliKind::Agy => "agy",
            AgentCliKind::Codex => "codex",
            AgentCliKind::ClaudeCode => "claude",
            AgentCliKind::Custom(name) => name.as_str(),
        }
    }

    /// Parses a provider id or common alias into an `AgentCliKind`.
    pub fn from_id(raw: &str) -> Self {
        let trimmed = raw.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "agy" | "antigravity" => AgentCliKind::Agy,
            "codex" | "openai-codex" | "openai_codex" => AgentCliKind::Codex,
            "claude" | "claude-code" | "claude_code" | "claudecode" | "cc" => {
                AgentCliKind::ClaudeCode
            }
            _ => AgentCliKind::Custom(trimmed.to_ascii_lowercase()),
        }
    }
}

impl fmt::Display for AgentCliKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// Capability matrix advertised by a CLI provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProviderCapabilities {
    pub supports_mcp: bool,
    pub supports_session_resume: bool,
    pub supports_images: bool,
    pub supports_model_list: bool,
    pub supports_permission_modes: bool,
    pub supports_acp: bool,
}

/// Result of probing a provider CLI binary on the local machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderBinaryStatus {
    pub provider_id: String,
    pub kind: AgentCliKind,
    pub display_name: String,
    pub installed: bool,
    pub resolved_path: Option<String>,
    pub version: Option<String>,
    pub capabilities: AgentProviderCapabilities,
    pub warning: Option<String>,
}

/// Provider-specific CLI flag mapping for Agent Teams' 4-tier permission model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionModeMapping {
    pub normalized_mode: String,
    pub cli_args: Vec<String>,
    pub auto_skip_permissions: bool,
    pub description: String,
}

/// Provider-agnostic request describing a single worker execution turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRunRequest {
    pub task_id: String,
    pub run_id: u64,
    pub workdir: String,
    pub prompt: String,
    /// One of: `turbo` | `auto` | `accept-edits` | `plan`
    pub mode: String,
    pub model: String,
    pub session_id: Option<String>,
    /// Optional self-contained fallback prompt used if resuming `session_id` fails
    /// due to a corrupted/missing CLI session file and the runner retries fresh.
    #[serde(default)]
    pub fresh_retry_prompt: Option<String>,
    pub skip_permissions: bool,
    #[serde(default)]
    pub attachment_paths: Vec<String>,
    pub mcp_url: Option<String>,
    #[serde(default)]
    pub extra_dirs: Vec<String>,
    pub binary_override: Option<String>,
}

/// Fully constructed process invocation specification ready to be spawned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub stdin_payload: Option<String>,
    pub workdir: String,
}

/// Provider-neutral streaming events aligned with `crate::worker::WorkerEvent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NormalizedStreamEvent {
    Init {
        session_id: String,
        model: Option<String>,
    },
    TextDelta {
        step_index: Option<i64>,
        delta: String,
        is_final: bool,
    },
    Thinking {
        text: Option<String>,
    },
    ToolUse {
        step_index: Option<i64>,
        call_id: Option<String>,
        tool_name: String,
        state: String,
        summary_text: String,
        raw_content: String,
        is_error: bool,
        total_tokens: Option<i64>,
    },
    Step {
        step_index: Option<i64>,
        step_type: String,
        summary_text: String,
        raw_content: String,
        total_tokens: Option<i64>,
    },
    Result {
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
        session_id: Option<String>,
    },
    Error {
        message: String,
    },
}

/// Core abstraction implemented by every supported Agent CLI adapter.
pub trait AgentCliProvider: Send + Sync {
    fn kind(&self) -> AgentCliKind;
    fn id(&self) -> &str;
    fn display_name(&self) -> &str;
    fn capabilities(&self) -> AgentProviderCapabilities;
    fn default_binary_candidates(&self) -> Vec<String>;

    /// Read-only binary probe using `custom_path` (if given) or `default_binary_candidates()`.
    fn detect_binary(&self, custom_path: Option<&str>) -> ProviderBinaryStatus {
        let candidates = self.default_binary_candidates();
        let resolved = resolve_binary_path(custom_path, &candidates);
        match resolved {
            Some(path) => {
                let (executable, version) = probe_binary_version(&path);
                let warning = if executable {
                    None
                } else {
                    Some(format!(
                        "{} 路径存在但执行版本检测失败: {}",
                        self.display_name(),
                        path
                    ))
                };
                ProviderBinaryStatus {
                    provider_id: self.id().to_string(),
                    kind: self.kind(),
                    display_name: self.display_name().to_string(),
                    installed: executable,
                    resolved_path: Some(path),
                    version,
                    capabilities: self.capabilities(),
                    warning,
                }
            }
            None => {
                let target = custom_path
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| self.id());
                ProviderBinaryStatus {
                    provider_id: self.id().to_string(),
                    kind: self.kind(),
                    display_name: self.display_name().to_string(),
                    installed: false,
                    resolved_path: None,
                    version: None,
                    capabilities: self.capabilities(),
                    warning: Some(format!("未检测到可执行 {} CLI ({})", self.display_name(), target)),
                }
            }
        }
    }

    fn list_models(&self, binary_path: Option<&str>) -> Vec<ModelInfo>;

    fn map_permission_mode(&self, mode: &str, skip_permissions: bool) -> PermissionModeMapping;

    fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec>;

    fn parse_stream_line(&self, line: &str) -> Vec<NormalizedStreamEvent>;
}

/// Normalizes a user-facing Agent Teams permission mode into the canonical 4-tier set.
pub fn normalize_worker_mode(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "turbo" => "turbo",
        "auto" => "auto",
        "accept-edits" | "accept_edits" | "acceptedits" => "accept-edits",
        "plan" => "plan",
        _ => "auto",
    }
}

/// Splits an optional `<model>@<effort>` specification (used for `codex` and `claude`
/// where reasoning effort is passed as a separate CLI flag) into `(base_model, effort)`.
/// Valid effort tiers: `low`, `medium`, `high`, `xhigh`, `max`.
pub fn split_model_and_effort(raw: &str) -> (&str, Option<&'static str>) {
    let trimmed = raw.trim();
    if let Some((base, suffix)) = trimmed.rsplit_once('@') {
        let effort = match suffix.trim().to_ascii_lowercase().as_str() {
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            "xhigh" => Some("xhigh"),
            "max" => Some("max"),
            _ => None,
        };
        if effort.is_some() {
            return (base.trim(), effort);
        }
    }
    (trimmed, None)
}

/// Expands a leading `~/` to the user's home directory.
pub fn expand_tilde_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir()
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_else(|| trimmed.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    trimmed.to_string()
}

/// Resolves an executable binary path from an optional custom path or candidate list.
pub fn resolve_binary_path(custom_path: Option<&str>, candidates: &[String]) -> Option<String> {
    if let Some(custom) = custom_path.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde_path(custom);
        if is_file_path(&expanded) {
            return Some(expanded);
        }
        if !expanded.contains('/') && !expanded.contains('\\') {
            if let Some(found) = find_in_path(&expanded, &enriched_path_env()) {
                return Some(found);
            }
        }
        return None;
    }

    let path_env = enriched_path_env();
    for candidate in candidates {
        let expanded = expand_tilde_path(candidate);
        if expanded.is_empty() {
            continue;
        }
        if expanded.contains('/') || expanded.contains('\\') {
            if is_file_path(&expanded) {
                return Some(expanded);
            }
        } else if let Some(found) = find_in_path(&expanded, &path_env) {
            return Some(found);
        }
    }
    None
}

/// Chooses the executable string for `ProviderCommandSpec::program`.
pub fn select_program_binary(
    binary_override: Option<&str>,
    candidates: &[String],
    fallback_name: &str,
) -> String {
    if let Some(ov) = binary_override.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return expand_tilde_path(ov);
    }
    resolve_binary_path(None, candidates).unwrap_or_else(|| fallback_name.to_string())
}

fn is_file_path(path: &str) -> bool {
    let p = Path::new(path);
    p.is_file()
}

fn find_in_path(bin_name: &str, path_env: &str) -> Option<String> {
    for dir in path_env.split(':') {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            continue;
        }
        let full: PathBuf = Path::new(trimmed).join(bin_name);
        if full.is_file() {
            return Some(full.to_string_lossy().to_string());
        }
    }
    None
}

/// Runs `<binary> --version` (falling back to `--help`) strictly read-only to verify executability.
pub fn probe_binary_version(binary_path: &str) -> (bool, Option<String>) {
    let env_path = enriched_path_env();
    if let Ok(out) = Command::new(binary_path)
        .arg("--version")
        .env("PATH", &env_path)
        .output()
    {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let version = first_non_empty_line(&stdout).or_else(|| first_non_empty_line(&stderr));
            return (true, version);
        }
    }

    if let Ok(out) = Command::new(binary_path)
        .arg("--help")
        .env("PATH", &env_path)
        .output()
    {
        if out.status.success() {
            return (true, None);
        }
    }

    (false, None)
}

fn first_non_empty_line(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(|l| l.to_string())
}

/// Safely truncates a parameter hint to `max_chars` Unicode scalar values.
pub fn truncate_hint(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let short: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        format!("{}…", short)
    } else {
        short
    }
}

/// Maps common coding-agent tool names across `agy`, `codex`, and `claude` to consistent Chinese labels.
pub fn localize_tool_label(tool_name: &str) -> &str {
    match tool_name {
        "read_file" | "view_file" | "Read" => "读取文件",
        "write_file" | "write_to_file" | "Write" => "写入文件",
        "edit_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "Edit"
        | "MultiEdit"
        | "file_change" => "修改代码",
        "run_command" | "Bash" | "command_execution" => "执行命令",
        "grep_search" | "find_by_name" | "Grep" | "Glob" => "搜索代码",
        "list_dir" | "LS" => "浏览目录",
        "WebSearch" | "web_search" => "网页搜索",
        "WebFetch" => "抓取网页",
        "swarm" => "调度 Swarm 成员",
        "post_message" => "Swarm 留言板发言",
        "read_board" => "查看 Swarm 留言板",
        "swarm_wait" => "等待团队成员回报",
        "invoke_subagent" | "Task" => "派发子 Agent",
        "SendMessage" => "通知子 Agent",
        "ListAgents" => "查看子 Agent 状态",
        "Monitor" => "监控子任务",
        "EnterWorktree" | "ExitWorktree" => "切换隔离工作区",
        "Workflow" | "run_workflow" => "运行多 Agent 工作流",
        "ask_question" | "AskUserQuestion" => "向用户确认选项",
        "team_roster" => "查看小队花名册",
        "team_post" => "小队留言板发言",
        "team_read" => "读取小队留言板",
        other => other,
    }
}

/// Builds a default environment map containing enriched `PATH`.
pub fn default_provider_env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("PATH".to_string(), enriched_path_env());
    env
}

/// Builds a standardized image-attachment prompt suffix for CLIs that read image attachments via file tools.
pub fn append_image_attachment_instructions(
    prompt: &str,
    attachment_paths: &[String],
    read_tool_hint: &str,
) -> String {
    if attachment_paths.is_empty() {
        return prompt.to_string();
    }
    let list = attachment_paths
        .iter()
        .enumerate()
        .map(|(i, p)| format!("{}. {}", i + 1, p))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{}\n\n[用户附带了以下图片附件，请先调用 {} 工具查看图片内容再结合执行]\n{}",
        prompt, read_tool_hint, list
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_agent_cli_kind_parsing_and_display() {
        assert_eq!(AgentCliKind::from_id("agy"), AgentCliKind::Agy);
        assert_eq!(AgentCliKind::from_id("Antigravity"), AgentCliKind::Agy);
        assert_eq!(AgentCliKind::from_id("codex"), AgentCliKind::Codex);
        assert_eq!(AgentCliKind::from_id("openai-codex"), AgentCliKind::Codex);
        assert_eq!(AgentCliKind::from_id("claude"), AgentCliKind::ClaudeCode);
        assert_eq!(AgentCliKind::from_id("claude-code"), AgentCliKind::ClaudeCode);
        assert_eq!(AgentCliKind::from_id("cc"), AgentCliKind::ClaudeCode);
        assert_eq!(
            AgentCliKind::from_id("MyCustomCLI"),
            AgentCliKind::Custom("mycustomcli".into())
        );

        assert_eq!(AgentCliKind::Agy.to_string(), "agy");
        assert_eq!(AgentCliKind::Codex.to_string(), "codex");
        assert_eq!(AgentCliKind::ClaudeCode.to_string(), "claude");
        assert_eq!(AgentCliKind::Custom("aider".into()).to_string(), "aider");
    }

    #[test]
    fn test_normalize_worker_mode_and_truncate_utf8() {
        assert_eq!(normalize_worker_mode("turbo"), "turbo");
        assert_eq!(normalize_worker_mode("AUTO"), "auto");
        assert_eq!(normalize_worker_mode("accept_edits"), "accept-edits");
        assert_eq!(normalize_worker_mode("acceptEdits"), "accept-edits");
        assert_eq!(normalize_worker_mode("plan"), "plan");
        assert_eq!(normalize_worker_mode("unknown"), "auto");

        assert_eq!(
            split_model_and_effort("gpt-6-luna@high"),
            ("gpt-6-luna", Some("high"))
        );
        assert_eq!(split_model_and_effort("@xhigh"), ("", Some("xhigh")));
        assert_eq!(split_model_and_effort("sonnet"), ("sonnet", None));
        assert_eq!(
            split_model_and_effort("gemini-4-hydrogen-low"),
            ("gemini-4-hydrogen-low", None)
        );

        let chinese = "这是一个很长的中文参数提示字符串用于验证截断不会产生非法切片";
        let truncated = truncate_hint(chinese, 10);
        assert_eq!(truncated, "这是一个很长的中文参…");
        assert_eq!(truncate_hint("short", 10), "short");
    }

    #[test]
    fn test_normalized_stream_event_serialization() {
        let evt = NormalizedStreamEvent::Init {
            session_id: "sess-1".into(),
            model: Some("gpt-5.4".into()),
        };
        let json = serde_json::to_value(&evt).unwrap();
        assert_eq!(json["kind"], "init");
        assert_eq!(json["session_id"], "sess-1");
        assert_eq!(json["model"], "gpt-5.4");
    }
}
