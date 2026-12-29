//! Persistent `agy acp` Master client, model resolution, thought hints, and streaming RPC loop.

use super::{
    friendly_master_tool_title, truncate_chars, MasterStreamEvent, MasterTraceEvent,
    MasterTraceStep, ACP_PROMPT_IDLE_TIMEOUT, ACP_RPC_TIMEOUT, DEFAULT_AGY_MASTER_FAST_MODEL,
    MASTER_STREAM_THROTTLE, MASTER_THOUGHT_THROTTLE,
};
use crate::attachments;
use crate::i18n;
use crate::logging;
use crate::models::Attachment;
use crate::orchestrator::Orchestrator;
use crate::worker::{enriched_path_env, kill_process_group};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Authoritative MCP server name attached to `agy acp` Master sessions via ACP `mcpServers`.
/// Kept identical to the historical `agent-teams-orchestrator_orchestrator` namespace so both
/// `MASTER_SYSTEM_RULES` and resumed historical `agy` conversations keep working seamlessly.
pub const MASTER_ACP_MCP_SERVER_NAME: &str = "agent-teams-orchestrator_orchestrator";

/// Builds the ACP `mcpServers` array passed to both `session/new` and `session/load`.
/// Explicitly passing the live HTTP MCP endpoint on `session/load` ensures `agy acp`
/// immediately re-handshakes (`initialize` + `tools/list`) after app restarts or turn cancels.
pub fn build_master_acp_mcp_servers(mcp_url: &str) -> Value {
    let trimmed = mcp_url.trim();
    if trimmed.is_empty() {
        json!([])
    } else {
        json!([{
            "type": "http",
            "name": MASTER_ACP_MCP_SERVER_NAME,
            "url": trimmed,
            "headers": []
        }])
    }
}

/// Returns true when an ACP `stopReason` indicates the turn was aborted/cancelled
/// rather than completed normally.
pub(crate) fn is_aborted_stop_reason(stop_reason: &str) -> bool {
    matches!(
        stop_reason.trim().to_ascii_lowercase().as_str(),
        "cancelled" | "canceled" | "aborted" | "interrupted"
    )
}

/// Evaluates whether an empty Master response text is permissible (only when at least one
/// tool call was executed during the turn; otherwise an empty reply indicates an aborted or
/// corrupted turn and must NEVER be masked as "已处理完成。").
pub(crate) fn finalize_master_response_text(clean: &str, saw_tool_call: bool) -> Result<String> {
    if !clean.is_empty() {
        Ok(clean.to_string())
    } else if saw_tool_call {
        Ok("已处理完成。".to_string())
    } else {
        Err(anyhow!("总控未返回有效回复内容（连接可能已中断）"))
    }
}

pub struct PersistentMasterAcp {
    child: Child,
    pid: u32,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    pub(super) ws: PathBuf,
    mcp_url: String,
    session_id: String,
    current_model: String,
    available_models: Vec<String>,
    next_id: u64,
}

pub struct PromptOutcome {
    pub text: String,
    pub used_tokens: Option<i64>,
    pub context_window: Option<i64>,
}

pub struct PromptError {
    pub err: anyhow::Error,
    pub saw_tool_call: bool,
    pub cancelled: bool,
}

/// Resolves an `agy` model/effort specification for ACP `session/set_model`.
/// - `gemini-4-hydrogen-high` -> `gemini-4-hydrogen-high`
/// - `@high` (default model + explicit effort) -> `gemini-4-hydrogen-high` (`max` clamps to `xhigh`)
/// - `gemini-pro-orchestrator@high` -> `gemini-pro-orchestrator`
fn resolve_agy_acp_model(raw: &str) -> String {
    let (base, effort) = crate::worker::provider::split_model_and_effort(raw);
    match (base, effort) {
        ("", None) => String::new(),
        ("", Some(eff)) => {
            let mapped = if eff == "max" { "xhigh" } else { eff };
            format!("gemini-4-hydrogen-{}", mapped)
        }
        (m, _) => m.to_string(),
    }
}

/// Extracts available model IDs from ACP `session/new` or `session/load` result (`models.availableModels`).
fn extract_acp_available_models(res: &Value) -> Vec<String> {
    res.get("models")
        .and_then(|m| m.get("availableModels"))
        .and_then(|arr| arr.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.get("modelId")
                        .and_then(|v| v.as_str())
                        .or_else(|| item.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn extract_acp_current_model(res: &Value) -> Option<String> {
    res.get("models")
        .and_then(|m| m.get("currentModelId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Resolves the `agy acp` model for Master turns:
/// - If the user explicitly configured `raw` (non-empty), preserves `resolve_agy_acp_model(raw)`.
/// - If `raw` is empty, picks the best fast low-thinking model from `available_models` in priority order:
///   `gemini-4-hydrogen-low` > `gemini-4-neon-low` > `gemini-4-carbon-low` > any `*-low` containing
///   `hydrogen` / `neon` / `flash`. If `available_models` is empty, defaults to `gemini-4-hydrogen-low`.
pub(crate) fn resolve_agy_master_model(raw: &str, available_models: &[String]) -> String {
    if !raw.trim().is_empty() {
        return resolve_agy_acp_model(raw);
    }
    if available_models.is_empty() {
        return DEFAULT_AGY_MASTER_FAST_MODEL.to_string();
    }
    const PREFERRED_EXACT: [&str; 3] = [
        "gemini-4-hydrogen-low",
        "gemini-4-neon-low",
        "gemini-4-carbon-low",
    ];
    for candidate in PREFERRED_EXACT {
        if let Some(found) = available_models
            .iter()
            .find(|m| m.trim().eq_ignore_ascii_case(candidate))
        {
            return found.trim().to_string();
        }
    }
    for keyword in ["hydrogen", "neon", "flash"] {
        if let Some(found) = available_models.iter().find(|m| {
            let lower = m.trim().to_ascii_lowercase();
            lower.ends_with("-low") && lower.contains(keyword)
        }) {
            return found.trim().to_string();
        }
    }
    String::new()
}

fn default_master_thinking_hint(locale: i18n::Locale) -> String {
    match locale {
        i18n::Locale::ZhCn => "总控正在思考调度方案...".to_string(),
        i18n::Locale::EnUs => "Master is thinking...".to_string(),
    }
}

fn clean_thought_candidate(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches(['#', '*', '-', '>', '`', '•', ' '])
        .trim_end_matches(['*', ':', '：', '`', ' '])
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        || trimmed.starts_with('[')
        || trimmed.starts_with('<')
        || trimmed.contains("</")
        || trimmed.contains("```")
    {
        return None;
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let readable_chars = collapsed
        .chars()
        .filter(|c| c.is_alphanumeric() || !c.is_ascii())
        .count();
    if readable_chars < 2 {
        return None;
    }
    Some(truncate_chars(&collapsed, 32))
}

/// Extracts a concise (<= 32 chars) human-readable heading or phrase from Master's streaming
/// thought buffer for transient UI busy status, falling back to a localized default.
pub(crate) fn extract_master_thought_hint(thought_buf: &str, locale: i18n::Locale) -> String {
    // 1. Prefer the latest complete bold markdown heading `**...**`
    let mut scan = thought_buf;
    while let Some(end_idx) = scan.rfind("**") {
        let before_end = &scan[..end_idx];
        if let Some(start_idx) = before_end.rfind("**") {
            let inner = &before_end[start_idx + 2..];
            if !inner.contains('\n') {
                if let Some(clean) = clean_thought_candidate(inner) {
                    return clean;
                }
            }
            scan = &before_end[..start_idx];
        } else {
            break;
        }
    }

    // 2. Otherwise inspect the latest non-empty line
    for line in thought_buf.lines().rev() {
        if let Some(clean) = clean_thought_candidate(line) {
            return clean;
        }
    }

    default_master_thinking_hint(locale)
}

impl PersistentMasterAcp {
    pub async fn spawn(
        agy_path: &str,
        ws: PathBuf,
        mcp_url: String,
        target_model: &str,
        saved_session_id: Option<&str>,
    ) -> Result<Self> {
        let mut cmd = Command::new(agy_path);
        cmd.current_dir(&ws)
            .env("PATH", enriched_path_env())
            .arg("acp")
            .arg("--sandbox")
            .arg("--dangerously-skip-permissions")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow!("无法启动常驻 agy acp ({}): {}", agy_path, e))?;

        let pid = child.id().unwrap_or(0);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("无法获取 acp stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("无法获取 acp stdout"))?,
        )
        .lines();

        let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(40)));
        if let Some(se) = child.stderr.take() {
            let tail_clone = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut reader = BufReader::new(se).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    logging::warn("master-acp-stderr", &line);
                    let mut q = tail_clone.lock().unwrap_or_else(|e| e.into_inner());
                    if q.len() >= 30 {
                        q.pop_front();
                    }
                    q.push_back(line);
                }
            });
        }

        let mut client = Self {
            child,
            pid,
            stdin,
            stdout,
            stderr_tail,
            ws: ws.clone(),
            mcp_url,
            session_id: String::new(),
            current_model: String::new(),
            available_models: Vec::new(),
            next_id: 1,
        };

        // 1. initialize
        let _ = client
            .rpc_simple(
                "initialize",
                json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            )
            .await?;

        // 2. Try resuming previous session if saved, otherwise create a fresh one
        let mut restored = false;
        if let Some(sid) = saved_session_id.filter(|s| !s.trim().is_empty()) {
            if client.try_load_session(sid, target_model).await.is_ok() {
                restored = true;
                logging::info("master-acp", &format!("已恢复总控历史会话: {}", sid));
            } else {
                logging::warn(
                    "master-acp",
                    &format!("恢复总控历史会话 {} 失败，将创建新会话", sid),
                );
            }
        }
        if !restored {
            client.new_session(target_model).await?;
        }

        Ok(client)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    fn recent_stderr(&self) -> String {
        let q = self.stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
        let lines: Vec<&str> = q.iter().rev().take(4).map(|s| s.as_str()).collect();
        lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
    }

    async fn send_rpc(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.write_all(b"\n").await?;
        self.stdin.flush().await?;
        Ok(id)
    }

    async fn rpc_simple(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send_rpc(method, params).await?;
        let fut = async {
            while let Some(line) = self.stdout.next_line().await? {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                    if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                        if let Some(err) = val.get("error") {
                            return Err(anyhow!("ACP {} 失败: {}", method, err));
                        }
                        return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
            }
            let detail = self.recent_stderr();
            if detail.is_empty() {
                Err(anyhow!("ACP 进程在 {} 期间意外退出", method))
            } else {
                Err(anyhow!("ACP 进程在 {} 期间意外退出 ({})", method, detail))
            }
        };

        tokio::time::timeout(ACP_RPC_TIMEOUT, fut)
            .await
            .map_err(|_| anyhow!("ACP {} 响应超时 ({}s)", method, ACP_RPC_TIMEOUT.as_secs()))?
    }

    async fn try_load_session(&mut self, sid: &str, target_model: &str) -> Result<()> {
        let res = self
            .rpc_simple(
                "session/load",
                json!({
                    "sessionId": sid,
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": build_master_acp_mcp_servers(&self.mcp_url)
                }),
            )
            .await?;
        self.session_id = sid.to_string();
        let models = extract_acp_available_models(&res);
        if !models.is_empty() {
            self.available_models = models;
        }
        self.current_model = extract_acp_current_model(&res).unwrap_or_default();
        self.ensure_model(target_model).await?;
        Ok(())
    }

    pub async fn new_session(&mut self, target_model: &str) -> Result<()> {
        let res = self
            .rpc_simple(
                "session/new",
                json!({
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": build_master_acp_mcp_servers(&self.mcp_url)
                }),
            )
            .await?;
        let sid = res
            .get("sessionId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("ACP session/new 未返回 sessionId"))?
            .to_string();
        self.session_id = sid;
        let models = extract_acp_available_models(&res);
        if !models.is_empty() {
            self.available_models = models;
        }
        self.current_model = extract_acp_current_model(&res).unwrap_or_default();
        self.ensure_model(target_model).await?;
        Ok(())
    }

    pub async fn ensure_model(&mut self, target_model: &str) -> Result<()> {
        let is_auto_default = target_model.trim().is_empty();
        let resolved = resolve_agy_master_model(target_model, &self.available_models);
        let trimmed = resolved.trim();
        if trimmed.is_empty() || self.current_model == trimmed {
            return Ok(());
        }
        match self
            .rpc_simple(
                "session/set_model",
                json!({
                    "sessionId": self.session_id,
                    "modelId": trimmed
                }),
            )
            .await
        {
            Ok(_) => {
                self.current_model = trimmed.to_string();
                Ok(())
            }
            Err(e) if is_auto_default => {
                logging::warn(
                    "master-acp",
                    &format!(
                        "自动切换总控快思考模型 '{}' 失败，已忽略并继续使用默认模型: {}",
                        trimmed, e
                    ),
                );
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    pub async fn prompt(
        &mut self,
        orch: &Orchestrator,
        full_prompt: &str,
        att_list: &[Attachment],
        stream_role: &str,
    ) -> std::result::Result<PromptOutcome, PromptError> {
        let mut prompt_blocks = vec![json!({ "type": "text", "text": full_prompt })];
        for att in att_list {
            if !attachments::is_image_mime(&att.mime_type) {
                continue;
            }
            match attachments::read_attachment_base64(att) {
                Ok(b64) => {
                    prompt_blocks.push(json!({
                        "type": "image",
                        "data": b64,
                        "mimeType": att.mime_type
                    }));
                }
                Err(e) => {
                    logging::warn(
                        "master-acp",
                        &format!("读取图片附件 {} 失败: {}", att.id, e),
                    );
                }
            }
        }

        let id = self
            .send_rpc(
                "session/prompt",
                json!({
                    "sessionId": self.session_id,
                    "prompt": prompt_blocks
                }),
            )
            .await
            .map_err(|err| PromptError {
                err,
                saw_tool_call: false,
                cancelled: orch.master_cancel_requested.load(Ordering::SeqCst),
            })?;

        let locale = i18n::normalize_locale(
            &orch
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let mut response_text = String::new();
        let mut thought_buf = String::new();
        let mut saw_tool_call = false;
        let mut trace_steps: Vec<MasterTraceStep> = Vec::new();
        let mut observed_used_tokens: Option<i64> = None;
        let mut observed_context_window: Option<i64> = None;
        let mut last_stream_emit = Instant::now() - Duration::from_secs(10);
        let mut last_thought_emit = Instant::now() - Duration::from_secs(10);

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
            let line_opt =
                match tokio::time::timeout(ACP_PROMPT_IDLE_TIMEOUT, self.stdout.next_line()).await {
                    Ok(Ok(l)) => l,
                    Ok(Err(e)) => {
                        clear_live_events();
                        let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
                        return Err(PromptError {
                            err: anyhow!("读取总控输出流失败: {}", e),
                            saw_tool_call,
                            cancelled,
                        });
                    }
                    Err(_) => {
                        clear_live_events();
                        return Err(PromptError {
                            err: anyhow!(
                                "总控大管家响应超过 {}s 无输出，已超时中止",
                                ACP_PROMPT_IDLE_TIMEOUT.as_secs()
                            ),
                            saw_tool_call,
                            cancelled: false,
                        });
                    }
                };

            let Some(line) = line_opt else {
                break;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val = match serde_json::from_str::<Value>(trimmed) {
                Ok(v) => v,
                Err(_) => continue,
            };

            // Completion response for our prompt request
            if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                // Flush final streamed text smoothly (frontend clears stream when saved message arrives)
                if emit_live && !response_text.trim().is_empty() {
                    orch.emit_master_stream(MasterStreamEvent {
                        active: true,
                        role: stream_role.to_string(),
                        text: crate::directives::strip_streaming_directive_tail(&response_text),
                    });
                }
                if let Some(err) = val.get("error") {
                    clear_live_events();
                    let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
                    return Err(PromptError {
                        err: anyhow!("总控推理失败: {}", err),
                        saw_tool_call,
                        cancelled,
                    });
                }
                let stop_reason = val
                    .get("result")
                    .and_then(|r| r.get("stopReason"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                if is_aborted_stop_reason(stop_reason)
                    || orch.master_cancel_requested.load(Ordering::SeqCst)
                    || orch.shutting_down.load(Ordering::SeqCst)
                {
                    clear_live_events();
                    return Err(PromptError {
                        err: anyhow!("已手动取消本轮请求"),
                        saw_tool_call,
                        cancelled: true,
                    });
                }
                if let Some(usage) = val.get("result").and_then(|r| r.get("usage")) {
                    if observed_used_tokens.is_none() {
                        if let Some(tot) = usage.get("totalTokens").and_then(|v| v.as_i64()) {
                            if tot > 0 {
                                observed_used_tokens = Some(tot);
                            }
                        } else {
                            let inp = usage
                                .get("inputTokens")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(0);
                            let out = usage
                                .get("outputTokens")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(0);
                            if inp + out > 0 {
                                observed_used_tokens = Some(inp + out);
                            }
                        }
                    }
                }
                let clean = response_text.trim().to_string();
                let text = match finalize_master_response_text(&clean, saw_tool_call) {
                    Ok(t) => t,
                    Err(err) => {
                        clear_live_events();
                        return Err(PromptError {
                            err,
                            saw_tool_call,
                            cancelled: false,
                        });
                    }
                };
                return Ok(PromptOutcome {
                    text,
                    used_tokens: observed_used_tokens,
                    context_window: observed_context_window,
                });
            }

            // Streaming session/update notifications
            if val.get("method").and_then(|v| v.as_str()) == Some("session/update") {
                if let Some(update) = val.get("params").and_then(|p| p.get("update")) {
                    let kind = update
                        .get("sessionUpdate")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match kind {
                        "agent_thought_chunk" => {
                            if let Some(delta) = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|t| t.as_str())
                                .or_else(|| update.get("text").and_then(|t| t.as_str()))
                            {
                                if !delta.is_empty() {
                                    thought_buf.push_str(delta);
                                    if thought_buf.len() > 4096 {
                                        let mut cut = thought_buf.len().saturating_sub(2048);
                                        while !thought_buf.is_char_boundary(cut)
                                            && cut < thought_buf.len()
                                        {
                                            cut += 1;
                                        }
                                        thought_buf.drain(..cut);
                                    }
                                    if emit_live
                                        && last_thought_emit.elapsed() >= MASTER_THOUGHT_THROTTLE
                                    {
                                        last_thought_emit = Instant::now();
                                        let hint =
                                            extract_master_thought_hint(&thought_buf, locale);
                                        orch.emit_master_busy(true, &hint);
                                    }
                                }
                            }
                        }
                        "agent_message_chunk" => {
                            if let Some(delta) = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|t| t.as_str())
                            {
                                if !delta.is_empty() {
                                    thought_buf.clear();
                                    // Mark any running tool steps complete once Master begins streaming its answer
                                    let mut changed = false;
                                    for step in &mut trace_steps {
                                        if step.status == "running" {
                                            step.status = "done".to_string();
                                            changed = true;
                                        }
                                    }
                                    if emit_live && changed {
                                        orch.emit_master_trace(MasterTraceEvent {
                                            active: true,
                                            steps: trace_steps.clone(),
                                        });
                                    }
                                    response_text.push_str(delta);
                                    if emit_live
                                        && last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE
                                    {
                                        last_stream_emit = Instant::now();
                                        orch.emit_master_stream(MasterStreamEvent {
                                            active: true,
                                            role: stream_role.to_string(),
                                            text: crate::directives::strip_streaming_directive_tail(
                                                &response_text,
                                            ),
                                        });
                                    }
                                }
                            }
                        }
                        "tool_call" => {
                            saw_tool_call = true;
                            thought_buf.clear();
                            let raw_title = update
                                .get("title")
                                .and_then(|v| v.as_str())
                                .or_else(|| update.get("name").and_then(|v| v.as_str()))
                                .unwrap_or("");
                            let call_id = update
                                .get("toolCallId")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| format!("step-{}", trace_steps.len() + 1));
                            let friendly = friendly_master_tool_title(raw_title, locale);
                            for step in &mut trace_steps {
                                if step.status == "running" {
                                    step.status = "done".to_string();
                                }
                            }
                            if let Some(existing) =
                                trace_steps.iter_mut().find(|s| s.id == call_id)
                            {
                                existing.title = friendly.clone();
                                existing.status = "running".to_string();
                            } else {
                                trace_steps.push(MasterTraceStep {
                                    id: call_id,
                                    title: friendly.clone(),
                                    status: "running".to_string(),
                                });
                            }
                            if emit_live {
                                orch.emit_master_trace(MasterTraceEvent {
                                    active: true,
                                    steps: trace_steps.clone(),
                                });
                                orch.emit_master_busy(
                                    true,
                                    &i18n::master_busy_text(&friendly, locale),
                                );
                            }
                        }
                        "tool_call_update" => {
                            let call_id = update.get("toolCallId").and_then(|v| v.as_str());
                            let raw_status = update
                                .get("status")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let mapped = match raw_status {
                                "completed" | "done" | "success" => Some("done"),
                                "failed" | "error" => Some("error"),
                                _ => None,
                            };
                            if let Some(new_status) = mapped {
                                let target = if let Some(cid) = call_id {
                                    trace_steps.iter_mut().find(|s| s.id == cid)
                                } else {
                                    trace_steps.last_mut()
                                };
                                if let Some(step) = target {
                                    step.status = new_status.to_string();
                                    if emit_live {
                                        orch.emit_master_trace(MasterTraceEvent {
                                            active: true,
                                            steps: trace_steps.clone(),
                                        });
                                    }
                                }
                            }
                        }
                        "usage_update" => {
                            // Verified against agy 1.6.4 ACP:
                            // `{"sessionUpdate":"usage_update","used":16390,"size":1048576,"_meta":{"antigravity":{"turnUsage":{"totalTokens":16390,...}}}}`
                            if let Some(used) = update
                                .get("used")
                                .and_then(|v| v.as_i64())
                                .filter(|&v| v > 0)
                                .or_else(|| {
                                    update
                                        .get("_meta")
                                        .and_then(|m| m.get("antigravity"))
                                        .and_then(|a| a.get("turnUsage"))
                                        .and_then(|u| u.get("totalTokens"))
                                        .and_then(|v| v.as_i64())
                                        .filter(|&v| v > 0)
                                })
                            {
                                observed_used_tokens = Some(used);
                            }
                            if let Some(size) = update
                                .get("size")
                                .and_then(|v| v.as_i64())
                                .filter(|&v| v > 0)
                            {
                                observed_context_window = Some(size);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        clear_live_events();
        let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
        let detail = self.recent_stderr();
        let err = if cancelled {
            anyhow!("已手动取消本轮请求")
        } else if detail.is_empty() {
            anyhow!("常驻总控连接已断开")
        } else {
            anyhow!("常驻总控连接已断开 ({})", detail)
        };
        Err(PromptError {
            err,
            saw_tool_call,
            cancelled,
        })
    }

    pub fn kill(&mut self) {
        kill_process_group(self.pid);
        let _ = self.child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_agy_master_model_preserves_explicit_user_config() {
        let avail = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-hydrogen-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("gemini-4-neon-high", &avail),
            "gemini-4-neon-high"
        );
        assert_eq!(
            resolve_agy_master_model("@high", &avail),
            "gemini-4-hydrogen-high"
        );
        assert_eq!(
            resolve_agy_master_model("@max", &avail),
            "gemini-4-hydrogen-xhigh"
        );
        assert_eq!(
            resolve_agy_master_model("gemini-pro-orchestrator@high", &avail),
            "gemini-pro-orchestrator"
        );
    }

    #[test]
    fn test_resolve_agy_master_model_fast_priority_when_empty() {
        // Priority 1: gemini-4-hydrogen-low
        let all = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-carbon-low".to_string(),
            "gemini-4-neon-low".to_string(),
            "gemini-4-hydrogen-low".to_string(),
        ];
        assert_eq!(resolve_agy_master_model("", &all), "gemini-4-hydrogen-low");

        // Priority 2: gemini-4-neon-low
        let no_hydrogen = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-carbon-low".to_string(),
            "gemini-4-neon-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("   ", &no_hydrogen),
            "gemini-4-neon-low"
        );

        // Priority 3: gemini-4-carbon-low
        let only_carbon = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-carbon-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("", &only_carbon),
            "gemini-4-carbon-low"
        );

        // Priority 4: any *-low containing hydrogen / neon / flash
        let future_flash = vec![
            "claude-opus-5-5-high".to_string(),
            "gemini-5-flash-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("", &future_flash),
            "gemini-5-flash-low"
        );

        // Empty available_models -> default fallback to gemini-4-hydrogen-low
        assert_eq!(resolve_agy_master_model("", &[]), "gemini-4-hydrogen-low");

        // Non-empty available_models with no fast low match -> empty string
        let heavy_only = vec!["claude-opus-5-5-high".to_string()];
        assert_eq!(resolve_agy_master_model("", &heavy_only), "");
    }

    #[test]
    fn test_extract_acp_available_models() {
        let res = json!({
            "sessionId": "sid-1",
            "models": {
                "currentModelId": "gemini-4-neon-high",
                "availableModels": [
                    { "modelId": "gemini-4-neon-high", "name": "Neon High" },
                    { "modelId": "gemini-4-hydrogen-low", "name": "Hydrogen Low" }
                ]
            }
        });
        let models = extract_acp_available_models(&res);
        assert_eq!(models, vec!["gemini-4-neon-high", "gemini-4-hydrogen-low"]);
        assert_eq!(
            extract_acp_current_model(&res).as_deref(),
            Some("gemini-4-neon-high")
        );
    }

    #[test]
    fn test_extract_master_thought_hint() {
        assert_eq!(
            extract_master_thought_hint(
                "**Planning dispatch**\nLooking at projects...",
                i18n::Locale::EnUs
            ),
            "Planning dispatch"
        );
        assert_eq!(
            extract_master_thought_hint(
                "**第一步**\n细节\n**核对活跃任务与小队状态**",
                i18n::Locale::ZhCn
            ),
            "核对活跃任务与小队状态"
        );
        let long = extract_master_thought_hint(
            "**这是一个非常长非常长非常长非常长非常长非常长的思考标题用于测试截断**",
            i18n::Locale::ZhCn,
        );
        assert!(long.chars().count() <= 32);
        assert!(long.ends_with('…'));

        assert_eq!(
            extract_master_thought_hint("   \n{\"id\":\"123\"}\n", i18n::Locale::ZhCn),
            "总控正在思考调度方案..."
        );
        assert_eq!(
            extract_master_thought_hint("", i18n::Locale::EnUs),
            "Master is thinking..."
        );
    }
}
