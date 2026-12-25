#![allow(dead_code)]
//! Antigravity (`agy`) CLI provider adapter.
//!
//! Preserves 100% behavioral parity with `crate::worker::agy` for command
//! construction, 4-tier permission mapping, model listing, and NDJSON
//! `stream-json` event normalization.

use crate::attachments;
use crate::models::ModelInfo;
use crate::worker::enriched_path_env;
use crate::worker::provider::{
    append_image_attachment_instructions, default_provider_env, localize_tool_label,
    normalize_worker_mode, select_program_binary, split_model_and_effort, truncate_hint,
    AgentCliKind, AgentCliProvider, AgentProviderCapabilities, NormalizedStreamEvent,
    PermissionModeMapping, ProviderCommandSpec, ProviderRunRequest,
};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::HashSet;
use std::process::Command;

#[derive(Debug, Default, Clone)]
pub struct AgyProvider;

impl AgyProvider {
    pub fn new() -> Self {
        Self
    }

    /// Parses the stdout of `agy models` into `ModelInfo` entries (stripping `\r` spinner frames).
    pub fn parse_models_output(raw: &str) -> Vec<ModelInfo> {
        let mut parsed = Vec::new();
        for line in raw.lines() {
            let seg = line.rsplit('\r').next().unwrap_or(line).trim();
            if seg.is_empty()
                || seg.starts_with("Fetching")
                || seg.starts_with("Available")
                || seg.contains("Fetching available models")
            {
                continue;
            }
            let mut parts = seg.splitn(2, char::is_whitespace);
            if let (Some(id), Some(rest)) = (parts.next(), parts.next()) {
                let id = id.trim();
                let label = rest.trim();
                if !id.is_empty()
                    && !label.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
                {
                    parsed.push(ModelInfo {
                        id: id.to_string(),
                        label: label.to_string(),
                    });
                }
            }
        }
        parsed
    }

    /// Default fallback model list matching `Orchestrator::list_available_models`.
    pub fn fallback_models() -> Vec<ModelInfo> {
        vec![
            ModelInfo {
                id: "gemini-4-hydrogen-low".into(),
                label: "Gemini Hydrogen (Low)".into(),
            },
            ModelInfo {
                id: "gemini-4-hydrogen-medium".into(),
                label: "Gemini Hydrogen (Medium)".into(),
            },
            ModelInfo {
                id: "gemini-helium-low".into(),
                label: "Gemini Helium (Low)".into(),
            },
            ModelInfo {
                id: "gemini-4-carbon-low".into(),
                label: "Gemini Carbon (Low)".into(),
            },
            ModelInfo {
                id: "gemini-4-carbon-high".into(),
                label: "Gemini Carbon (High)".into(),
            },
            ModelInfo {
                id: "gemini-4-neon-high".into(),
                label: "Gemini Neon (High)".into(),
            },
            ModelInfo {
                id: "claude-sonnet-5-5-low".into(),
                label: "Claude Sonnet 5.5 (Low)".into(),
            },
            ModelInfo {
                id: "claude-sonnet-5-5-high".into(),
                label: "Claude Sonnet 5.5 (High)".into(),
            },
            ModelInfo {
                id: "claude-opus-5-5-high".into(),
                label: "Claude Opus 5.5 (High)".into(),
            },
        ]
    }
}

fn format_agy_tool_summary(step_obj: &Value) -> (String, String, String, String, bool) {
    let tool_name = step_obj
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let state = step_obj
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let is_error = state.eq_ignore_ascii_case("ERROR");

    let param_hint = step_obj
        .get("tool_info")
        .and_then(|ti| ti.get("parameters"))
        .and_then(|p| {
            p.get("Path")
                .or_else(|| p.get("AbsolutePath"))
                .or_else(|| p.get("CommandLine"))
                .or_else(|| p.get("Query"))
                .or_else(|| p.get("TargetFile"))
                .and_then(|v| v.as_str())
        })
        .map(|s| truncate_hint(s, 64))
        .unwrap_or_default();

    let label = localize_tool_label(&tool_name);
    let summary = if param_hint.is_empty() {
        format!("{} ({})", label, state.to_lowercase())
    } else if is_error {
        format!("⚠ {} 失败: {}", label, param_hint)
    } else {
        format!("{}: {}", label, param_hint)
    };
    let raw = format!("[tool:{} {}] {}", tool_name, state, param_hint);
    (tool_name, state, summary, raw, is_error)
}

impl AgentCliProvider for AgyProvider {
    fn kind(&self) -> AgentCliKind {
        AgentCliKind::Agy
    }

    fn id(&self) -> &str {
        "agy"
    }

    fn display_name(&self) -> &str {
        "Antigravity (agy)"
    }

    fn capabilities(&self) -> AgentProviderCapabilities {
        AgentProviderCapabilities {
            supports_mcp: true,
            supports_session_resume: true,
            supports_images: true,
            supports_model_list: true,
            supports_permission_modes: true,
            supports_acp: true,
        }
    }

    fn default_binary_candidates(&self) -> Vec<String> {
        let mut candidates = Vec::new();
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local/bin/agy").to_string_lossy().to_string());
        }
        candidates.push("/opt/homebrew/bin/agy".to_string());
        candidates.push("/usr/local/bin/agy".to_string());
        candidates.push("agy".to_string());
        candidates
    }

    fn list_models(&self, binary_path: Option<&str>) -> Vec<ModelInfo> {
        let bin = select_program_binary(binary_path, &self.default_binary_candidates(), "agy");
        if let Ok(out) = Command::new(&bin)
            .arg("models")
            .env("PATH", enriched_path_env())
            .output()
        {
            if out.status.success() {
                let parsed = Self::parse_models_output(&String::from_utf8_lossy(&out.stdout));
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        Self::fallback_models()
    }

    fn map_permission_mode(&self, mode: &str, skip_permissions: bool) -> PermissionModeMapping {
        let normalized = normalize_worker_mode(mode);
        let (cli_mode, auto_skip, desc) = match normalized {
            "turbo" => (
                "auto",
                true,
                "Full autonomous mode (--mode auto --dangerously-skip-permissions)",
            ),
            "accept-edits" => (
                "accept-edits",
                false,
                "Auto-accept file edits (--mode accept-edits)",
            ),
            "plan" => ("plan", false, "Read-only planning mode (--mode plan)"),
            _ => ("auto", false, "Standard autonomous mode (--mode auto)"),
        };

        let mut cli_args = vec!["--mode".to_string(), cli_mode.to_string()];
        if skip_permissions || auto_skip {
            cli_args.push("--dangerously-skip-permissions".to_string());
        }

        PermissionModeMapping {
            normalized_mode: normalized.to_string(),
            cli_args,
            auto_skip_permissions: skip_permissions || auto_skip,
            description: desc.to_string(),
        }
    }

    fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
        if req.workdir.trim().is_empty() {
            return Err(anyhow!("agy worker workdir cannot be empty"));
        }

        let program = select_program_binary(
            req.binary_override.as_deref(),
            &self.default_binary_candidates(),
            "agy",
        );

        let effective_prompt =
            append_image_attachment_instructions(&req.prompt, &req.attachment_paths, "read_file");

        let perm = self.map_permission_mode(&req.mode, req.skip_permissions);

        let mut args = vec![
            "-p".to_string(),
            effective_prompt,
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--disable-slash-commands".to_string(),
        ];
        args.extend(perm.cli_args);

        let mut added_dirs: HashSet<String> = HashSet::new();
        if !req.attachment_paths.is_empty() {
            let att_dir = attachments::attachments_dir().to_string_lossy().to_string();
            if added_dirs.insert(att_dir.clone()) {
                args.push("--add-dir".to_string());
                args.push(att_dir);
            }
        }
        for dir in &req.extra_dirs {
            let trimmed = dir.trim();
            if !trimmed.is_empty() && added_dirs.insert(trimmed.to_string()) {
                args.push("--add-dir".to_string());
                args.push(trimmed.to_string());
            }
        }

        let (base_model, effort) = split_model_and_effort(&req.model);
        if !base_model.is_empty() {
            args.push("--model".to_string());
            args.push(base_model.to_string());
        }
        if let Some(eff) = effort {
            args.push("--effort".to_string());
            args.push(eff.to_string());
        }

        if let Some(ref cid) = req.session_id {
            let trimmed = cid.trim();
            if !trimmed.is_empty() {
                args.push("--conversation".to_string());
                args.push(trimmed.to_string());
            }
        }

        Ok(ProviderCommandSpec {
            program,
            args,
            env: default_provider_env(),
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

        let evt_kind = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
        match evt_kind {
            "init" => {
                let Some(cid) = val.get("conversation_id").and_then(|v| v.as_str()) else {
                    return vec![];
                };
                let resolved_model = val
                    .get("init")
                    .and_then(|i| i.get("model"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                vec![NormalizedStreamEvent::Init {
                    session_id: cid.to_string(),
                    model: resolved_model,
                }]
            }
            "step_update" => {
                let Some(su) = val.get("step_update") else {
                    return vec![];
                };
                let step_index = su.get("step_index").and_then(|v| v.as_i64());
                let step_type = su
                    .get("step_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("step");
                let state = su.get("state").and_then(|v| v.as_str()).unwrap_or("");
                let total_tokens = su
                    .get("usage")
                    .and_then(|u| u.get("total_tokens"))
                    .and_then(|v| v.as_i64());

                match step_type {
                    "tool" => {
                        let (tool_name, tool_state, summary, raw, is_error) =
                            format_agy_tool_summary(su);
                        let call_id = su
                            .get("tool_call_id")
                            .or_else(|| su.get("id"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        vec![NormalizedStreamEvent::ToolUse {
                            step_index,
                            call_id,
                            tool_name,
                            state: tool_state,
                            summary_text: summary,
                            raw_content: raw,
                            is_error,
                            total_tokens,
                        }]
                    }
                    "agent_response" => {
                        let delta = su
                            .get("text_delta")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let is_final = state.eq_ignore_ascii_case("DONE");
                        if delta.is_empty() && !is_final {
                            return vec![];
                        }
                        vec![NormalizedStreamEvent::TextDelta {
                            step_index,
                            delta,
                            is_final,
                        }]
                    }
                    "thinking" => {
                        let text = su
                            .get("text_delta")
                            .or_else(|| su.get("text"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        vec![NormalizedStreamEvent::Thinking { text }]
                    }
                    _ => vec![],
                }
            }
            "result" => {
                let Some(res) = val.get("result") else {
                    return vec![];
                };
                let status = res
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("SUCCESS");
                if !status.eq_ignore_ascii_case("SUCCESS") {
                    let err_msg = res
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("任务执行返回非成功状态")
                        .to_string();
                    return vec![NormalizedStreamEvent::Error { message: err_msg }];
                }

                let response = res
                    .get("response")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let total_tokens = res
                    .get("usage")
                    .and_then(|u| u.get("total_tokens"))
                    .and_then(|v| v.as_i64());
                let denied_actions: Vec<String> = res
                    .get("denied_actions")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|item| {
                                item.get("tool_name")
                                    .or_else(|| item.get("action"))
                                    .or_else(|| item.get("reason"))
                                    .and_then(|x| x.as_str())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| item.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let session_id = val
                    .get("conversation_id")
                    .or_else(|| res.get("conversation_id"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());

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
                    .and_then(|v| v.as_str())
                    .or_else(|| val.get("message").and_then(|v| v.as_str()))
                    .unwrap_or("agy 执行错误")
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
            task_id: "task-1".into(),
            run_id: 7,
            workdir: "/tmp/demo-repo".into(),
            prompt: "修复构建错误".into(),
            mode: "turbo".into(),
            model: "gemini-4-hydrogen-low".into(),
            session_id: None,
            fresh_retry_prompt: None,
            skip_permissions: false,
            attachment_paths: vec![],
            mcp_url: None,
            extra_dirs: vec![],
            binary_override: Some("/usr/local/bin/agy".into()),
        }
    }

    #[test]
    fn test_agy_permission_mode_mapping() {
        let provider = AgyProvider::new();

        let turbo = provider.map_permission_mode("turbo", false);
        assert_eq!(turbo.normalized_mode, "turbo");
        assert!(turbo.auto_skip_permissions);
        assert_eq!(
            turbo.cli_args,
            vec!["--mode", "auto", "--dangerously-skip-permissions"]
        );

        let auto = provider.map_permission_mode("auto", false);
        assert_eq!(auto.normalized_mode, "auto");
        assert!(!auto.auto_skip_permissions);
        assert_eq!(auto.cli_args, vec!["--mode", "auto"]);

        let accept_edits = provider.map_permission_mode("accept-edits", false);
        assert_eq!(accept_edits.normalized_mode, "accept-edits");
        assert!(!accept_edits.auto_skip_permissions);
        assert_eq!(accept_edits.cli_args, vec!["--mode", "accept-edits"]);

        let plan = provider.map_permission_mode("plan", false);
        assert_eq!(plan.normalized_mode, "plan");
        assert!(!plan.auto_skip_permissions);
        assert_eq!(plan.cli_args, vec!["--mode", "plan"]);

        // Explicit skip_permissions upgrades non-turbo modes too
        let plan_skip = provider.map_permission_mode("plan", true);
        assert!(plan_skip.auto_skip_permissions);
        assert_eq!(
            plan_skip.cli_args,
            vec!["--mode", "plan", "--dangerously-skip-permissions"]
        );
    }

    #[test]
    fn test_agy_build_worker_command_fresh_and_resume() {
        let provider = AgyProvider::new();

        let mut req = sample_req();
        req.session_id = Some("conv-abc-123".into());
        req.attachment_paths = vec!["/tmp/att/screen.png".into()];
        let spec = provider.build_worker_command(&req).unwrap();

        assert_eq!(spec.program, "/usr/local/bin/agy");
        assert_eq!(spec.workdir, "/tmp/demo-repo");
        assert!(spec.args.contains(&"-p".to_string()));
        assert!(spec
            .args
            .iter()
            .any(|a| a.contains("修复构建错误") && a.contains("/tmp/att/screen.png")));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"]));
        assert!(spec.args.contains(&"--disable-slash-commands".to_string()));
        assert!(spec.args.windows(2).any(|w| w == ["--mode", "auto"]));
        assert!(spec
            .args
            .contains(&"--dangerously-skip-permissions".to_string()));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--model", "gemini-4-hydrogen-low"]));
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--conversation", "conv-abc-123"]));
        assert!(spec.args.contains(&"--add-dir".to_string()));
        assert!(spec.env.contains_key("PATH"));

        // Default model with explicit effort (`@high`) passes `--effort high` without `--model`
        let mut effort_only = sample_req();
        effort_only.model = "@high".into();
        let effort_spec = provider.build_worker_command(&effort_only).unwrap();
        assert!(!effort_spec.args.contains(&"--model".to_string()));
        assert!(effort_spec
            .args
            .windows(2)
            .any(|w| w == ["--effort", "high"]));

        // Standalone model with explicit effort passes both `--model` and `--effort`
        let mut standalone = sample_req();
        standalone.model = "gemini-pro-orchestrator@xhigh".into();
        let standalone_spec = provider.build_worker_command(&standalone).unwrap();
        assert!(standalone_spec
            .args
            .windows(2)
            .any(|w| w == ["--model", "gemini-pro-orchestrator"]));
        assert!(standalone_spec
            .args
            .windows(2)
            .any(|w| w == ["--effort", "xhigh"]));
    }

    #[test]
    fn test_agy_parse_models_output() {
        let raw = "\rFetching available models...\rAvailable models:\n  gemini-4-hydrogen-low   Gemini Hydrogen (Low)\n  claude-opus-5-5-high    Claude Opus 5.5 (High)\n";
        let models = AgyProvider::parse_models_output(raw);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gemini-4-hydrogen-low");
        assert_eq!(models[0].label, "Gemini Hydrogen (Low)");
        assert_eq!(models[1].id, "claude-opus-5-5-high");
    }

    #[test]
    fn test_agy_parse_stream_lines() {
        let provider = AgyProvider::new();

        let init = provider.parse_stream_line(
            r#"{"event":"init","conversation_id":"conv-99","init":{"model":"gemini-4-carbon-high"}}"#,
        );
        assert_eq!(
            init,
            vec![NormalizedStreamEvent::Init {
                session_id: "conv-99".into(),
                model: Some("gemini-4-carbon-high".into()),
            }]
        );

        let text = provider.parse_stream_line(
            r#"{"event":"step_update","step_update":{"step_index":2,"step_type":"agent_response","state":"ACTIVE","text_delta":"你好世界"}}"#,
        );
        assert_eq!(
            text,
            vec![NormalizedStreamEvent::TextDelta {
                step_index: Some(2),
                delta: "你好世界".into(),
                is_final: false,
            }]
        );

        let tool = provider.parse_stream_line(
            r#"{"event":"step_update","step_update":{"step_index":3,"step_type":"tool","state":"ACTIVE","tool_name":"run_command","tool_info":{"parameters":{"CommandLine":"cargo test"}},"usage":{"total_tokens":420}}}"#,
        );
        assert_eq!(
            tool,
            vec![NormalizedStreamEvent::ToolUse {
                step_index: Some(3),
                call_id: None,
                tool_name: "run_command".into(),
                state: "ACTIVE".into(),
                summary_text: "执行命令: cargo test".into(),
                raw_content: "[tool:run_command ACTIVE] cargo test".into(),
                is_error: false,
                total_tokens: Some(420),
            }]
        );

        let res = provider.parse_stream_line(
            r#"{"event":"result","conversation_id":"conv-99","result":{"status":"SUCCESS","response":"全部完成","usage":{"total_tokens":1200},"denied_actions":[{"tool_name":"run_command"}]}}"#,
        );
        assert_eq!(
            res,
            vec![NormalizedStreamEvent::Result {
                response: "全部完成".into(),
                total_tokens: Some(1200),
                denied_actions: vec!["run_command".into()],
                session_id: Some("conv-99".into()),
            }]
        );

        let err = provider.parse_stream_line(
            r#"{"event":"result","result":{"status":"FAILED","error":"quota exceeded"}}"#,
        );
        assert_eq!(
            err,
            vec![NormalizedStreamEvent::Error {
                message: "quota exceeded".into(),
            }]
        );

        assert!(provider.parse_stream_line("not json at all").is_empty());
    }

    #[test]
    fn test_agy_edge_cases_and_error_tool_step() {
        let provider = AgyProvider::new();

        let mut bad_req = sample_req();
        bad_req.workdir = "   ".into();
        assert!(provider.build_worker_command(&bad_req).is_err());

        let tool_err = provider.parse_stream_line(
            r#"{"event":"step_update","step_update":{"step_index":4,"step_type":"tool","state":"ERROR","tool_name":"edit_file","tool_info":{"parameters":{"Path":"src/main.rs"}}}}"#,
        );
        assert_eq!(
            tool_err,
            vec![NormalizedStreamEvent::ToolUse {
                step_index: Some(4),
                call_id: None,
                tool_name: "edit_file".into(),
                state: "ERROR".into(),
                summary_text: "⚠ 修改代码 失败: src/main.rs".into(),
                raw_content: "[tool:edit_file ERROR] src/main.rs".into(),
                is_error: true,
                total_tokens: None,
            }]
        );

        let thinking = provider.parse_stream_line(
            r#"{"event":"step_update","step_update":{"step_index":5,"step_type":"thinking","state":"ACTIVE","text_delta":"分析依赖"}}"#,
        );
        assert_eq!(
            thinking,
            vec![NormalizedStreamEvent::Thinking {
                text: Some("分析依赖".into()),
            }]
        );

        let done_delta = provider.parse_stream_line(
            r#"{"event":"step_update","step_update":{"step_index":6,"step_type":"agent_response","state":"DONE"}}"#,
        );
        assert_eq!(
            done_delta,
            vec![NormalizedStreamEvent::TextDelta {
                step_index: Some(6),
                delta: "".into(),
                is_final: true,
            }]
        );

        let fallback = AgyProvider::fallback_models();
        assert!(fallback.iter().any(|m| m.id == "gemini-4-hydrogen-low"));
    }
}
