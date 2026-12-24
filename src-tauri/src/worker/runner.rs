//! Generic streaming worker runner for any `AgentCliProvider` (`codex`, `claude`, `agy`, or custom CLIs).
//!
//! Spawns the CLI process from `provider.build_worker_command(&req)`, feeds stdout lines through
//! `provider.parse_stream_line(&line)`, translates `NormalizedStreamEvent` into `WorkerEvent`,
//! and supports graceful process-group cancellation via `cancel_rx`.

use crate::logging;
use crate::worker::provider::{
    AgentCliProvider, NormalizedStreamEvent, ProviderRunRequest,
};
use crate::worker::{kill_process_group, WorkerEvent, WorkerPool};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

/// Detects CLI errors indicating that a persisted session/rollout cannot be resumed
/// (e.g. Codex empty rollout `.jsonl` after an interrupted first run, or deleted Claude session).
pub(crate) fn is_broken_session_resume_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("thread/resume")
        || (lower.contains("rollout") && lower.contains("is empty"))
        || lower.contains("failed to read session metadata")
        || lower.contains("session not found")
        || lower.contains("no conversation found")
        || lower.contains("conversation not found")
        || lower.contains("invalid session")
        || lower.contains("cannot resume")
}

enum AttemptOutcome {
    Finished,
    RetryFreshSession(String),
}

pub async fn run_provider_worker(
    provider: Arc<dyn AgentCliProvider>,
    mut req: ProviderRunRequest,
    task_id: String,
    run_id: u64,
    workers: Arc<WorkerPool>,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let allow_fresh_fallback = req
        .session_id
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    match run_provider_attempt(
        Arc::clone(&provider),
        &req,
        &task_id,
        run_id,
        Arc::clone(&workers),
        &event_tx,
        &mut cancel_rx,
        allow_fresh_fallback,
    )
    .await
    {
        AttemptOutcome::Finished => return,
        AttemptOutcome::RetryFreshSession(reason) => {
            logging::warn(
                "worker",
                &format!(
                    "[{}:{}] 历史 CLI 会话续跑失败，自动新建会话重试: {}",
                    provider.id(),
                    task_id,
                    reason.lines().next().unwrap_or(&reason)
                ),
            );
            let _ = event_tx.send(WorkerEvent::Step {
                task_id: task_id.clone(),
                run_id,
                step_index: None,
                step_type: "warning".to_string(),
                summary_text: "历史 CLI 会话已失效，正在自动新建会话重试...".to_string(),
                raw_content: reason,
                total_tokens: None,
            });
            req.session_id = None;
            if let Some(fresh_prompt) = req.fresh_retry_prompt.take() {
                if !fresh_prompt.trim().is_empty() {
                    req.prompt = fresh_prompt;
                }
            }
            let _ = run_provider_attempt(
                provider,
                &req,
                &task_id,
                run_id,
                workers,
                &event_tx,
                &mut cancel_rx,
                false,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_provider_attempt(
    provider: Arc<dyn AgentCliProvider>,
    req: &ProviderRunRequest,
    task_id: &str,
    run_id: u64,
    workers: Arc<WorkerPool>,
    event_tx: &mpsc::UnboundedSender<WorkerEvent>,
    cancel_rx: &mut oneshot::Receiver<()>,
    allow_fresh_fallback: bool,
) -> AttemptOutcome {
    let task_id = task_id.to_string();
    let provider_id = provider.id().to_string();
    let perm_mapping = provider.map_permission_mode(&req.mode, req.skip_permissions);
    let auto_skip_perms = req.skip_permissions || perm_mapping.auto_skip_permissions;

    let spec = match provider.build_worker_command(req) {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("构造 {} 命令失败: {}", provider_id, e);
            logging::error("worker", &msg);
            let _ = event_tx.send(WorkerEvent::Error {
                task_id,
                run_id,
                message: msg,
            });
            return AttemptOutcome::Finished;
        }
    };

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

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("无法启动 {} ({}): {}", provider_id, spec.program, e);
            logging::error("worker", &msg);
            let _ = event_tx.send(WorkerEvent::Error {
                task_id,
                run_id,
                message: msg,
            });
            return AttemptOutcome::Finished;
        }
    };

    let child_pid = child.id().unwrap_or(0);
    if child_pid > 0 {
        workers.set_pid(&task_id, run_id, child_pid);
    }

    if let Some(payload) = spec.stdin_payload {
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                let _ = stdin.write_all(payload.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }
    }

    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            let _ = event_tx.send(WorkerEvent::Error {
                task_id,
                run_id,
                message: format!("无法捕获 {} 标准输出", provider_id),
            });
            return AttemptOutcome::Finished;
        }
    };

    let task_id_for_stderr = task_id.clone();
    let provider_for_stderr = provider_id.clone();
    let stderr = child.stderr.take();
    let stderr_handle = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(se) = stderr {
            let mut reader = BufReader::new(se).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                logging::warn(
                    "worker-stderr",
                    &format!("[{}:{}] {}", provider_for_stderr, task_id_for_stderr, line),
                );
                if buf.len() < 8000 {
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
        }
        buf
    });

    let mut reader = BufReader::new(stdout).lines();
    let mut saw_terminal = false;
    let mut pending_error: Option<String> = None;
    let mut emitted_init = false;
    let mut accumulated_response = String::new();
    let mut response_buffers: HashMap<i64, String> = HashMap::new();
    let mut seen_active_tools: HashSet<String> = HashSet::new();
    let mut last_preview_emit = Instant::now() - Duration::from_secs(10);
    let mut last_stream_emit = Instant::now() - Duration::from_secs(10);
    let mut failed_tools: Vec<String> = Vec::new();
    let mut last_tokens: Option<i64> = None;

    loop {
        tokio::select! {
            _ = &mut *cancel_rx => {
                kill_process_group(child_pid);
                let _ = child.kill().await;
                let _ = event_tx.send(WorkerEvent::Stopped {
                    task_id: task_id.clone(),
                    run_id,
                });
                return AttemptOutcome::Finished;
            }
            line_res = reader.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let events = provider.parse_stream_line(trimmed);
                        if events.is_empty() {
                            if !trimmed.starts_with('{') {
                                logging::warn(
                                    "worker-stdout",
                                    &format!(
                                        "[{}:{}] non-json: {}",
                                        provider_id,
                                        task_id,
                                        trimmed.chars().take(240).collect::<String>()
                                    ),
                                );
                            }
                            continue;
                        }

                        for evt in events {
                            match evt {
                                NormalizedStreamEvent::Init { session_id, model } => {
                                    if !session_id.trim().is_empty() {
                                        emitted_init = true;
                                        let _ = event_tx.send(WorkerEvent::Init {
                                            task_id: task_id.clone(),
                                            run_id,
                                            conversation_id: session_id,
                                            model,
                                        });
                                    }
                                }
                                NormalizedStreamEvent::TextDelta {
                                    step_index,
                                    delta,
                                    is_final,
                                } => {
                                    let idx = step_index.unwrap_or(0);
                                    if !delta.is_empty() {
                                        let buf = response_buffers.entry(idx).or_default();
                                        // Avoid duplicating when a provider sends full text on is_final after incremental deltas
                                        if is_final && !buf.is_empty() && delta.starts_with(buf.as_str()) {
                                            let suffix = &delta[buf.len()..];
                                            if !suffix.is_empty() {
                                                accumulated_response.push_str(suffix);
                                            }
                                            *buf = delta;
                                        } else {
                                            buf.push_str(&delta);
                                            accumulated_response.push_str(&delta);
                                        }
                                    }

                                    if is_final {
                                        let full_step = response_buffers.remove(&idx).unwrap_or_default();
                                        let _ = event_tx.send(WorkerEvent::Stream {
                                            task_id: task_id.clone(),
                                            run_id,
                                            active: false,
                                            text: String::new(),
                                        });
                                        let clean = full_step.trim();
                                        if !clean.is_empty() {
                                            let preview: String = clean.chars().take(72).collect();
                                            let _ = event_tx.send(WorkerEvent::Step {
                                                task_id: task_id.clone(),
                                                run_id,
                                                step_index,
                                                step_type: "agent_response".to_string(),
                                                summary_text: preview,
                                                raw_content: clean.to_string(),
                                                total_tokens: last_tokens,
                                            });
                                        }
                                    } else {
                                        if last_stream_emit.elapsed() >= Duration::from_millis(120) {
                                            last_stream_emit = Instant::now();
                                            let buf = response_buffers.get(&idx).cloned().unwrap_or_default();
                                            if !buf.trim().is_empty() {
                                                let _ = event_tx.send(WorkerEvent::Stream {
                                                    task_id: task_id.clone(),
                                                    run_id,
                                                    active: true,
                                                    text: buf,
                                                });
                                            }
                                        }
                                        if last_preview_emit.elapsed() >= Duration::from_millis(550) {
                                            last_preview_emit = Instant::now();
                                            let buf = response_buffers.get(&idx).map(|s| s.as_str()).unwrap_or("");
                                            let tail: String = buf
                                                .trim()
                                                .chars()
                                                .rev()
                                                .take(68)
                                                .collect::<String>()
                                                .chars()
                                                .rev()
                                                .collect();
                                            let preview = if tail.is_empty() {
                                                "正在生成回复...".to_string()
                                            } else {
                                                format!("回复中: {}", tail.replace('\n', " "))
                                            };
                                            let _ = event_tx.send(WorkerEvent::Preview {
                                                task_id: task_id.clone(),
                                                run_id,
                                                summary_text: preview,
                                                total_tokens: last_tokens,
                                            });
                                        }
                                    }
                                }
                                NormalizedStreamEvent::Thinking { text } => {
                                    if last_preview_emit.elapsed() >= Duration::from_millis(700) {
                                        last_preview_emit = Instant::now();
                                        let preview = text
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .map(|s| {
                                                let short: String = s.chars().take(56).collect();
                                                format!("思考: {}", short.replace('\n', " "))
                                            })
                                            .unwrap_or_else(|| "思考分析中...".to_string());
                                        let _ = event_tx.send(WorkerEvent::Preview {
                                            task_id: task_id.clone(),
                                            run_id,
                                            summary_text: preview,
                                            total_tokens: last_tokens,
                                        });
                                    }
                                }
                                NormalizedStreamEvent::ToolUse {
                                    step_index,
                                    call_id,
                                    state,
                                    summary_text,
                                    raw_content,
                                    is_error,
                                    total_tokens,
                                    ..
                                } => {
                                    if total_tokens.is_some() {
                                        last_tokens = total_tokens;
                                    }
                                    if is_error {
                                        failed_tools.push(summary_text.clone());
                                    }
                                    let is_active = state.eq_ignore_ascii_case("ACTIVE");
                                    let should_emit = if is_active {
                                        if let Some(ref cid) = call_id {
                                            seen_active_tools.insert(cid.clone());
                                        }
                                        true
                                    } else if is_error {
                                        true
                                    } else if let Some(ref cid) = call_id {
                                        !seen_active_tools.contains(cid)
                                    } else {
                                        false
                                    };

                                    if should_emit {
                                        let _ = event_tx.send(WorkerEvent::Step {
                                            task_id: task_id.clone(),
                                            run_id,
                                            step_index,
                                            step_type: "tool".to_string(),
                                            summary_text,
                                            raw_content,
                                            total_tokens: total_tokens.or(last_tokens),
                                        });
                                    }
                                }
                                NormalizedStreamEvent::Step {
                                    step_index,
                                    step_type,
                                    summary_text,
                                    raw_content,
                                    total_tokens,
                                } => {
                                    if total_tokens.is_some() {
                                        last_tokens = total_tokens;
                                    }
                                    let _ = event_tx.send(WorkerEvent::Step {
                                        task_id: task_id.clone(),
                                        run_id,
                                        step_index,
                                        step_type,
                                        summary_text,
                                        raw_content,
                                        total_tokens: total_tokens.or(last_tokens),
                                    });
                                }
                                NormalizedStreamEvent::Result {
                                    response,
                                    total_tokens,
                                    mut denied_actions,
                                    session_id,
                                } => {
                                    saw_terminal = true;
                                    pending_error = None;
                                    if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
                                        if !emitted_init {
                                            emitted_init = true;
                                            let _ = event_tx.send(WorkerEvent::Init {
                                                task_id: task_id.clone(),
                                                run_id,
                                                conversation_id: sid,
                                                model: None,
                                            });
                                        }
                                    }
                                    let _ = event_tx.send(WorkerEvent::Stream {
                                        task_id: task_id.clone(),
                                        run_id,
                                        active: false,
                                        text: String::new(),
                                    });
                                    let final_response = if response.trim().is_empty() {
                                        accumulated_response.clone()
                                    } else {
                                        response
                                    };
                                    if denied_actions.is_empty()
                                        && final_response.trim().is_empty()
                                        && !failed_tools.is_empty()
                                        && !auto_skip_perms
                                    {
                                        denied_actions.push(
                                            failed_tools
                                                .last()
                                                .cloned()
                                                .unwrap_or_else(|| "需要执行权限".to_string()),
                                        );
                                    }
                                    let _ = event_tx.send(WorkerEvent::Done {
                                        task_id: task_id.clone(),
                                        run_id,
                                        response: final_response,
                                        total_tokens: total_tokens.or(last_tokens),
                                        denied_actions,
                                    });
                                }
                                NormalizedStreamEvent::Error { message } => {
                                    // Record the error instead of aborting immediately: some CLIs
                                    // (e.g. Codex) emit transient mid-stream error/reconnect notices
                                    // and still succeed with a final Result event. If the process
                                    // exits without a Result, `pending_error` becomes WorkerEvent::Error.
                                    let first_line =
                                        message.lines().next().unwrap_or(&message).trim();
                                    let preview: String = first_line.chars().take(80).collect();
                                    let _ = event_tx.send(WorkerEvent::Step {
                                        task_id: task_id.clone(),
                                        run_id,
                                        step_index: None,
                                        step_type: "warning".to_string(),
                                        summary_text: format!("⚠ {}", preview),
                                        raw_content: message.clone(),
                                        total_tokens: last_tokens,
                                    });
                                    pending_error = Some(message);
                                }
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    let exit_status = child.wait().await;
    let stderr_text = stderr_handle.await.unwrap_or_default();

    if !saw_terminal {
        let _ = event_tx.send(WorkerEvent::Stream {
            task_id: task_id.clone(),
            run_id,
            active: false,
            text: String::new(),
        });
        if let Some(err_msg) = pending_error {
            if allow_fresh_fallback && is_broken_session_resume_error(&err_msg) {
                return AttemptOutcome::RetryFreshSession(err_msg);
            }
            let _ = event_tx.send(WorkerEvent::Error {
                task_id,
                run_id,
                message: err_msg,
            });
            return AttemptOutcome::Finished;
        }
        match exit_status {
            Ok(st) if st.success() => {
                let _ = event_tx.send(WorkerEvent::Done {
                    task_id,
                    run_id,
                    response: if accumulated_response.trim().is_empty() {
                        "任务已执行结束。".to_string()
                    } else {
                        accumulated_response
                    },
                    total_tokens: last_tokens,
                    denied_actions: vec![],
                });
            }
            Ok(st) => {
                if allow_fresh_fallback && is_broken_session_resume_error(&stderr_text) {
                    return AttemptOutcome::RetryFreshSession(stderr_text.trim().to_string());
                }
                let msg = if stderr_text.trim().is_empty() {
                    format!("{} 异常退出 (code: {:?})", provider_id, st.code())
                } else {
                    format!("{} 异常退出: {}", provider_id, stderr_text.trim())
                };
                let _ = event_tx.send(WorkerEvent::Error {
                    task_id,
                    run_id,
                    message: msg,
                });
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::Error {
                    task_id,
                    run_id,
                    message: format!("等待 {} 进程失败: {}", provider_id, e),
                });
            }
        }
    }
    AttemptOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ModelInfo;
    use crate::worker::provider::{
        AgentCliKind, AgentProviderCapabilities, PermissionModeMapping, ProviderCommandSpec,
    };
    use anyhow::Result;

    struct MockStreamingProvider;

    impl AgentCliProvider for MockStreamingProvider {
        fn kind(&self) -> AgentCliKind {
            AgentCliKind::Custom("mock".into())
        }
        fn id(&self) -> &str {
            "mock"
        }
        fn display_name(&self) -> &str {
            "Mock CLI"
        }
        fn capabilities(&self) -> AgentProviderCapabilities {
            AgentProviderCapabilities::default()
        }
        fn default_binary_candidates(&self) -> Vec<String> {
            vec!["/bin/sh".into()]
        }
        fn list_models(&self, _binary_path: Option<&str>) -> Vec<ModelInfo> {
            vec![]
        }
        fn map_permission_mode(&self, mode: &str, skip: bool) -> PermissionModeMapping {
            PermissionModeMapping {
                normalized_mode: mode.to_string(),
                cli_args: vec![],
                auto_skip_permissions: skip || mode == "turbo",
                description: "mock".into(),
            }
        }
        fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
            Ok(ProviderCommandSpec {
                program: "/bin/sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    r#"printf '{"kind":"init","sid":"sess-99"}\n{"kind":"tool","name":"Bash"}\n{"kind":"text","delta":"Hello from mock"}\n{"kind":"done","tokens":42}\n'"#
                        .to_string(),
                ],
                env: HashMap::new(),
                stdin_payload: None,
                workdir: req.workdir.clone(),
            })
        }
        fn parse_stream_line(&self, line: &str) -> Vec<NormalizedStreamEvent> {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                return vec![];
            };
            match v.get("kind").and_then(|k| k.as_str()) {
                Some("init") => vec![NormalizedStreamEvent::Init {
                    session_id: v["sid"].as_str().unwrap_or_default().to_string(),
                    model: Some("mock-v1".to_string()),
                }],
                Some("tool") => vec![NormalizedStreamEvent::ToolUse {
                    step_index: Some(1),
                    call_id: Some("call-1".to_string()),
                    tool_name: v["name"].as_str().unwrap_or("tool").to_string(),
                    state: "ACTIVE".to_string(),
                    summary_text: "执行命令: echo hi".to_string(),
                    raw_content: "[tool:Bash ACTIVE] echo hi".to_string(),
                    is_error: false,
                    total_tokens: None,
                }],
                Some("text") => vec![NormalizedStreamEvent::TextDelta {
                    step_index: Some(2),
                    delta: v["delta"].as_str().unwrap_or_default().to_string(),
                    is_final: true,
                }],
                Some("done") => vec![NormalizedStreamEvent::Result {
                    response: String::new(),
                    total_tokens: v["tokens"].as_i64(),
                    denied_actions: vec![],
                    session_id: None,
                }],
                _ => vec![],
            }
        }
    }

    #[tokio::test]
    async fn test_run_provider_worker_streams_normalized_events() {
        let workers = Arc::new(WorkerPool::new());
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("task-1".to_string(), cancel_tx);
        let (tx, mut rx) = mpsc::unbounded_channel();

        let req = ProviderRunRequest {
            task_id: "task-1".to_string(),
            run_id,
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            prompt: "test".to_string(),
            mode: "turbo".to_string(),
            model: "mock-v1".to_string(),
            ..Default::default()
        };

        run_provider_worker(
            Arc::new(MockStreamingProvider),
            req,
            "task-1".to_string(),
            run_id,
            workers,
            tx,
            cancel_rx,
        )
        .await;

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        assert!(events.iter().any(|e| matches!(
            e,
            WorkerEvent::Init { conversation_id, model, .. }
                if conversation_id == "sess-99" && model.as_deref() == Some("mock-v1")
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerEvent::Step { step_type, .. } if step_type == "tool"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerEvent::Done { response, total_tokens, .. }
                if response == "Hello from mock" && *total_tokens == Some(42)
        )));
    }

    struct TransientErrorThenDoneProvider;

    impl AgentCliProvider for TransientErrorThenDoneProvider {
        fn kind(&self) -> AgentCliKind {
            AgentCliKind::Custom("mock-transient".into())
        }
        fn id(&self) -> &str {
            "mock-transient"
        }
        fn display_name(&self) -> &str {
            "Mock Transient"
        }
        fn capabilities(&self) -> AgentProviderCapabilities {
            AgentProviderCapabilities::default()
        }
        fn default_binary_candidates(&self) -> Vec<String> {
            vec!["/bin/sh".into()]
        }
        fn list_models(&self, _binary_path: Option<&str>) -> Vec<ModelInfo> {
            vec![]
        }
        fn map_permission_mode(&self, mode: &str, skip: bool) -> PermissionModeMapping {
            PermissionModeMapping {
                normalized_mode: mode.to_string(),
                cli_args: vec![],
                auto_skip_permissions: skip || mode == "turbo",
                description: "mock".into(),
            }
        }
        fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
            Ok(ProviderCommandSpec {
                program: "/bin/sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    r#"printf '{"kind":"err","msg":"Reconnecting... 1/5"}\n{"kind":"text","delta":"Recovered answer"}\n{"kind":"done"}\n'"#
                        .to_string(),
                ],
                env: HashMap::new(),
                stdin_payload: None,
                workdir: req.workdir.clone(),
            })
        }
        fn parse_stream_line(&self, line: &str) -> Vec<NormalizedStreamEvent> {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                return vec![];
            };
            match v.get("kind").and_then(|k| k.as_str()) {
                Some("err") => vec![NormalizedStreamEvent::Error {
                    message: v["msg"].as_str().unwrap_or_default().to_string(),
                }],
                Some("text") => vec![NormalizedStreamEvent::TextDelta {
                    step_index: Some(1),
                    delta: v["delta"].as_str().unwrap_or_default().to_string(),
                    is_final: true,
                }],
                Some("done") => vec![NormalizedStreamEvent::Result {
                    response: String::new(),
                    total_tokens: None,
                    denied_actions: vec![],
                    session_id: None,
                }],
                _ => vec![],
            }
        }
    }

    #[tokio::test]
    async fn test_runner_tolerates_transient_error_before_result() {
        let workers = Arc::new(WorkerPool::new());
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("task-2".to_string(), cancel_tx);
        let (tx, mut rx) = mpsc::unbounded_channel();

        let req = ProviderRunRequest {
            task_id: "task-2".to_string(),
            run_id,
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            prompt: "test".to_string(),
            mode: "turbo".to_string(),
            ..Default::default()
        };

        run_provider_worker(
            Arc::new(TransientErrorThenDoneProvider),
            req,
            "task-2".to_string(),
            run_id,
            workers,
            tx,
            cancel_rx,
        )
        .await;

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        assert!(!events.iter().any(|e| matches!(e, WorkerEvent::Error { .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerEvent::Done { response, .. } if response == "Recovered answer"
        )));
    }

    struct BrokenResumeFallbackProvider;

    impl AgentCliProvider for BrokenResumeFallbackProvider {
        fn kind(&self) -> AgentCliKind {
            AgentCliKind::Codex
        }
        fn id(&self) -> &str {
            "codex"
        }
        fn display_name(&self) -> &str {
            "Mock Codex Broken Resume"
        }
        fn capabilities(&self) -> AgentProviderCapabilities {
            AgentProviderCapabilities::default()
        }
        fn default_binary_candidates(&self) -> Vec<String> {
            vec!["/bin/sh".into()]
        }
        fn list_models(&self, _binary_path: Option<&str>) -> Vec<ModelInfo> {
            vec![]
        }
        fn map_permission_mode(&self, mode: &str, skip: bool) -> PermissionModeMapping {
            PermissionModeMapping {
                normalized_mode: mode.to_string(),
                cli_args: vec![],
                auto_skip_permissions: skip || mode == "turbo",
                description: "mock".into(),
            }
        }
        fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
            let script = if req.session_id.is_some() {
                r#"echo 'Error: thread/resume failed: rollout at /tmp/x.jsonl is empty (code -32603)' >&2; exit 1"#
            } else {
                r#"printf '{"kind":"init","sid":"fresh-sess-2"}\n{"kind":"text","delta":"Fresh session ok"}\n{"kind":"done"}\n'"#
            };
            Ok(ProviderCommandSpec {
                program: "/bin/sh".to_string(),
                args: vec!["-c".to_string(), script.to_string()],
                env: HashMap::new(),
                stdin_payload: None,
                workdir: req.workdir.clone(),
            })
        }
        fn parse_stream_line(&self, line: &str) -> Vec<NormalizedStreamEvent> {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                return vec![];
            };
            match v.get("kind").and_then(|k| k.as_str()) {
                Some("init") => vec![NormalizedStreamEvent::Init {
                    session_id: v["sid"].as_str().unwrap_or_default().to_string(),
                    model: None,
                }],
                Some("text") => vec![NormalizedStreamEvent::TextDelta {
                    step_index: Some(1),
                    delta: v["delta"].as_str().unwrap_or_default().to_string(),
                    is_final: true,
                }],
                Some("done") => vec![NormalizedStreamEvent::Result {
                    response: String::new(),
                    total_tokens: None,
                    denied_actions: vec![],
                    session_id: None,
                }],
                _ => vec![],
            }
        }
    }

    #[tokio::test]
    async fn test_runner_auto_retries_fresh_session_on_broken_resume() {
        let workers = Arc::new(WorkerPool::new());
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let run_id = workers.start_new_run("task-3".to_string(), cancel_tx);
        let (tx, mut rx) = mpsc::unbounded_channel();

        let req = ProviderRunRequest {
            task_id: "task-3".to_string(),
            run_id,
            workdir: std::env::temp_dir().to_string_lossy().to_string(),
            prompt: "continue".to_string(),
            fresh_retry_prompt: Some("original full task prompt".to_string()),
            mode: "turbo".to_string(),
            session_id: Some("broken-sess-1".to_string()),
            ..Default::default()
        };

        run_provider_worker(
            Arc::new(BrokenResumeFallbackProvider),
            req,
            "task-3".to_string(),
            run_id,
            workers,
            tx,
            cancel_rx,
        )
        .await;

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        assert!(!events.iter().any(|e| matches!(e, WorkerEvent::Error { .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerEvent::Init { conversation_id, .. } if conversation_id == "fresh-sess-2"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerEvent::Done { response, .. } if response == "Fresh session ok"
        )));
    }
}
