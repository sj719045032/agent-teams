use crate::orchestrator::Orchestrator;
use crate::worker::enriched_path_env;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use tauri::Emitter;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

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
   - `dispatch_task`: `{ "project": "<项目ID或名称>", "title": "<4~16字标题>", "prompt": "<完整可执行指令>", "isolation": "auto|direct|worktree", "mode": "turbo|auto|accept-edits|plan", "model": "<可选模型ID>" }`
   - `send_to_task`: `{ "task_id": "<任务ID>", "message": "<转达指令>", "mode": "turbo|auto|accept-edits|plan", "model": "<可选模型ID>", "approve_permissions": true|false }`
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
    let ws = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".agent-teams")
        .join("master-workspace");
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
    std::fs::write(
        plugin_dir.join("mcp_config.json"),
        serde_json::to_string_pretty(&mcp_config)?,
    )?;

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
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    ws: PathBuf,
    session_id: String,
    current_model: String,
    next_id: u64,
}

impl PersistentMasterAcp {
    pub async fn spawn(agy_path: &str, ws: PathBuf, target_model: &str) -> Result<Self> {
        let mut child = Command::new(agy_path)
            .current_dir(&ws)
            .env("PATH", enriched_path_env())
            .arg("acp")
            .arg("--dangerously-skip-permissions")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| anyhow!("无法启动常驻 agy acp ({}): {}", agy_path, e))?;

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

        let mut client = Self {
            child,
            stdin,
            stdout,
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

        // 2. session/new
        client.new_session(target_model).await?;

        Ok(client)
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
        Err(anyhow!("ACP 进程在 {} 期间意外退出", method))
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
        stream_role: &str,
    ) -> Result<String> {
        let id = self
            .send_rpc(
                "session/prompt",
                json!({
                    "sessionId": self.session_id,
                    "prompt": [{ "type": "text", "text": full_prompt }]
                }),
            )
            .await?;

        let mut response_text = String::new();

        while let Some(line) = self.stdout.next_line().await? {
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
                let _ = orch.app.emit(
                    "master-stream",
                    MasterStreamEvent {
                        active: false,
                        role: stream_role.to_string(),
                        text: String::new(),
                    },
                );
                if let Some(err) = val.get("error") {
                    return Err(anyhow!("总控推理失败: {}", err));
                }
                let clean = response_text.trim().to_string();
                return Ok(if clean.is_empty() {
                    "已处理完成。".to_string()
                } else {
                    clean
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
                        "tool_call" => {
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
        Err(anyhow!("常驻总控连接已断开"))
    }

    pub fn kill(&mut self) {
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
        let client = PersistentMasterAcp::spawn(&settings.agy_path, ws, &settings.master_model).await?;
        *guard = Some(client);
    }
    Ok(())
}

pub async fn reset_warm_master(orch: &Orchestrator) -> Result<()> {
    let settings = orch.db.load_settings().unwrap_or_default();
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        if client.new_session(&settings.master_model).await.is_err() {
            client.kill();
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
            *guard = None;
        }
    }
}

pub async fn run_master_turn(
    orch: &Orchestrator,
    prompt: &str,
    is_system_callback: bool,
) -> Result<String> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Err(anyhow!("内置 MCP Server 尚未就绪"));
    }

    let ws = prepare_master_workspace(&mcp_url)?;
    let settings = orch.db.load_settings().unwrap_or_default();
    let full_prompt = format!("{}{}", build_live_state_prefix(orch), prompt);
    let stream_role = if is_system_callback {
        "system_event"
    } else {
        "assistant"
    };

    // Attempt 1 on warm persistent ACP process; if dead/EOF, respawn once and retry cleanly
    for attempt in 0..2 {
        let mut guard = orch.master_acp.lock().await;
        if guard.is_none() {
            orch.emit_master_busy(true, "正在连接常驻总控引擎...");
            let client =
                PersistentMasterAcp::spawn(&settings.agy_path, ws.clone(), &settings.master_model)
                    .await?;
            *guard = Some(client);
        }

        if let Some(ref mut client) = *guard {
            if !settings.master_model.trim().is_empty() {
                let _ = client.ensure_model(&settings.master_model).await;
            }
            match client.prompt(orch, &full_prompt, stream_role).await {
                Ok(text) => return Ok(text),
                Err(e) => {
                    client.kill();
                    *guard = None;
                    if attempt == 1 {
                        return Err(e);
                    }
                }
            }
        }
    }

    Err(anyhow!("总控未能完成响应"))
}
