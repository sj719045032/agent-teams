use crate::models::{normalize_mode, DispatchTaskInput};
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
            "name": "list_projects",
            "description": "列出所有已注册的项目（ID、名称、路径、简介、默认权限模式、当前活跃任务数）。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "register_project",
            "description": "注册一个新的本地代码项目。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "项目简称" },
                    "path": { "type": "string", "description": "项目本地绝对路径" },
                    "description": { "type": "string", "description": "项目简短说明（可选）" },
                    "default_mode": { "type": "string", "enum": ["turbo", "auto", "accept-edits", "plan"], "description": "默认权限模式，默认 turbo" }
                },
                "required": ["name", "path"]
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
                    "mode": { "type": "string", "enum": ["turbo", "auto", "accept-edits", "plan"], "description": "权限模式，省略则用项目/全局默认值（默认 turbo）" },
                    "model": { "type": "string", "description": "可选指定子 Agent 使用的模型 ID" },
                    "attachment_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：透传用户附带的图片附件 ID 列表"
                    }
                },
                "required": ["project", "title", "prompt"]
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
            "description": "取消指定任务的归档状态，还原回主看板。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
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

fn execute_tool(orch: &Orchestrator, name: &str, args: &Value) -> anyhow::Result<String> {
    match name {
        "list_projects" => {
            let projects = orch.db.list_projects()?;
            let counts = orch.project_summary_map();
            let list: Vec<Value> = projects
                .into_iter()
                .map(|p| {
                    let active = counts.get(&p.id).copied().unwrap_or(0);
                    json!({
                        "id": p.id,
                        "name": p.name,
                        "path": p.path,
                        "description": p.description,
                        "default_mode": p.default_mode,
                        "active_tasks": active
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&list)?)
        }
        "register_project" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 name"))?
                .to_string();
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 path"))?
                .to_string();
            let description = args
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let default_mode = args
                .get("default_mode")
                .and_then(|v| v.as_str())
                .map(normalize_mode)
                .unwrap_or("turbo")
                .to_string();
            let p = orch.register_project(None, name, path, description, default_mode, None, String::new())?;
            Ok(serde_json::to_string_pretty(&p)?)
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
            let attachment_ids = parse_attachment_ids(args);

            let task = orch.dispatch_task(DispatchTaskInput {
                project_id: project,
                title,
                prompt,
                isolation,
                mode,
                model,
                attachment_ids,
            })?;
            Ok(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "workdir": task.workdir,
                "mode": task.mode
            }))?)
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
                        "isolation_type": t.isolation_type,
                        "branch_name": t.branch_name,
                        "latest_step": t.latest_step_text,
                        "waiting_reason": t.waiting_reason,
                        "error_message": t.error_message,
                        "diff": format!("{} files (+{} -{})", t.diff_files_count, t.diff_additions, t.diff_deletions)
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&filtered)?)
        }
        "get_task_detail" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let task = orch
                .db
                .get_task(&task_id)?
                .ok_or_else(|| anyhow::anyhow!("找不到任务"))?;
            let events = orch.db.list_task_events(&task_id, 12)?;
            let recent_steps: Vec<String> = events
                .into_iter()
                .map(|e| {
                    format!(
                        "[{}] {}",
                        e.event_type,
                        e.content.chars().take(180).collect::<String>()
                    )
                })
                .collect();
            Ok(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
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
            let approve = args
                .get("approve_permissions")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let attachment_ids = parse_attachment_ids(args);
            let task = orch.send_to_task(&task_id, message, mode, model, approve, attachment_ids)?;
            Ok(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
                "message": "已向子 Agent 发送指令并恢复执行"
            }))?)
        }
        "get_task_diff" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let diff = orch.get_task_diff(&task_id)?;
            let preview_diff: String = diff.raw_diff.chars().take(6000).collect();
            Ok(serde_json::to_string_pretty(&json!({
                "branch": diff.branch,
                "files": diff.files,
                "total_additions": diff.total_additions,
                "total_deletions": diff.total_deletions,
                "diff_preview": preview_diff
            }))?)
        }
        "stop_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.stop_task(&task_id)?;
            Ok(format!("任务 {} 已停止。", task_id))
        }
        "merge_task_worktree" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let res = orch.merge_task_worktree(&task_id)?;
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
            Ok(format!("任务 {} 已取消归档并还原到主看板。", task_id))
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
