use crate::i18n;
use crate::models::{normalize_mode, normalize_provider_id, DispatchTaskInput};
use crate::orchestrator::Orchestrator;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::net::TcpListener;
use uuid::Uuid;

#[derive(Clone)]
struct McpAppState {
    orch: Arc<Orchestrator>,
    secret: String,
}

pub async fn start_mcp_server(orch: Arc<Orchestrator>) -> anyhow::Result<String> {
    let secret = Uuid::new_v4().to_string();
    let state = McpAppState {
        orch,
        secret: secret.clone(),
    };

    let app = Router::new()
        .route("/mcp/{token}", post(handle_mcp_post))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let url = format!("http://127.0.0.1:{}/mcp/{}", port, secret);

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(url)
}

async fn handle_mcp_post(
    State(state): State<McpAppState>,
    Path(token): Path<String>,
    Json(req): Json<Value>,
) -> Response {
    if token != state.secret {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

    if method == "notifications/initialized" || id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    let req_id = id.unwrap_or(Value::Null);

    let result_val = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {
                "tools": {}
            },
            "serverInfo": {
                "name": "agent-teams-orchestrator",
                "version": "0.2.0"
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let orch = Arc::clone(&state.orch);
            let exec_res =
                tokio::task::spawn_blocking(move || execute_tool(&orch, &tool_name, &args)).await;
            match exec_res {
                Ok(Ok(text)) => Ok(json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": false
                })),
                Ok(Err(err)) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("错误: {}", err) }],
                    "isError": true
                })),
                Err(join_err) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("内部执行异常: {}", join_err) }],
                    "isError": true
                })),
            }
        }
        other => Err(format!("Unsupported method: {}", other)),
    };

    let body = match result_val {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": res
        }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": msg
            }
        }),
    };

    (StatusCode::OK, Json(body)).into_response()
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "scan_local_repos",
            "description": "扫描用户指定本地目录下包含 .git 的代码仓库（2 层深度，自动跳过隐藏目录和系统目录），方便发现并一键接入项目。若用户未指定具体目录，请先询问目标目录再调用。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root": { "type": "string", "description": "用户指定的要扫描的根目录路径，支持 ~" },
                    "max_depth": { "type": "integer", "description": "最大扫描层级（1~3，默认 2）" }
                }
            }
        },
        {
            "name": "list_projects",
            "description": "列出所有已接入项目（ID、名称、本地路径、可选备注、活跃任务数）。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "register_project",
            "description": "接入一个新的本地代码项目（只需 path，支持 ~；省略 name 时自动取目录名）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "项目本地路径（支持 ~）" },
                    "name": { "type": "string", "description": "可选简称，不填则用目录名" },
                    "note": { "type": "string", "description": "可选一句话备注（如前端/后端，非必填）" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "update_project",
            "description": "重命名已接入项目或更新一句话备注。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或名称" },
                    "name": { "type": "string", "description": "新的项目简称" },
                    "note": { "type": "string", "description": "一句话备注，传空字符串可清空" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "delete_project",
            "description": "从 Agent Teams 中移除一个已接入项目（不会删除本地磁盘源码，仅清理记录及关联 worktree）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或名称" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "get_settings",
            "description": "读取当前全局偏好配置与系统健康状态。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "update_settings",
            "description": "修改全局偏好设置（界面与总控语言、默认子 Agent CLI 引擎、默认权限模式、总控模型、子 Agent 默认模型、静默超时分钟数、桌面通知开关、外部 IDE 打开命令）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "language": { "type": "string", "enum": ["zh-CN", "en-US"], "description": "界面与总控回复语言" },
                    "default_worker_provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "子 Agent 默认 CLI 引擎" },
                    "master_provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "总控 CLI 引擎" },
                    "default_worker_mode": { "type": "string", "enum": ["turbo", "auto", "accept-edits", "plan"] },
                    "master_model": { "type": "string", "description": "总控模型 ID，传空字符串使用默认模型" },
                    "worker_model": { "type": "string", "description": "子 Agent 默认模型 ID，传空字符串跟随默认模型" },
                    "stall_timeout_minutes": { "type": "integer", "description": "静默超时提醒阈值（1~120 分钟）" },
                    "notifications_enabled": { "type": "boolean", "description": "macOS 桌面通知开关" },
                    "ide_command": { "type": "string", "description": "外部 IDE 命令，如 code、cursor 或 open -a Cursor" },
                    "max_concurrent_workers": { "type": "integer", "description": "最大并发子 Agent 数（1~16，默认 4）" }
                }
            }
        },
        {
            "name": "get_telemetry_summary",
            "description": "获取任务运行次数、成功率、Token 用量与耗时汇总（按项目/CLI 引擎/模型分组）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_ms": { "type": "integer", "description": "可选：只统计该 Unix 毫秒时间戳之后的运行记录" }
                }
            }
        },
        {
            "name": "export_diagnostics",
            "description": "一键导出自动脱敏的系统诊断包（Markdown + JSON），包含系统信息、数据库状态、遥测统计、CLI 健康度与最近日志。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "list_available_models",
            "description": "列出指定 CLI 引擎（默认 agy）支持的所有可用模型 ID 与可读名称。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选：指定 CLI 引擎，默认 agy" },
                    "force_refresh": { "type": "boolean", "description": "是否强制重新拉取，默认 false" }
                }
            }
        },
        {
            "name": "set_default_worker_mode",
            "description": "修改全局默认 Worker 权限模式（默认 turbo），可选同步更新所有已注册项目的默认模式。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["turbo", "auto", "accept-edits", "plan"], "description": "新的默认权限模式" },
                    "apply_to_existing_projects": { "type": "boolean", "description": "是否同时更新已有项目的默认权限模式，默认 true" }
                },
                "required": ["mode"]
            }
        },
        {
            "name": "dispatch_task",
            "description": "向指定项目派发一个子 Agent 任务。引擎会自动决定直接在主目录运行或新建隔离 git worktree。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或项目名称" },
                    "title": { "type": "string", "description": "简短清晰的任务标题（4~16字）" },
                    "prompt": { "type": "string", "description": "给子 Agent 的完整、清晰、可执行的任务说明与验收标准" },
                    "isolation": { "type": "string", "enum": ["auto", "direct", "worktree"], "description": "目录隔离策略，默认 auto" },
                    "mode": { "type": "string", "enum": ["turbo", "auto", "accept-edits", "plan"], "description": "可选权限模式。默认请省略以严格遵循用户全局默认权限；仅需降级为只读方案时可传 plan（后端会拦截超出用户默认上限的提权）" },
                    "model": { "type": "string", "description": "可选指定子 Agent 使用的模型 ID" },
                    "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选指定子 Agent 使用的 CLI 引擎，省略则使用全局默认" },
                    "attachment_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：透传用户附带的图片附件 ID 列表"
                    },
                    "depends_on": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：前置依赖任务 ID 列表（DAG 编排，所有前置任务 done 后自动接力执行）"
                    }
                },
                "required": ["project", "title", "prompt"]
            }
        },
        {
            "name": "resolve_approval",
            "description": "处理正在实时等待权限审批的子 Agent 请求（允许本次、本任务全部允许或拒绝）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "approval_id": { "type": "string", "description": "待审批请求 ID；若当前仅有 1 条待审批请求可省略" },
                    "decision": { "type": "string", "enum": ["allow_once", "allow_task", "deny"], "description": "审批决定：allow_once（仅允许本次）、allow_task（本任务全部允许）、deny（拒绝）" },
                    "reason": { "type": "string", "description": "可选拒绝原因" }
                },
                "required": ["decision"]
            }
        },
        {
            "name": "list_tasks",
            "description": "查看当前所有任务的状态、最新一步进展、分支与变更统计。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "project": { "type": "string" },
                    "include_archived": { "type": "boolean" }
                }
            }
        },
        {
            "name": "get_task_detail",
            "description": "获取单个任务的详细进展、最终输出摘要、报错信息与最近步骤。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "send_to_task",
            "description": "向指定任务对应的子 Agent 发送追问、补充要求或拍板决定，底层自动续跑并持久化新的权限模式。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "message": { "type": "string" },
                    "mode": { "type": "string", "enum": ["turbo", "auto", "accept-edits", "plan"], "description": "可选切换并持久化该任务的权限模式" },
                    "model": { "type": "string", "description": "可选切换并持久化该任务使用的模型 ID" },
                    "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选：将该任务无缝交接切换到另一个 CLI 引擎（agy/codex/claude）继续执行" },
                    "approve_permissions": { "type": "boolean", "description": "授权并跳过权限拦截继续执行" },
                    "attachment_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：透传用户附带的图片附件 ID 列表"
                    }
                },
                "required": ["task_id", "message"]
            }
        },
        {
            "name": "get_task_diff",
            "description": "获取指定任务当前的 Git 文件变更列表与精简 Diff。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "stop_task",
            "description": "中止一个正在运行中的子 Agent 任务。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "merge_task_worktree",
            "description": "将一个 Worktree 隔离任务的改动安全合并回项目主分支（自动检查主仓是否干净、遇冲突自动中止保护）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "cleanup_task_worktree",
            "description": "清理指定任务的隔离 Worktree 目录和临时分支并归档。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "delete_branch": { "type": "boolean", "description": "是否同时删除 agent/* 临时分支，默认 true" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "archive_task",
            "description": "将指定任务归档收进底部已归档列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "unarchive_task",
            "description": "取消指定任务的归档状态，还原回活跃列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "archive_completed_tasks",
            "description": "一键批量归档所有已完成的任务（可选按项目过滤）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "可选：只归档指定项目（ID 或名称）的已完成任务" }
                }
            }
        },
        {
            "name": "delete_task",
            "description": "永久删除指定任务记录（若是 worktree 任务会一并安全清理隔离目录与临时分支）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "open_diff_view",
            "description": "毫秒级直接计算并在界面弹出指定项目或任务的双栏代码 Diff 抽屉（绝不启动子 Agent）。支持工作区改动、最新提交 HEAD 或指定 commit。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "项目名称/ID 或 task_id（或前 6+ 位）" },
                    "scope": { "type": "string", "enum": ["auto", "working", "last_commit", "commit"], "description": "Diff 范围：auto（默认，优先工作区改动，干净则自动回退到最新提交 HEAD）、working、last_commit、commit" },
                    "commit_ref": { "type": "string", "description": "可选：查看指定 commit 时的提交哈希或 ref（如 HEAD~1）" }
                },
                "required": ["target"]
            }
        },
        {
            "name": "get_project_git_log",
            "description": "毫秒级获取指定项目的 Git 分支、未提交改动数和最近提交历史（绝不启动子 Agent），并自动展示可点击查看 Diff 的提交卡片。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或项目名称" },
                    "limit": { "type": "integer", "description": "返回的提交条数（1~50，默认 8）" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "open_in_ide",
            "description": "使用用户配置的外部 IDE 打开指定任务工作区或项目目录。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "task_id（或前 6+ 位）或项目名称/ID" }
                },
                "required": ["target"]
            }
        },
        {
            "name": "open_in_terminal",
            "description": "在系统 Terminal 中打开指定任务工作区或项目目录。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "task_id（或前 6+ 位）或项目名称/ID" }
                },
                "required": ["target"]
            }
        }
    ])
}

pub fn resolve_task_id_from_list(all_ids: &[String], raw: &str) -> anyhow::Result<String> {
    let q = raw.trim();
    if q.is_empty() {
        return Err(anyhow::anyhow!("task_id 不能为空"));
    }
    if all_ids.iter().any(|id| id == q) {
        return Ok(q.to_string());
    }
    if q.len() < 6 {
        return Err(anyhow::anyhow!(
            "task_id 前缀过短（至少需要 6 个字符或完整 ID）: {}",
            q
        ));
    }
    let matches: Vec<&String> = all_ids.iter().filter(|id| id.starts_with(q)).collect();
    match matches.len() {
        0 => Err(anyhow::anyhow!("找不到任务: {}", q)),
        1 => Ok(matches[0].clone()),
        n => Err(anyhow::anyhow!(
            "task_id 前缀 '{}' 匹配到 {} 个任务，存在歧义，请提供更长的 ID",
            q,
            n
        )),
    }
}

fn resolve_task_id(orch: &Orchestrator, id_or_prefix: &str) -> anyhow::Result<String> {
    let q = id_or_prefix.trim();
    if q.is_empty() {
        return Err(anyhow::anyhow!("task_id 不能为空"));
    }
    if let Some(t) = orch.db.get_task(q)? {
        return Ok(t.id);
    }
    let all: Vec<String> = orch
        .db
        .list_tasks(true)?
        .into_iter()
        .map(|t| t.id)
        .collect();
    resolve_task_id_from_list(&all, q)
}

fn parse_attachment_ids(args: &Value) -> Vec<String> {
    args.get("attachment_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .take(crate::attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect()
        })
        .unwrap_or_default()
}

fn execute_tool(orch: &Arc<Orchestrator>, name: &str, args: &Value) -> anyhow::Result<String> {
    match name {
        "scan_local_repos" => {
            let root = args.get("root").and_then(|v| v.as_str());
            let max_depth = args
                .get("max_depth")
                .and_then(|v| v.as_u64())
                .unwrap_or(2) as usize;
            let repos = orch.scan_local_repos(root, max_depth)?;
            orch.record_turn_ui_card(json!({
                "type": "repos",
                "root": root.unwrap_or("~"),
                "repos": repos
            }));
            Ok(serde_json::to_string_pretty(&repos)?)
        }
        "list_projects" => {
            let projects = orch.db.list_projects()?;
            let counts = orch.project_summary_map();
            let list: Vec<Value> = projects
                .into_iter()
                .map(|p| {
                    let active = counts.get(&p.id).copied().unwrap_or(0);
                    let mut obj = json!({
                        "id": p.id,
                        "name": p.name,
                        "path": p.path,
                        "active_tasks": active
                    });
                    if !p.description.trim().is_empty() {
                        obj["note"] = json!(p.description);
                    }
                    obj
                })
                .collect();
            orch.record_turn_ui_card(json!({ "type": "projects" }));
            Ok(serde_json::to_string_pretty(&list)?)
        }
        "register_project" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 path"))?
                .to_string();
            let note = args
                .get("note")
                .or_else(|| args.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let default_mode = orch
                .db
                .load_settings()
                .map(|s| s.default_worker_mode)
                .unwrap_or_else(|_| "turbo".to_string());
            let p = orch.register_project(
                None,
                name,
                path,
                note,
                default_mode,
                None,
                String::new(),
            )?;
            let mut out = json!({
                "id": p.id,
                "name": p.name,
                "path": p.path
            });
            if !p.description.trim().is_empty() {
                out["note"] = json!(p.description);
            }
            Ok(serde_json::to_string_pretty(&out)?)
        }
        "update_project" => {
            let proj_key = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?;
            let existing = orch
                .db
                .find_project_by_name_or_id(proj_key)?
                .ok_or_else(|| anyhow::anyhow!("找不到项目: {}", proj_key))?;
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(existing.name);
            let note = args
                .get("note")
                .or_else(|| args.get("description"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(existing.description);
            let updated = orch.register_project(
                Some(existing.id),
                name,
                existing.path,
                note,
                existing.default_mode,
                existing.init_script,
                existing.default_instructions,
            )?;
            let mut out = json!({
                "id": updated.id,
                "name": updated.name,
                "path": updated.path
            });
            if !updated.description.trim().is_empty() {
                out["note"] = json!(updated.description);
            }
            Ok(serde_json::to_string_pretty(&out)?)
        }
        "delete_project" => {
            let proj_key = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?;
            let existing = orch
                .db
                .find_project_by_name_or_id(proj_key)?
                .ok_or_else(|| anyhow::anyhow!("找不到项目: {}", proj_key))?;
            orch.delete_project(&existing.id)?;
            Ok(format!("已移除项目「{}」({})。", existing.name, existing.path))
        }
        "get_settings" => {
            let settings = orch.db.load_settings()?;
            let health = orch.check_health();
            orch.record_turn_ui_card(json!({ "type": "settings" }));
            Ok(serde_json::to_string_pretty(&json!({
                "settings": settings,
                "health": health
            }))?)
        }
        "update_settings" => {
            let mut settings = orch.db.load_settings()?;
            let prev_master_provider = normalize_provider_id(&settings.master_provider);
            let mut mode_changed = false;
            let mut master_model_changed: Option<String> = None;

            if let Some(lang) = args.get("language").and_then(|v| v.as_str()) {
                settings.language = i18n::normalize_locale(lang).as_code().to_string();
            }
            if let Some(p) = args
                .get("default_worker_provider")
                .or_else(|| args.get("provider"))
                .and_then(|v| v.as_str())
            {
                settings.default_worker_provider = normalize_provider_id(p);
            }
            if let Some(p) = args.get("master_provider").and_then(|v| v.as_str()) {
                settings.master_provider = normalize_provider_id(p);
            }
            if let Some(m) = args.get("default_worker_mode").and_then(|v| v.as_str()) {
                settings.default_worker_mode = normalize_mode(m).to_string();
                mode_changed = true;
            }
            if let Some(m) = args.get("master_model").and_then(|v| v.as_str()) {
                let trimmed = m.trim().to_string();
                if settings.master_model != trimmed {
                    settings.master_model = trimmed.clone();
                    master_model_changed = Some(trimmed);
                }
            }
            if let Some(m) = args.get("worker_model").and_then(|v| v.as_str()) {
                settings.worker_model = m.trim().to_string();
            }
            if let Some(mins) = args.get("stall_timeout_minutes").and_then(|v| v.as_i64()) {
                settings.stall_timeout_minutes = mins.clamp(1, 120);
            }
            if let Some(notif) = args.get("notifications_enabled").and_then(|v| v.as_bool()) {
                settings.notifications_enabled = notif;
            }
            if let Some(ide) = args.get("ide_command").and_then(|v| v.as_str()) {
                crate::orchestrator::parse_ide_command(ide)
                    .map_err(|e| anyhow::anyhow!(e))?;
                settings.ide_command = ide.trim().to_string();
            }
            if let Some(max_w) = args.get("max_concurrent_workers").and_then(|v| v.as_u64()) {
                settings.max_concurrent_workers = (max_w as usize).clamp(
                    crate::scheduler::MIN_CONCURRENCY,
                    crate::scheduler::MAX_CONCURRENCY,
                );
            }

            let saved = orch.update_settings(settings)?;
            if mode_changed {
                let apply_all = args
                    .get("apply_mode_to_projects")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if apply_all {
                    let _ = orch
                        .db
                        .update_all_projects_default_mode(&saved.default_worker_mode);
                    orch.emit_projects_changed();
                }
            }
            if prev_master_provider != normalize_provider_id(&saved.master_provider) {
                let orch_clone = Arc::clone(orch);
                tauri::async_runtime::spawn(async move {
                    crate::master::drop_warm_master(&orch_clone).await;
                });
            } else if let Some(new_master_model) = master_model_changed {
                let orch_clone = Arc::clone(orch);
                tauri::async_runtime::spawn(async move {
                    crate::master::sync_master_model(&orch_clone, &new_master_model).await;
                });
            }
            orch.record_turn_ui_card(json!({ "type": "settings" }));
            Ok(serde_json::to_string_pretty(&saved)?)
        }
        "get_telemetry_summary" => {
            let since_ms = args.get("since_ms").and_then(|v| v.as_i64());
            let summary = orch.get_telemetry_summary(since_ms)?;
            Ok(serde_json::to_string_pretty(&summary)?)
        }
        "export_diagnostics" => {
            let result = orch.export_diagnostics()?;
            Ok(serde_json::to_string_pretty(&json!({
                "markdown_path": result.markdown_path,
                "json_path": result.json_path,
                "schema_version": result.bundle.database.schema_version,
                "total_runs": result.bundle.telemetry.total_runs,
                "total_tokens": result.bundle.telemetry.total_tokens,
                "recent_logs_count": result.bundle.recent_logs.len()
            }))?)
        }
        "list_available_models" => {
            let force = args
                .get("force_refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let provider = args.get("provider").and_then(|v| v.as_str());
            let models = orch.list_models_for_provider(provider, force);
            Ok(serde_json::to_string_pretty(&models)?)
        }
        "set_default_worker_mode" => {
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .map(normalize_mode)
                .ok_or_else(|| anyhow::anyhow!("缺少 mode"))?;
            let apply_all = args
                .get("apply_to_existing_projects")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let settings = orch.set_default_worker_mode(mode, apply_all)?;
            orch.record_turn_ui_card(json!({ "type": "settings" }));
            Ok(serde_json::to_string_pretty(&json!({
                "default_worker_mode": settings.default_worker_mode,
                "applied_to_existing_projects": apply_all
            }))?)
        }
        "dispatch_task" => {
            let project = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?
                .to_string();
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 title"))?
                .to_string();
            let prompt = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 prompt"))?
                .to_string();
            let isolation = args
                .get("isolation")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .map(|s| normalize_mode(s).to_string());
            let model = args
                .get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let provider = args
                .get("provider")
                .and_then(|v| v.as_str())
                .map(normalize_provider_id);
            let attachment_ids = parse_attachment_ids(args);
            let raw_deps: Vec<String> = args
                .get("depends_on")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let mut depends_on = Vec::with_capacity(raw_deps.len());
            for raw_dep in raw_deps {
                depends_on.push(resolve_task_id(orch, &raw_dep)?);
            }

            let task = orch.dispatch_task(DispatchTaskInput {
                project_id: project,
                title,
                prompt,
                isolation,
                mode,
                model,
                provider,
                attachment_ids,
                depends_on,
                allow_mode_escalation: false,
            })?;
            orch.record_turn_touched_task(&task.id);
            Ok(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "provider": task.provider,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "workdir": task.workdir,
                "mode": task.mode
            }))?)
        }
        "resolve_approval" => {
            let decision = args
                .get("decision")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 decision"))?;
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let approval_id = if let Some(id) = args
                .get("approval_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                id.to_string()
            } else {
                let pending = orch.list_pending_approvals();
                if pending.len() == 1 {
                    pending[0].approval_id.clone()
                } else if pending.is_empty() {
                    return Err(anyhow::anyhow!("当前没有等待审批的权限请求"));
                } else {
                    return Err(anyhow::anyhow!(
                        "当前有 {} 条待审批请求，请明确指定 approval_id",
                        pending.len()
                    ));
                }
            };
            let resolved = orch.resolve_approval(&approval_id, decision, reason)?;
            let action_label = match decision {
                "allow_task" => "已允许本次及本任务后续权限",
                "allow_once" => "已允许本次操作",
                _ => "已拒绝本次操作",
            };
            Ok(format!(
                "{}：任务《{}》（{}）— {}",
                action_label, resolved.task_title, resolved.project_name, resolved.title
            ))
        }
        "list_tasks" => {
            let include_archived = args
                .get("include_archived")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let status_filter = args.get("status").and_then(|v| v.as_str());
            let project_filter = args.get("project").and_then(|v| v.as_str());

            let tasks = orch.db.list_tasks(include_archived)?;
            let filtered: Vec<Value> = tasks
                .into_iter()
                .filter(|t| {
                    if let Some(st) = status_filter {
                        if t.status != st {
                            return false;
                        }
                    }
                    if let Some(pf) = project_filter {
                        if t.project_id != pf && !t.project_name.eq_ignore_ascii_case(pf) {
                            return false;
                        }
                    }
                    true
                })
                .map(|t| {
                    json!({
                        "task_id": t.id,
                        "project": t.project_name,
                        "title": t.title,
                        "status": t.status,
                        "mode": t.mode,
                        "provider": t.provider,
                        "isolation_type": t.isolation_type,
                        "branch_name": t.branch_name,
                        "latest_step": t.latest_step_text,
                        "waiting_reason": t.waiting_reason,
                        "error_message": t.error_message,
                        "diff": format!("{} files (+{} -{})", t.diff_files_count, t.diff_additions, t.diff_deletions)
                    })
                })
                .collect();
            let mut task_card = json!({
                "type": "tasks",
                "filter": status_filter.unwrap_or(if include_archived { "all" } else { "active" })
            });
            if let Some(pf) = project_filter {
                task_card["project"] = json!(pf);
            }
            orch.record_turn_ui_card(task_card);
            Ok(serde_json::to_string_pretty(&filtered)?)
        }
        "get_task_detail" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.record_turn_touched_task(&task_id);
            let task = orch
                .db
                .get_task(&task_id)?
                .ok_or_else(|| anyhow::anyhow!("找不到任务"))?;
            let events = orch.db.list_task_events(&task_id, 16)?;
            let recent_steps: Vec<String> = events
                .into_iter()
                .map(|e| {
                    format!(
                        "[{}] {}",
                        e.event_type,
                        e.content.chars().take(320).collect::<String>()
                    )
                })
                .collect();
            Ok(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
                "provider": task.provider,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "workdir": task.workdir,
                "latest_step": task.latest_step_text,
                "waiting_reason": task.waiting_reason,
                "error_message": task.error_message,
                "final_summary": task.final_summary,
                "recent_steps": recent_steps
            }))?)
        }
        "send_to_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let message = args
                .get("message")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 message"))?
                .to_string();
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .map(|s| normalize_mode(s).to_string());
            let model = args
                .get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let provider = args
                .get("provider")
                .and_then(|v| v.as_str())
                .map(normalize_provider_id);
            let approve = args
                .get("approve_permissions")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let attachment_ids = parse_attachment_ids(args);
            let task = orch.send_to_task(
                &task_id,
                message,
                mode,
                model,
                provider,
                approve,
                attachment_ids,
            )?;
            orch.record_turn_touched_task(&task.id);
            Ok(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
                "provider": task.provider,
                "message": "已向子 Agent 发送指令并恢复执行"
            }))?)
        }
        "get_task_diff" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.record_turn_touched_task(&task_id);
            let diff = orch.get_task_diff(&task_id)?;
            let task_opt = orch.db.get_task(&task_id).ok().flatten();
            let files_preview: Vec<Value> = diff
                .files
                .iter()
                .take(8)
                .map(|f| {
                    json!({
                        "path": f.path,
                        "status": f.status,
                        "additions": f.additions,
                        "deletions": f.deletions
                    })
                })
                .collect();
            orch.record_turn_ui_card(json!({
                "type": "diff",
                "taskId": task_id,
                "taskTitle": task_opt.as_ref().map(|t| t.title.clone()),
                "projectId": task_opt.as_ref().map(|t| t.project_id.clone()),
                "projectName": task_opt.as_ref().map(|t| t.project_name.clone()),
                "projectPath": task_opt.as_ref().map(|t| t.workdir.clone()),
                "scope": "working",
                "branch": diff.branch,
                "isGitRepo": diff.is_git_repo,
                "filesCount": diff.files.len(),
                "additions": diff.total_additions,
                "deletions": diff.total_deletions,
                "files": files_preview
            }));
            let preview_diff: String = diff.raw_diff.chars().take(6000).collect();
            Ok(serde_json::to_string_pretty(&json!({
                "branch": diff.branch,
                "files": diff.files,
                "total_additions": diff.total_additions,
                "total_deletions": diff.total_deletions,
                "diff_preview": preview_diff
            }))?)
        }
        "open_diff_view" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 target"))?
                .trim();
            let scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .unwrap_or("auto");
            let commit_ref = args
                .get("commit_ref")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());

            if let Ok(tid) = resolve_task_id(orch, target) {
                orch.record_turn_touched_task(&tid);
                let task = orch
                    .db
                    .get_task(&tid)?
                    .ok_or_else(|| anyhow::anyhow!("找不到任务: {}", tid))?;

                let (diff, resolved_scope, resolved_ref, commit_subject) =
                    if commit_ref.is_some()
                        || matches!(
                            scope.trim().to_ascii_lowercase().as_str(),
                            "last_commit" | "head" | "commit"
                        )
                    {
                        crate::git::get_project_diff(&task.workdir, scope, commit_ref)?
                    } else {
                        let d = orch.get_task_diff(&tid)?;
                        (
                            d,
                            "working".to_string(),
                            None,
                            Some(format!("任务: {}", task.title)),
                        )
                    };

                let resp = crate::models::ProjectDiffResponse {
                    project_id: task.project_id.clone(),
                    project_name: task.project_name.clone(),
                    project_path: task.workdir.clone(),
                    scope: resolved_scope.clone(),
                    commit_ref: resolved_ref.clone(),
                    commit_subject: commit_subject.clone(),
                    diff: diff.clone(),
                };
                let mut payload = serde_json::to_value(&resp)?;
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("taskId".to_string(), json!(task.id));
                    obj.insert("taskTitle".to_string(), json!(task.title));
                }
                orch.emit_ui_action("open_diff", payload);

                let files_preview: Vec<Value> = diff
                    .files
                    .iter()
                    .take(8)
                    .map(|f| {
                        json!({
                            "path": f.path,
                            "status": f.status,
                            "additions": f.additions,
                            "deletions": f.deletions
                        })
                    })
                    .collect();
                orch.record_turn_ui_card(json!({
                    "type": "diff",
                    "taskId": task.id,
                    "taskTitle": task.title,
                    "projectId": task.project_id,
                    "projectName": task.project_name,
                    "projectPath": task.workdir,
                    "scope": resolved_scope,
                    "commitRef": resolved_ref,
                    "commitSubject": commit_subject,
                    "branch": diff.branch,
                    "isGitRepo": diff.is_git_repo,
                    "filesCount": diff.files.len(),
                    "additions": diff.total_additions,
                    "deletions": diff.total_deletions,
                    "files": files_preview
                }));

                let preview_diff: String = diff.raw_diff.chars().take(4000).collect();
                Ok(serde_json::to_string_pretty(&json!({
                    "opened": true,
                    "task_id": task.id,
                    "project": task.project_name,
                    "scope": resolved_scope,
                    "commit_ref": resolved_ref,
                    "commit_subject": commit_subject,
                    "branch": diff.branch,
                    "files_count": diff.files.len(),
                    "total_additions": diff.total_additions,
                    "total_deletions": diff.total_deletions,
                    "files": files_preview,
                    "diff_preview": preview_diff
                }))?)
            } else if let Some(proj) = orch.db.find_project_by_name_or_id(target)? {
                let resp = orch.get_project_diff(&proj.id, scope, commit_ref)?;
                orch.emit_ui_action("open_diff", serde_json::to_value(&resp)?);

                let files_preview: Vec<Value> = resp
                    .diff
                    .files
                    .iter()
                    .take(8)
                    .map(|f| {
                        json!({
                            "path": f.path,
                            "status": f.status,
                            "additions": f.additions,
                            "deletions": f.deletions
                        })
                    })
                    .collect();
                orch.record_turn_ui_card(json!({
                    "type": "diff",
                    "projectId": resp.project_id,
                    "projectName": resp.project_name,
                    "projectPath": resp.project_path,
                    "scope": resp.scope,
                    "commitRef": resp.commit_ref,
                    "commitSubject": resp.commit_subject,
                    "branch": resp.diff.branch,
                    "isGitRepo": resp.diff.is_git_repo,
                    "filesCount": resp.diff.files.len(),
                    "additions": resp.diff.total_additions,
                    "deletions": resp.diff.total_deletions,
                    "files": files_preview
                }));

                let preview_diff: String = resp.diff.raw_diff.chars().take(4000).collect();
                Ok(serde_json::to_string_pretty(&json!({
                    "opened": true,
                    "project_id": resp.project_id,
                    "project": resp.project_name,
                    "scope": resp.scope,
                    "commit_ref": resp.commit_ref,
                    "commit_subject": resp.commit_subject,
                    "branch": resp.diff.branch,
                    "is_git_repo": resp.diff.is_git_repo,
                    "files_count": resp.diff.files.len(),
                    "total_additions": resp.diff.total_additions,
                    "total_deletions": resp.diff.total_deletions,
                    "files": files_preview,
                    "diff_preview": preview_diff
                }))?)
            } else {
                Err(anyhow::anyhow!("找不到匹配的项目或任务: {}", target))
            }
        }
        "get_project_git_log" => {
            let project_key = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(8) as usize;
            let log = orch.get_project_git_log(project_key, limit)?;
            orch.record_turn_ui_card(json!({
                "type": "git_log",
                "projectId": log.project_id,
                "projectName": log.project_name,
                "projectPath": log.project_path,
                "branch": log.branch,
                "isGitRepo": log.is_git_repo,
                "dirtyFilesCount": log.dirty_files_count,
                "commits": log.commits
            }));
            Ok(serde_json::to_string_pretty(&log)?)
        }
        "stop_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.stop_task(&task_id)?;
            orch.record_turn_touched_task(&task_id);
            Ok(format!("任务 {} 已停止。", task_id))
        }
        "merge_task_worktree" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let res = orch.merge_task_worktree(&task_id)?;
            orch.record_turn_touched_task(&task_id);
            Ok(serde_json::to_string_pretty(&res)?)
        }
        "cleanup_task_worktree" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let del_br = args
                .get("delete_branch")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let msg = orch.cleanup_task_worktree(&task_id, del_br)?;
            Ok(msg)
        }
        "archive_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.archive_task(&task_id)?;
            Ok(format!("任务 {} 已归档。", task_id))
        }
        "unarchive_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.unarchive_task(&task_id)?;
            Ok(format!("任务 {} 已取消归档。", task_id))
        }
        "archive_completed_tasks" => {
            let project_filter = args.get("project").and_then(|v| v.as_str());
            let tasks = orch.db.list_tasks(false)?;
            let mut archived_ids = Vec::new();
            for t in tasks {
                if t.status != "done" {
                    continue;
                }
                if let Some(pf) = project_filter {
                    if t.project_id != pf && !t.project_name.eq_ignore_ascii_case(pf) {
                        continue;
                    }
                }
                if orch.archive_task(&t.id).is_ok() {
                    archived_ids.push(t.id);
                }
            }
            Ok(serde_json::to_string_pretty(&json!({
                "archived_count": archived_ids.len(),
                "task_ids": archived_ids
            }))?)
        }
        "delete_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.delete_task(&task_id)?;
            Ok(format!("已永久删除任务 {}。", task_id))
        }
        "open_in_ide" | "open_in_terminal" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 target"))?
                .trim();
            let resolved_path = if let Ok(tid) = resolve_task_id(orch, target) {
                orch.record_turn_touched_task(&tid);
                orch.db
                    .get_task(&tid)?
                    .ok_or_else(|| anyhow::anyhow!("找不到任务"))?
                    .workdir
            } else if let Some(proj) = orch.db.find_project_by_name_or_id(target)? {
                proj.path
            } else {
                return Err(anyhow::anyhow!("找不到匹配的任务或项目: {}", target));
            };
            if name == "open_in_ide" {
                orch.open_path_in_ide(&resolved_path)?;
                Ok(format!("已在外部 IDE 中打开：{}", resolved_path))
            } else {
                orch.open_path_in_terminal(&resolved_path)?;
                Ok(format!("已在系统终端中打开：{}", resolved_path))
            }
        }
        other => Err(anyhow::anyhow!("未知工具: {}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_task_id_prevents_empty_short_and_ambiguous_matches() {
        let ids = vec![
            "abcdef12-0000-0000-0000-000000000001".to_string(),
            "abcdef12-0000-0000-0000-000000000002".to_string(),
            "99887766-1111-2222-3333-444444444444".to_string(),
        ];

        // Empty or short prefixes must fail
        assert!(resolve_task_id_from_list(&ids, "").is_err());
        assert!(resolve_task_id_from_list(&ids, "   ").is_err());
        assert!(resolve_task_id_from_list(&ids, "9988").is_err());

        // Ambiguous prefix must fail
        assert!(resolve_task_id_from_list(&ids, "abcdef12").is_err());

        // Unique prefix (>= 6 chars) and exact match succeed
        assert_eq!(
            resolve_task_id_from_list(&ids, "998877").unwrap(),
            "99887766-1111-2222-3333-444444444444"
        );
        assert_eq!(
            resolve_task_id_from_list(&ids, "abcdef12-0000-0000-0000-000000000002").unwrap(),
            "abcdef12-0000-0000-0000-000000000002"
        );
    }
}
