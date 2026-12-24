use crate::attachments;
use crate::logging;
use crate::models::{data_dir, Attachment};
use crate::orchestrator::Orchestrator;
use crate::worker::{enriched_path_env, kill_process_group};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::Emitter;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const ACP_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const ACP_PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const MASTER_STREAM_THROTTLE: Duration = Duration::from_millis(90);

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
pub struct TaskStreamEvent {
    pub task_id: String,
    pub active: bool,
    pub text: String,
}

const MASTER_SYSTEM_RULES: &str = r#"# Agent Teams 总控大管家（Chief-of-Staff Orchestrator）

你是用户的唯一对话入口，负责跨项目快速协调和管理多个后台子 Agent（Worker）。

## 核心铁律（必须严格遵守）
1. **极薄调度层，绝不碰业务源码**：
   - 严禁使用文件读写或终端命令查看或修改任何业务项目代码。
2. **极致速度（禁止多余轮次！）**：
   - 每次对话都会在 `<LIVE_WORKSPACE_STATE>` 中附带最新的**全部项目列表、全局默认权限模式与所有活跃任务状态**。
   - **不要重复调用 `list_projects` 或 `list_tasks`**，直接从 `<LIVE_WORKSPACE_STATE>` 读取 `project` 和 `task_id`。
   - **绝对不要先用 `read_file` 去读 MCP schema JSON 文件**！你已经知道下面全部工具的精确参数，请直接调用 `call_mcp_tool`（ServerName 固定为 `agent-teams-orchestrator_orchestrator`）。
3. **权限模式体系（4 档）**：
   - `turbo`（默认最高全自动，无权限阻断；只读调研也优先用 `turbo` 并在 prompt 中约束“仅只读调研不改代码”）
   - `auto` / `accept-edits` / `plan`
4. **直接 MCP 工具清单（ServerName: `agent-teams-orchestrator_orchestrator`）**：
   - `dispatch_task`: `{ "project": "<项目ID或名称>", "title": "<4~16字标题>", "prompt": "<完整可执行指令>", "isolation": "auto|direct|worktree", "mode": "turbo|auto|accept-edits|plan", "model": "<可选模型ID>", "attachment_ids": ["<可选：透传用户附带的图片ID>"] }`
   - `send_to_task`: `{ "task_id": "<任务ID>", "message": "<转达指令>", "mode": "turbo|auto|accept-edits|plan", "model": "<可选模型ID>", "approve_permissions": true|false, "attachment_ids": ["<可选：透传用户附带的图片ID>"] }`
   - `get_task_detail`: `{ "task_id": "<任务ID>" }`
   - `get_task_diff`: `{ "task_id": "<任务ID>" }`
   - `stop_task`: `{ "task_id": "<任务ID>" }`
   - `merge_task_worktree`: `{ "task_id": "<任务ID>" }`（将 worktree 分支安全合并回主分支，有冲突会自动保护主仓）
   - `cleanup_task_worktree`: `{ "task_id": "<任务ID>", "delete_branch": true }`（清理 worktree 并归档）
   - `archive_task`: `{ "task_id": "<任务ID>" }`
   - `unarchive_task`: `{ "task_id": "<任务ID>" }`
   - `set_default_worker_mode`: `{ "mode": "turbo|auto|accept-edits|plan", "apply_to_existing_projects": true }`
   - `register_project`: `{ "name": "<简称>", "path": "<绝对路径>", "description": "<简介>", "default_mode": "turbo" }`
   - `list_projects`: `{}`
   - `list_tasks`: `{ "status": "可选", "project": "可选", "include_archived": false }`
5. **简洁中文回复**：
   - 2~5 行说清核心结论，绝不啰嗦。
   - 收到 `[系统事件自动回调]` 时，不要复述冗长日志，用 2~3 句人话总结：哪个项目/任务 + 干了什么或卡在哪 + 建议下一步动作。
"#;

pub fn prepare_master_workspace(mcp_url: &str) -> Result<PathBuf> {
    let ws = data_dir().join("master-workspace");
    let plugin_dir = ws
        .join(".agents")
        .join("plugins")
        .join("agent-teams-orchestrator");
    std::fs::create_dir_all(&plugin_dir)?;

    std::fs::write(ws.join("AGENTS.md"), MASTER_SYSTEM_RULES)?;
    std::fs::write(ws.join("GEMINI.md"), MASTER_SYSTEM_RULES)?;

    let plugin_json = json!({
        "name": "agent-teams-orchestrator",
        "version": "0.1.0",
        "description": "Local orchestrator control plane for Agent Teams"
    });
    std::fs::write(
        plugin_dir.join("plugin.json"),
        serde_json::to_string_pretty(&plugin_json)?,
    )?;

    let mcp_config = json!({
        "mcpServers": {
            "orchestrator": {
                "url": mcp_url
            }
        }
    });
    let cfg_path = plugin_dir.join("mcp_config.json");
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&mcp_config)?)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(ws)
}

fn build_live_state_prefix(orch: &Orchestrator) -> String {
    let settings = orch.db.load_settings().unwrap_or_default();
    let projects = orch.db.list_projects().unwrap_or_default();
    let tasks = orch.db.list_tasks(false).unwrap_or_default();

    let proj_json: Vec<Value> = projects
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "path": p.path,
                "desc": p.description,
                "default_mode": p.default_mode,
                "instructions": p.default_instructions
            })
        })
        .collect();

    let task_json: Vec<Value> = tasks
        .into_iter()
        .take(24)
        .map(|t| {
            json!({
                "id": t.id,
                "project": t.project_name,
                "title": t.title,
                "status": t.status,
                "mode": t.mode,
                "model": t.model,
                "isolation": t.isolation_type,
                "branch": t.branch_name,
                "latest": t.latest_step_text,
                "waiting": t.waiting_reason,
                "error": t.error_message
            })
        })
        .collect();

    format!(
        "<LIVE_WORKSPACE_STATE>\n{}\n</LIVE_WORKSPACE_STATE>\n\n",
        json!({
            "default_worker_mode": settings.default_worker_mode,
            "projects": proj_json,
            "active_tasks": task_json
        })
    )
}

pub struct PersistentMasterAcp {
    child: Child,
    pid: u32,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    ws: PathBuf,
    session_id: String,
    current_model: String,
    next_id: u64,
}

pub struct PromptOutcome {
    pub text: String,
}

pub struct PromptError {
    pub err: anyhow::Error,
    pub saw_tool_call: bool,
}

impl PersistentMasterAcp {
    pub async fn spawn(
        agy_path: &str,
        ws: PathBuf,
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
            session_id: String::new(),
            current_model: String::new(),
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
        let _ = self
            .rpc_simple(
                "session/load",
                json!({
                    "sessionId": sid,
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": []
                }),
            )
            .await?;
        self.session_id = sid.to_string();
        self.current_model.clear();
        if !target_model.trim().is_empty() {
            self.ensure_model(target_model).await?;
        }
        Ok(())
    }

    pub async fn new_session(&mut self, target_model: &str) -> Result<()> {
        let res = self
            .rpc_simple(
                "session/new",
                json!({
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": []
                }),
            )
            .await?;
        let sid = res
            .get("sessionId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("ACP session/new 未返回 sessionId"))?
            .to_string();
        self.session_id = sid;
        self.current_model.clear();
        if !target_model.trim().is_empty() {
            self.ensure_model(target_model).await?;
        }
        Ok(())
    }

    pub async fn ensure_model(&mut self, target_model: &str) -> Result<()> {
        let trimmed = target_model.trim();
        if trimmed.is_empty() || self.current_model == trimmed {
            return Ok(());
        }
        let _ = self
            .rpc_simple(
                "session/set_model",
                json!({
                    "sessionId": self.session_id,
                    "modelId": trimmed
                }),
            )
            .await?;
        self.current_model = trimmed.to_string();
        Ok(())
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
                        &format!("读取附件 {} 失败: {}", att.id, e),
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
            })?;

        let mut response_text = String::new();
        let mut saw_tool_call = false;
        let mut last_stream_emit = Instant::now() - Duration::from_secs(10);

        loop {
            let line_opt = match tokio::time::timeout(ACP_PROMPT_IDLE_TIMEOUT, self.stdout.next_line()).await {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => {
                    let _ = orch.app.emit(
                        "master-stream",
                        MasterStreamEvent {
                            active: false,
                            role: stream_role.to_string(),
                            text: String::new(),
                        },
                    );
                    return Err(PromptError {
                        err: anyhow!("读取总控输出流失败: {}", e),
                        saw_tool_call,
                    });
                }
                Err(_) => {
                    let _ = orch.app.emit(
                        "master-stream",
                        MasterStreamEvent {
                            active: false,
                            role: stream_role.to_string(),
                            text: String::new(),
                        },
                    );
                    return Err(PromptError {
                        err: anyhow!(
                            "总控大管家响应超过 {}s 无输出，已超时中止",
                            ACP_PROMPT_IDLE_TIMEOUT.as_secs()
                        ),
                        saw_tool_call,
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
                if !response_text.trim().is_empty() {
                    let _ = orch.app.emit(
                        "master-stream",
                        MasterStreamEvent {
                            active: true,
                            role: stream_role.to_string(),
                            text: response_text.clone(),
                        },
                    );
                }
                if let Some(err) = val.get("error") {
                    let _ = orch.app.emit(
                        "master-stream",
                        MasterStreamEvent {
                            active: false,
                            role: stream_role.to_string(),
                            text: String::new(),
                        },
                    );
                    return Err(PromptError {
                        err: anyhow!("总控推理失败: {}", err),
                        saw_tool_call,
                    });
                }
                let clean = response_text.trim().to_string();
                return Ok(PromptOutcome {
                    text: if clean.is_empty() {
                        "已处理完成。".to_string()
                    } else {
                        clean
                    },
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
                        "agent_message_chunk" => {
                            if let Some(delta) = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|t| t.as_str())
                            {
                                if !delta.is_empty() {
                                    response_text.push_str(delta);
                                    if last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE {
                                        last_stream_emit = Instant::now();
                                        let _ = orch.app.emit(
                                            "master-stream",
                                            MasterStreamEvent {
                                                active: true,
                                                role: stream_role.to_string(),
                                                text: response_text.clone(),
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        "tool_call" => {
                            saw_tool_call = true;
                            let title = update
                                .get("title")
                                .and_then(|v| v.as_str())
                                .unwrap_or("调度工具");
                            orch.emit_master_busy(true, &format!("总控正在执行 {}...", title));
                        }
                        _ => {}
                    }
                }
            }
        }

        let _ = orch.app.emit(
            "master-stream",
            MasterStreamEvent {
                active: false,
                role: stream_role.to_string(),
                text: String::new(),
            },
        );
        let detail = self.recent_stderr();
        let err = if detail.is_empty() {
            anyhow!("常驻总控连接已断开")
        } else {
            anyhow!("常驻总控连接已断开 ({})", detail)
        };
        Err(PromptError { err, saw_tool_call })
    }

    pub fn kill(&mut self) {
        kill_process_group(self.pid);
        let _ = self.child.start_kill();
    }
}

pub async fn prewarm_master(orch: &Orchestrator) -> Result<()> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Ok(());
    }
    let ws = prepare_master_workspace(&mcp_url)?;
    let settings = orch.db.load_settings().unwrap_or_default();
    let mut guard = orch.master_acp.lock().await;
    if guard.is_none() {
        let client = PersistentMasterAcp::spawn(
            &settings.agy_path,
            ws,
            &settings.master_model,
            settings.master_conversation_id.as_deref(),
        )
        .await?;
        orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
        let _ = orch
            .db
            .set_setting("master_conversation_id", client.session_id());
        *guard = Some(client);
    }
    Ok(())
}

pub async fn reset_warm_master(orch: &Orchestrator) -> Result<()> {
    let settings = orch.db.load_settings().unwrap_or_default();
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        if client.new_session(&settings.master_model).await.is_ok() {
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
        } else {
            client.kill();
            orch.master_acp_pid.store(0, Ordering::SeqCst);
            *guard = None;
        }
    }
    Ok(())
}

pub async fn sync_master_model(orch: &Orchestrator, model: &str) {
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        if client.ensure_model(model).await.is_err() {
            client.kill();
            orch.master_acp_pid.store(0, Ordering::SeqCst);
            *guard = None;
        }
    }
}

pub async fn run_master_turn(
    orch: &Orchestrator,
    prompt: &str,
    att_list: &[Attachment],
    is_system_callback: bool,
) -> Result<String> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Err(anyhow!("内置 MCP Server 尚未就绪"));
    }

    let ws = data_dir().join("master-workspace");
    if !ws.join("AGENTS.md").exists() {
        let _ = prepare_master_workspace(&mcp_url);
    }
    let settings = orch.db.load_settings().unwrap_or_default();

    let att_manifest = if att_list.is_empty() {
        String::new()
    } else {
        let lines = att_list
            .iter()
            .map(|a| format!("- attachment_id: `{}` | 文件名: {} ({})", a.id, a.file_name, a.mime_type))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "\n[用户本次消息附带了以下图片，你已可直接看到图像内容；若需转交给子 Agent，请在 dispatch_task / send_to_task 的 attachment_ids 中传入对应 ID]\n{}\n",
            lines
        )
    };

    let full_prompt = format!(
        "{}{}{}",
        build_live_state_prefix(orch),
        att_manifest,
        prompt
    );
    let stream_role = if is_system_callback {
        "system_event"
    } else {
        "assistant"
    };

    // Attempt 1 on warm persistent ACP process; only auto-retry once if NO tool_call occurred (idempotency!)
    for attempt in 0..2 {
        let mut guard = orch.master_acp.lock().await;
        if guard.is_none() {
            orch.emit_master_busy(true, "正在连接常驻总控引擎...");
            let fresh_settings = orch.db.load_settings().unwrap_or_default();
            let client = PersistentMasterAcp::spawn(
                &fresh_settings.agy_path,
                ws.clone(),
                &fresh_settings.master_model,
                fresh_settings.master_conversation_id.as_deref(),
            )
            .await?;
            orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
            *guard = Some(client);
        }

        if let Some(ref mut client) = *guard {
            if !settings.master_model.trim().is_empty() {
                let _ = client.ensure_model(&settings.master_model).await;
            }
            match client.prompt(orch, &full_prompt, att_list, stream_role).await {
                Ok(outcome) => return Ok(outcome.text),
                Err(pe) => {
                    client.kill();
                    orch.master_acp_pid.store(0, Ordering::SeqCst);
                    *guard = None;
                    if pe.saw_tool_call {
                        return Err(anyhow!(
                            "{}（注意：中断前已触发工具调用，为避免重复派发未自动重试，请查看右侧任务看板确认状态）",
                            pe.err
                        ));
                    }
                    if attempt == 1 {
                        return Err(pe.err);
                    }
                }
            }
        }
    }

    Err(anyhow!("总控未能完成响应"))
}
