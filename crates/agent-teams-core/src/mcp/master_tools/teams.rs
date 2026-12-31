//! Master MCP handlers for Agent Team creation, inspection, messaging, and safe disbandment.

use crate::mcp::result::ToolExecResult;
use crate::models::{
    normalize_provider_id, CreateTeamInput, CreateTeamMemberInput, WorkspaceAccessMode,
};
use crate::orchestrator::Orchestrator;
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn execute(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "create_team" => {
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 title"))?
                .to_string();
            let goal = args
                .get("goal")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let raw_team_project = args
                .get("project")
                .or_else(|| args.get("project_id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let max_handoff_rounds = args.get("max_handoff_rounds").and_then(|v| v.as_i64());
            let team_context_from_task_ids: Vec<String> = args
                .get("context_from_task_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let team_depends_on: Vec<String> = args
                .get("depends_on")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let raw_members = args
                .get("members")
                .and_then(|v| v.as_array())
                .ok_or_else(|| anyhow::anyhow!("缺少 members 成员列表"))?;
            let mut members = Vec::with_capacity(raw_members.len());
            for item in raw_members {
                let member_name = item
                    .get("member_name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("成员缺少 member_name"))?
                    .to_string();
                let project = item
                    .get("project")
                    .or_else(|| item.get("project_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let prompt = item
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("成员 {} 缺少 prompt", member_name))?
                    .to_string();
                let title_opt = item.get("title").and_then(|v| v.as_str()).map(str::to_string);
                let provider = item
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .map(normalize_provider_id);
                let model = item.get("model").and_then(|v| v.as_str()).map(str::to_string);
                let isolation = item
                    .get("isolation")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let share_workdir_with = item
                    .get("share_workdir_with")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let access_mode = item
                    .get("access_mode")
                    .and_then(|v| v.as_str())
                    .map(WorkspaceAccessMode::parse)
                    .unwrap_or(WorkspaceAccessMode::ReadWrite);
                let mount_members: Vec<String> = item
                    .get("mount_members")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let native_team = item
                    .get("native_team")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let start_immediately = item
                    .get("start_immediately")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let depends_on_members: Vec<String> = item
                    .get("depends_on_members")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let member_context_from_task_ids: Vec<String> = item
                    .get("context_from_task_ids")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                            .filter(|s| !s.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();

                members.push(CreateTeamMemberInput {
                    member_name,
                    project,
                    title: title_opt,
                    prompt,
                    provider,
                    model,
                    isolation,
                    share_workdir_with,
                    access_mode,
                    mount_members,
                    native_team,
                    start_immediately,
                    depends_on_members,
                    context_from_task_ids: member_context_from_task_ids,
                });
            }

            let continuation_goal = args
                .get("continuation_goal")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let workflow_run_id = args
                .get("workflow_run_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let workflow_step_id = args
                .get("workflow_step_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let (backlog_item_id, backlog_project_id) = match args
                .get("backlog_item_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw_bl) => {
                    let bl_id = orch.backlog_service.resolve_item_id(raw_bl)?;
                    let bl_proj = orch
                        .db
                        .get_backlog_item(&bl_id)?
                        .map(|b| b.project_id)
                        .filter(|p| !p.trim().is_empty());
                    (Some(bl_id), bl_proj)
                }
                None => (None, None),
            };
            let workflow_project_id = match workflow_run_id.as_deref() {
                Some(wf_id) => orch
                    .db
                    .get_workflow_run(wf_id)?
                    .map(|r| r.project_id)
                    .filter(|p| !p.trim().is_empty()),
                None => None,
            };
            let team_project = match (raw_team_project, backlog_project_id, workflow_project_id) {
                (Some(explicit), Some(bl_proj), _)
                    if crate::db::Database::is_explicit_general_workspace_alias(&explicit)
                        && !crate::models::is_builtin_workspace_id(&bl_proj) =>
                {
                    return Err(anyhow::anyhow!(
                        "关联待办项属于具体代码仓库项目，禁止将小队绑定到 General 通用工作区"
                    ));
                }
                (Some(explicit), _, _) => Some(explicit),
                (None, Some(bl_proj), _) => Some(bl_proj),
                (None, None, Some(wf_proj)) => Some(wf_proj),
                (None, None, None) => None,
            };
            let detail = orch.create_team(CreateTeamInput {
                title,
                goal,
                project: team_project,
                max_handoff_rounds,
                context_from_task_ids: team_context_from_task_ids.clone(),
                depends_on: team_depends_on.clone(),
                workflow_run_id: workflow_run_id.clone(),
                workflow_step_id,
                members,
            })?;
            let team_entity_id = format!("team:{}", detail.team.id);
            let linked_backlog_item_id = if let Some(ref bl_id) = backlog_item_id {
                Some(
                    orch.backlog_service
                        .link_execution_and_start(
                            bl_id,
                            None,
                            Some(&detail.team.id),
                            workflow_run_id.as_deref(),
                        )?
                        .id,
                )
            } else {
                None
            };
            if let Some(goal_text) = continuation_goal {
                let session_key = orch.active_master_session_key();
                orch.continuation.register_continuation_intent(
                    &session_key,
                    vec![team_entity_id.clone()],
                    goal_text,
                );
                orch.emit_continuations_changed();
            }
            let res = ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "team_id": detail.team.id,
                "title": detail.team.title,
                "status": detail.team.status,
                "max_handoff_rounds": detail.team.max_handoff_rounds,
                "linked_backlog_item_id": linked_backlog_item_id,
                "context_from_task_ids": team_context_from_task_ids,
                "depends_on": team_depends_on,
                "members": detail.members.iter().map(|m| json!({
                    "task_id": m.id,
                    "member_name": m.member_name,
                    "project": m.project_name,
                    "provider": m.provider,
                    "mode": m.mode,
                    "status": m.status,
                    "workdir": m.workdir,
                    "isolation_type": m.isolation_type
                })).collect::<Vec<_>>()
            }))?)
            .with_dispatched_task(team_entity_id);
            Ok(res)
        }
        "get_team_detail" => {
            let team_id = args
                .get("team_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 team_id"))?;
            let detail = orch.get_team_detail(team_id)?;
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&detail)?))
        }
        "post_team_message" => {
            let team_id = args
                .get("team_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 team_id"))?;
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 content"))?;
            let mentions: Vec<String> = args
                .get("mentions")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let continuation_goal = args
                .get("continuation_goal")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let msg =
                orch.post_team_message(team_id, None, "master", &mentions, content, false, &[])?;
            let team_entity_id = format!("team:{}", team_id);
            if let Some(goal_text) = continuation_goal {
                let session_key = orch.active_master_session_key();
                orch.continuation.register_continuation_intent(
                    &session_key,
                    vec![team_entity_id.clone()],
                    goal_text,
                );
                orch.emit_continuations_changed();
            }
            let res = ToolExecResult::mutation(serde_json::to_string_pretty(&msg)?);
            if !msg.mentions.is_empty() {
                Ok(res.with_dispatched_task(team_entity_id))
            } else {
                Ok(res.with_touched_task(team_entity_id))
            }
        }
        "disband_team" => {
            let team_id = args
                .get("team_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 team_id"))?;
            let force = args
                .get("force")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let outcome = orch.disband_team_safe(team_id, force)?;
            if !outcome.disbanded {
                return Ok(ToolExecResult::query(serde_json::to_string_pretty(&json!({
                    "disbanded": false,
                    "blocked": true,
                    "team_id": team_id,
                    "preflight": outcome.preflight,
                    "message": format!("已拦截高风险解散：{}。请先完成验收/合并或与用户确认后再显式传 force: true。", outcome.preflight.detail)
                }))?));
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "disbanded": true,
                "forced": outcome.forced,
                "team": outcome.team,
                "preflight": outcome.preflight
            }))?))
        }
        "restore_team" => {
            super::reject_protected_control_plane_fields(
                args,
                super::PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS,
                "任务/小队设置界面",
            )?;
            let team_id = args
                .get("team_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 team_id"))?;
            let detail = orch.restore_team(team_id)?;
            let team_entity_id = format!("team:{}", detail.team.id);
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "restored": true,
                "team_id": detail.team.id,
                "title": detail.team.title,
                "status": detail.team.status,
                "members": detail.members.iter().map(|m| json!({
                    "task_id": m.id,
                    "member_name": m.member_name,
                    "status": m.status,
                    "isolation_type": m.isolation_type,
                    "workdir": m.workdir,
                    "branch_name": m.branch_name
                })).collect::<Vec<_>>()
            }))?)
            .with_touched_task(team_entity_id))
        }
        other => Err(anyhow::anyhow!("未知小队工具: {}", other)),
    }
}
