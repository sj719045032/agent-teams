//! Non-`agy` CLI provider runner for Master turns (`claude` / `codex`).

use super::acp::{PromptError, PromptOutcome};
use super::context_usage::extract_provider_line_usage;
use super::turn::drop_warm_master;
use super::workspace::build_master_recent_history_block;
use super::{
    friendly_master_tool_title, MasterStreamEvent, MasterTraceEvent, MasterTraceStep,
    ACP_PROMPT_IDLE_TIMEOUT, MASTER_STREAM_THROTTLE,
};
use crate::i18n;
use crate::logging;
use crate::models::{normalize_provider_id, Attachment};
use crate::orchestrator::Orchestrator;
use crate::worker::provider::{NormalizedStreamEvent, ProviderRunRequest};
use crate::worker::{is_broken_session_resume_error, kill_process_group};
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// Guards non-`agy` Master CLI invocations against stale `agy`-only model IDs
/// (e.g. `gemini-4-hydrogen-low`), preserving any explicit `@effort` suffix.
fn sanitize_cli_master_model(provider_id: &str, raw_model: &str) -> String {
    let pid = normalize_provider_id(provider_id);
    if pid == "agy" {
        return raw_model.trim().to_string();
    }
    let (base, effort) = crate::worker::provider::split_model_and_effort(raw_model);
    let lower = base.to_ascii_lowercase();
    let is_agy_only = lower.starts_with("gemini-4-")
        || lower.starts_with("gemini-helium")
        || lower.starts_with("gemini-pro-orchestrator");
    if is_agy_only {
        logging::warn(
            "master-cli",
            &format!(
                "检测到跨引擎模型 '{}' 与当前总控 CLI {} 不匹配，已自动回退为默认模型",
                base, pid
            ),
        );
        return effort.map(|e| format!("@{}", e)).unwrap_or_default();
    }
    raw_model.trim().to_string()
}

struct CleanupFilesGuard(Vec<PathBuf>);

impl Drop for CleanupFilesGuard {
    fn drop(&mut self) {
        for p in self.0.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
}

async fn run_provider_master_attempt(
    orch: &Orchestrator,
    provider: Arc<dyn crate::worker::provider::AgentCliProvider>,
    req: &ProviderRunRequest,
    stream_role: &str,
    locale: i18n::Locale,
) -> std::result::Result<PromptOutcome, PromptError> {
    let provider_id = provider.id().to_string();
    let spec = provider.build_worker_command(req).map_err(|err| PromptError {
        err: anyhow!("构造 {} 总控命令失败: {}", provider_id, err),
        saw_tool_call: false,
        cancelled: false,
    })?;
    let _cleanup_guard = CleanupFilesGuard(spec.cleanup_files);

    let mut cmd = Command::new(&spec.program);
    cmd.current_dir(&spec.workdir)
        .args(&spec.args)
        .envs(&spec.env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if spec.stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true);

    #[cfg(unix)]
    {
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().map_err(|err| PromptError {
        err: anyhow!("无法启动 {} 总控 ({}): {}", provider_id, spec.program, err),
        saw_tool_call: false,
        cancelled: false,
    })?;

    let child_pid = child.id().unwrap_or(0);
    if child_pid > 0 {
        orch.master_acp_pid.store(child_pid, Ordering::SeqCst);
    }

    if let Some(payload) = spec.stdin_payload {
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                let _ = stdin.write_all(payload.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }
    }

    let stdout = child.stdout.take().ok_or_else(|| PromptError {
        err: anyhow!("无法捕获 {} 总控输出", provider_id),
        saw_tool_call: false,
        cancelled: false,
    })?;

    let stderr = child.stderr.take();
    let stderr_provider = provider_id.clone();
    let stderr_handle = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(se) = stderr {
            let mut reader = BufReader::new(se).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                logging::warn(
                    "master-cli-stderr",
                    &format!("[{}] {}", stderr_provider, line),
                );
                if buf.len() < 4000 {
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
        }
        buf
    });

    let mut reader = BufReader::new(stdout).lines();
    let mut accumulated = String::new();
    let mut final_result: Option<String> = None;
    let mut pending_error: Option<String> = None;
    let mut trace_steps: Vec<MasterTraceStep> = Vec::new();
    let mut saw_tool_call = false;
    let mut observed_used_tokens: Option<i64> = None;
    let mut observed_context_window: Option<i64> = None;
    let mut last_stream_emit = Instant::now() - Duration::from_secs(10);

    let emit_live = !stream_role.is_empty();
    let clear_live_events = || {
        if !emit_live {
            return;
        }
        orch.emit_master_stream(MasterStreamEvent {
            active: false,
            role: stream_role.to_string(),
            text: String::new(),
        });
        orch.emit_master_trace(MasterTraceEvent {
            active: false,
            steps: vec![],
        });
    };

    loop {
        let next_line = tokio::time::timeout(ACP_PROMPT_IDLE_TIMEOUT, reader.next_line()).await;
        match next_line {
            Err(_) => {
                if child_pid > 0 {
                    kill_process_group(child_pid);
                }
                let _ = child.kill().await;
                orch.master_acp_pid.store(0, Ordering::SeqCst);
                clear_live_events();
                return Err(PromptError {
                    err: anyhow!("{} 总控响应超时（超过 180 秒无输出）", provider_id),
                    saw_tool_call,
                    cancelled: false,
                });
            }
            Ok(Err(e)) => {
                if child_pid > 0 {
                    kill_process_group(child_pid);
                }
                let _ = child.kill().await;
                orch.master_acp_pid.store(0, Ordering::SeqCst);
                clear_live_events();
                let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
                return Err(PromptError {
                    err: anyhow!("读取 {} 总控输出失败: {}", provider_id, e),
                    saw_tool_call,
                    cancelled,
                });
            }
            Ok(Ok(None)) => break,
            Ok(Ok(Some(line))) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                extract_provider_line_usage(
                    &provider_id,
                    trimmed,
                    &mut observed_used_tokens,
                    &mut observed_context_window,
                );
                let events = provider.parse_stream_line(trimmed);
                for evt in events {
                    match evt {
                        NormalizedStreamEvent::Init { session_id, .. } => {
                            if !session_id.trim().is_empty() {
                                let _ = orch
                                    .db
                                    .set_setting("master_conversation_id", session_id.trim());
                            }
                        }
                        NormalizedStreamEvent::Thinking { .. } => {
                            if emit_live && accumulated.is_empty() {
                                orch.emit_master_busy(
                                    true,
                                    &format!("{} 总控正在思考与调度...", provider_id),
                                );
                            }
                        }
                        NormalizedStreamEvent::TextDelta {
                            delta, is_final, ..
                        } => {
                            if delta.is_empty() {
                                continue;
                            }
                            if is_final {
                                accumulated = delta;
                            } else {
                                accumulated.push_str(&delta);
                            }
                            if emit_live && last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE {
                                last_stream_emit = Instant::now();
                                orch.emit_master_stream(MasterStreamEvent {
                                    active: true,
                                    role: stream_role.to_string(),
                                    text: crate::directives::strip_streaming_directive_tail(
                                        &accumulated,
                                    ),
                                });
                            }
                        }
                        NormalizedStreamEvent::ToolUse {
                            call_id,
                            tool_name,
                            state,
                            is_error,
                            ..
                        } => {
                            saw_tool_call = true;
                            let title = friendly_master_tool_title(&tool_name, locale);
                            let step_status = if is_error || state.eq_ignore_ascii_case("ERROR") {
                                "error"
                            } else if state.eq_ignore_ascii_case("DONE") {
                                "done"
                            } else {
                                "running"
                            };
                            let cid = call_id.unwrap_or_else(|| {
                                format!("cli-tool-{}", trace_steps.len() + 1)
                            });
                            if let Some(existing) =
                                trace_steps.iter_mut().find(|s| s.id == cid)
                            {
                                existing.status = step_status.to_string();
                            } else {
                                trace_steps.push(MasterTraceStep {
                                    id: cid,
                                    title: title.clone(),
                                    status: step_status.to_string(),
                                });
                            }
                            if emit_live {
                                if step_status == "running" {
                                    orch.emit_master_busy(true, &format!("{}...", title));
                                }
                                orch.emit_master_trace(MasterTraceEvent {
                                    active: true,
                                    steps: trace_steps.clone(),
                                });
                            }
                        }
                        NormalizedStreamEvent::Result {
                            response,
                            session_id,
                            ..
                        } => {
                            if let Some(sid) = session_id {
                                if !sid.trim().is_empty() {
                                    let _ = orch
                                        .db
                                        .set_setting("master_conversation_id", sid.trim());
                                }
                            }
                            if !response.trim().is_empty() {
                                final_result = Some(response);
                            }
                        }
                        NormalizedStreamEvent::Error { message } => {
                            pending_error = Some(message);
                        }
                        NormalizedStreamEvent::Step {
                            step_type,
                            summary_text,
                            ..
                        } => {
                            if step_type == "api_retry" && !summary_text.trim().is_empty() {
                                orch.emit_master_busy(true, &summary_text);
                            }
                        }
                    }
                }
            }
        }
    }

    let status = child.wait().await;
    orch.master_acp_pid.store(0, Ordering::SeqCst);
    let stderr_text = stderr_handle.await.unwrap_or_default();
    let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);

    if cancelled {
        clear_live_events();
        return Err(PromptError {
            err: anyhow!("已手动取消本轮请求"),
            saw_tool_call,
            cancelled: true,
        });
    }

    let best_text = final_result
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(accumulated);

    if !best_text.trim().is_empty() {
        if emit_live {
            orch.emit_master_stream(MasterStreamEvent {
                active: true,
                role: stream_role.to_string(),
                text: crate::directives::strip_streaming_directive_tail(&best_text),
            });
        }
        return Ok(PromptOutcome {
            text: best_text,
            used_tokens: observed_used_tokens,
            context_window: observed_context_window,
        });
    }

    clear_live_events();
    let exit_ok = status.as_ref().map(|s| s.success()).unwrap_or(false);
    if let Some(err_msg) = pending_error {
        return Err(PromptError {
            err: anyhow!("{} 总控报错: {}", provider_id, err_msg),
            saw_tool_call,
            cancelled: false,
        });
    }
    if !exit_ok {
        let detail = stderr_text.trim();
        let err = if detail.is_empty() {
            anyhow!("{} 总控异常退出", provider_id)
        } else {
            anyhow!("{} 总控异常退出: {}", provider_id, detail)
        };
        return Err(PromptError {
            err,
            saw_tool_call,
            cancelled: false,
        });
    }

    Ok(PromptOutcome {
        text: "已处理完成。".to_string(),
        used_tokens: observed_used_tokens,
        context_window: observed_context_window,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_provider_master_turn(
    orch: &Orchestrator,
    settings: &crate::models::AppSettings,
    master_provider_id: &str,
    mcp_url: &str,
    ws: &Path,
    full_prompt: &str,
    att_list: &[Attachment],
    stream_role: &str,
    has_compacted_summary: bool,
) -> Result<PromptOutcome> {
    // Ensure any lingering agy ACP process is stopped when Master uses another CLI
    drop_warm_master(orch).await;

    let custom_paths = orch.effective_provider_paths(settings);
    let provider = orch
        .provider_registry
        .resolve_provider(Some(master_provider_id), &custom_paths)
        .ok_or_else(|| anyhow!("找不到已注册的总控 CLI Provider: {}", master_provider_id))?;

    let loc = i18n::normalize_locale(&settings.language);
    let bin_override = custom_paths
        .get(provider.id())
        .cloned()
        .filter(|s| !s.trim().is_empty());
    let attachment_paths: Vec<String> = att_list
        .iter()
        .map(|a| a.storage_path.clone())
        .collect();

    let saved_session_id = settings
        .master_conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // When starting a brand-new CLI session (e.g. right after switching Master CLI),
    // prepend compact recent Master chat history unless we already have a freshly compacted summary.
    let initial_prompt = if saved_session_id.is_none() && !has_compacted_summary {
        format!("{}{}", build_master_recent_history_block(orch), full_prompt)
    } else {
        full_prompt.to_string()
    };

    let sanitized_master_model =
        sanitize_cli_master_model(master_provider_id, &settings.master_model);

    let mut req = ProviderRunRequest {
        task_id: "master".to_string(),
        run_id: 0,
        workdir: ws.to_string_lossy().to_string(),
        prompt: initial_prompt,
        mode: "turbo".to_string(),
        model: sanitized_master_model,
        session_id: saved_session_id.clone(),
        fresh_retry_prompt: None,
        skip_permissions: true,
        attachment_paths,
        mcp_url: Some(mcp_url.to_string()),
        extra_dirs: vec![],
        binary_override: bin_override,
    };

    if !stream_role.is_empty() {
        orch.emit_master_busy(
            true,
            &format!("{} 总控大管家正在调度...", master_provider_id),
        );
    }

    match run_provider_master_attempt(orch, Arc::clone(&provider), &req, stream_role, loc).await {
        Ok(outcome) => Ok(outcome),
        Err(pe) if pe.cancelled || orch.master_cancel_requested.load(Ordering::SeqCst) => {
            let msg = if pe.saw_tool_call {
                match loc {
                    i18n::Locale::EnUs => "Cancelled this Master turn (some tool calls may have started before cancellation — check the task board).".to_string(),
                    i18n::Locale::ZhCn => "已手动取消本轮请求（取消前可能已触发部分工具调用，请留意任务看板）。".to_string(),
                }
            } else {
                match loc {
                    i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                    i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                }
            };
            Ok(PromptOutcome {
                text: msg,
                used_tokens: None,
                context_window: None,
            })
        }
        Err(pe)
            if saved_session_id.is_some()
                && !pe.saw_tool_call
                && is_broken_session_resume_error(&pe.err.to_string()) =>
        {
            logging::warn(
                "master",
                &format!(
                    "[{}] 总控历史会话续跑失败，自动新建会话重试: {}",
                    master_provider_id, pe.err
                ),
            );
            let _ = orch.db.set_setting("master_conversation_id", "");
            req.session_id = None;
            req.prompt = format!("{}{}", build_master_recent_history_block(orch), full_prompt);
            match run_provider_master_attempt(orch, provider, &req, stream_role, loc).await {
                Ok(outcome) => Ok(outcome),
                Err(retry_err) if retry_err.cancelled => Ok(PromptOutcome {
                    text: match loc {
                        i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                        i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                    },
                    used_tokens: None,
                    context_window: None,
                }),
                Err(retry_err) => Err(retry_err.err),
            }
        }
        Err(pe) => Err(pe.err),
    }
}
