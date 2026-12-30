//! Strictly isolated Worker Collaboration Plane (`/mcp/team/{token}/{team_id}/{task_id}`).
//! Exposes ONLY `team_roster`, `team_read`, and `team_post` — zero access to project or dispatch APIs.

use crate::orchestrator::Orchestrator;
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) fn team_worker_tool_definitions() -> Value {
    json!([
        {
            "name": "team_roster",
            "description": "查看当前协作小队的目标、剩余自动互唤轮次以及所有成员的角色名、引擎、仓库路径、工作目录和最新状态。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "team_read",
            "description": "读取协作小队共享留言板消息（默认增量读取上次之后的未读消息）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_seq": { "type": "integer", "description": "可选：只读取该序号之后的消息；传 0 读取全部历史" },
                    "limit": { "type": "integer", "description": "最多返回条数（默认 40）" }
                }
            }
        },
        {
            "name": "team_post",
            "description": "在协作小队共享留言板发言。使用 @成员名 点名队友时，系统会自动唤醒休眠中的队友继续处理。本轮目标完成收尾时可设 is_conclusion: true 提交结项结论。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "清晰简洁的协作消息，可在正文里用 @成员名 或 @all 提及队友" },
                    "mentions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：显式指定要唤醒的成员名列表"
                    },
                    "include_diff": { "type": "boolean", "description": "可选：设为 true 自动附带当前工作区的改动文件清单与精简 Diff 供审阅" },
                    "is_conclusion": { "type": "boolean", "description": "可选：设为 true 表示该消息为本轮小队的最终结项结论，将直接沉淀至小队「产出结论」面板" }
                },
                "required": ["content"]
            }
        }
    ])
}

pub(crate) fn execute_team_worker_tool(
    orch: &Arc<Orchestrator>,
    team_id: &str,
    worker_task_id: &str,
    tool_name: &str,
    args: &Value,
) -> anyhow::Result<String> {
    let task = orch
        .db
        .get_task(worker_task_id)?
        .ok_or_else(|| anyhow::anyhow!("未找到当前成员任务"))?;
    if task.team_id.as_deref() != Some(team_id) {
        return Err(anyhow::anyhow!("无权访问该协作小队"));
    }
    let team = orch
        .db
        .get_team(team_id)?
        .ok_or_else(|| anyhow::anyhow!("找不到协作小队: {}", team_id))?;
    if team.is_disbanded() {
        return Err(anyhow::anyhow!("该协作小队已解散，无法继续访问留言板或花名册"));
    }
    let sender_name = if task.member_name.trim().is_empty() {
        task.id.chars().take(8).collect::<String>()
    } else {
        task.member_name.clone()
    };

    match tool_name {
        "team_roster" => {
            let detail = orch.get_team_detail(team_id)?;
            let members: Vec<Value> = detail
                .members
                .iter()
                .map(|m| {
                    json!({
                        "member_name": m.member_name,
                        "is_self": m.id == worker_task_id,
                        "project": m.project_name,
                        "provider": m.provider,
                        "mode": m.mode,
                        "status": m.status,
                        "workdir": m.workdir,
                        "branch": m.branch_name,
                        "latest_step": m.latest_step_text,
                        "diff": format!("{} files (+{} -{})", m.diff_files_count, m.diff_additions, m.diff_deletions)
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&json!({
                "team_id": detail.team.id,
                "title": detail.team.title,
                "goal": detail.team.goal,
                "status": detail.team.status,
                "handoff_rounds_used": detail.team.handoff_rounds_used,
                "max_handoff_rounds": detail.team.max_handoff_rounds,
                "members": members
            }))?)
        }
        "team_read" => {
            let since_seq = match args.get("since_seq").and_then(|v| v.as_i64()) {
                Some(0) => None,
                Some(n) => Some(n),
                None => {
                    let cur = orch
                        .db
                        .get_task_last_read_team_seq(worker_task_id)
                        .unwrap_or(0);
                    if cur > 0 { Some(cur) } else { None }
                }
            };
            let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(40);
            let msgs = orch.db.list_team_messages(team_id, since_seq, limit)?;
            if let Some(max_seq) = msgs.iter().map(|m| m.seq).max() {
                let _ = orch
                    .db
                    .update_task_last_read_team_seq(worker_task_id, max_seq);
            }
            Ok(serde_json::to_string_pretty(&msgs)?)
        }
        "team_post" => {
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 content"))?;
            let mentions: Vec<String> = args
                .get("mentions")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let include_diff = args
                .get("include_diff")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let is_conclusion = args
                .get("is_conclusion")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let posted = orch.post_team_message_with_conclusion(
                team_id,
                Some(worker_task_id),
                &sender_name,
                &mentions,
                content,
                include_diff,
                &[],
                is_conclusion,
            )?;
            Ok(serde_json::to_string_pretty(&json!({
                "seq": posted.seq,
                "sender": posted.sender_name,
                "mentions": posted.mentions,
                "is_conclusion": posted.is_conclusion,
                "message": if posted.is_conclusion {
                    "已发布结项结论到团队留言板，并同步写入小队产出结论面板"
                } else {
                    "已发布到团队留言板，被 @提及的休眠队友将自动唤醒"
                }
            }))?)
        }
        other => Err(anyhow::anyhow!("未知团队协作工具: {}", other)),
    }
}

