//! Master MCP handlers for task dispatch, queries, follow-ups, worktree ops, and external IDE/terminal launch.

use super::{
    parse_attachment_ids, reject_protected_control_plane_fields, resolve_task_id,
    task_matches_project_filter, truncate_task_detail_summary,
    PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS, TASK_DETAIL_SUMMARY_MAX_CHARS,
};
use crate::mcp::result::ToolExecResult;
use crate::models::{normalize_provider_id, DispatchTaskInput, Task, TaskStatus, TeamStatus};
use crate::orchestrator::Orchestrator;
use crate::services::task_service::TaskDispatchOptions;
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn execute(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "dispatch_task" => {
            reject_protected_control_plane_fields(
                args,
                PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS,
                "设置界面（Settings UI）",
            )?;
            let project = args
                .get("project")
                .or_else(|| args.get("project_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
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
            // Control plane vs Orchestration plane separation:
            // MCP callers cannot specify or escalate permission `mode`; the user's
            // configured default worker permission policy (`auto` | `turbo`) is strictly inherited.
            let native_team = args
                .get("native_team")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mode = None;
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
            let context_from_task_ids: Vec<String> = args
                .get("context_from_task_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let inherit_workdir_from = match args
                .get("inherit_workdir_from")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw_up) => Some(resolve_task_id(orch, raw_up)?),
                None => None,
            };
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
            let continuation_goal = args
                .get("continuation_goal")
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

            let task = orch.dispatch_task_with_options(
                DispatchTaskInput {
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
                    native_team,
                    team_id: None,
                    member_name: None,
                    share_workdir_from_task_id: None,
                    extra_dirs: vec![],
                    start_immediately: true,
                },
                TaskDispatchOptions {
                    inherit_workdir_from,
                    workflow_run_id,
                    workflow_step_id,
                    inherited_project_id: backlog_project_id,
                    inherited_project_source: backlog_item_id
                        .as_ref()
                        .map(|_| "backlog_item_id".to_string()),
                    transient_handoff_prefix: None,
                    context_from_task_ids,
                    ..TaskDispatchOptions::default()
                },
            )?;
            let task_id = task.id.clone();
            let linked_backlog_item_id = if let Some(ref bl_id) = backlog_item_id {
                Some(
                    orch.backlog_service
                        .link_execution_and_start(
                            bl_id,
                            Some(&task_id),
                            None,
                            task.workflow_run_id.as_deref(),
                        )?
                        .id,
                )
            } else {
                None
            };
            if let Some(goal) = continuation_goal {
                let session_key = orch.active_master_session_key();
                orch.continuation.register_continuation_intent(
                    &session_key,
                    vec![task_id.clone()],
                    goal,
                );
                orch.emit_continuations_changed();
            }
            let attached_context_refs: Vec<String> = orch
                .db
                .list_task_context_refs(&task_id)
                .unwrap_or_default()
                .into_iter()
                .map(|r| r.canonical_token())
                .collect();
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "provider": task.provider,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "pr_url": task.pr_url,
                "workdir": task.workdir,
                "mode": task.mode,
                "linked_backlog_item_id": linked_backlog_item_id,
                "context_from_task_ids": attached_context_refs
            }))?)
            .with_dispatched_task(task_id))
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
                    if t.team_id.is_some() {
                        return false;
                    }
                    if let Some(st) = status_filter {
                        if t.status != st {
                            return false;
                        }
                    }
                    if let Some(pf) = project_filter {
                        if !task_matches_project_filter(&t.project_id, &t.project_name, pf) {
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
                        "pr_url": t.pr_url,
                        "latest_step": t.latest_step_text,
                        "waiting_reason": t.waiting_reason,
                        "error_message": t.error_message,
                        "diff": format!("{} files (+{} -{})", t.diff_files_count, t.diff_additions, t.diff_deletions)
                    })
                })
                .collect();
            let raw_teams = if include_archived {
                orch.db
                    .list_teams_tiered(crate::services::team_service::DEFAULT_DISBANDED_TEAMS_LIMIT)
                    .unwrap_or_default()
            } else {
                orch.db.list_active_teams().unwrap_or_default()
            };
            let teams: Vec<Value> = raw_teams
                .into_iter()
                .filter(|team| include_archived || !team.is_disbanded())
                .filter_map(|team| {
                    let members = orch.db.list_tasks_for_team(&team.id).unwrap_or_default();
                    if let Some(pf) = project_filter {
                        let matches_project = members.iter().any(|m| {
                            task_matches_project_filter(&m.project_id, &m.project_name, pf)
                        });
                        if !matches_project {
                            return None;
                        }
                    }
                    if let Some(st) = status_filter {
                        let matches_status = match (TaskStatus::parse(st), TeamStatus::parse(st)) {
                            (Some(TaskStatus::Running), _) => {
                                !team.is_disbanded()
                                    && members.iter().any(Task::is_running_or_queued)
                            }
                            (Some(TaskStatus::Done), _) => team.has_status(TeamStatus::Completed),
                            (_, Some(TeamStatus::Active)) => !team.is_disbanded(),
                            (_, Some(team_st)) => team.has_status(team_st),
                            _ => team.status == st,
                        };
                        if !matches_status {
                            return None;
                        }
                    }
                    let member_summaries: Vec<Value> = members
                        .into_iter()
                        .map(|m| {
                            json!({
                                "member_name": m.member_name,
                                "task_id": m.id,
                                "project": m.project_name,
                                "provider": m.provider,
                                "status": m.status,
                                "latest_step": m.latest_step_text,
                            })
                        })
                        .collect();
                    Some(json!({
                        "team_id": team.id,
                        "title": team.title,
                        "status": team.status,
                        "rounds": format!("{}/{}", team.handoff_rounds_used, team.max_handoff_rounds),
                        "members": member_summaries,
                    }))
                })
                .collect();

            let payload = json!({
                "standalone_tasks": filtered,
                "teams": teams,
            });
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&payload)?))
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
            let events = orch.db.list_task_events(&task_id, 16)?;
            let latest_agent_reply = events
                .iter()
                .rev()
                .find(|e| e.step_type.as_deref() == Some("agent_response"))
                .map(|e| truncate_task_detail_summary(&e.content, 1200));
            let recent_steps: Vec<String> = events
                .into_iter()
                .map(|e| {
                    let is_reply = e.step_type.as_deref() == Some("agent_response");
                    let tag = if is_reply {
                        "agent_response"
                    } else {
                        e.event_type.as_str()
                    };
                    let limit = if is_reply { 800 } else { 320 };
                    format!(
                        "[{}] {}",
                        tag,
                        e.content.chars().take(limit).collect::<String>()
                    )
                })
                .collect();
            let final_summary = task
                .final_summary
                .as_deref()
                .map(|s| truncate_task_detail_summary(s, TASK_DETAIL_SUMMARY_MAX_CHARS));
            let output_artifact_path = if !task.is_live() {
                orch.task_context_service
                    .ensure_task_output_file(&task)
                    .map(|p| p.to_string_lossy().to_string())
            } else {
                None
            };
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
                "provider": task.provider,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "pr_url": task.pr_url,
                "workdir": task.workdir,
                "latest_step": task.latest_step_text,
                "latest_agent_reply": latest_agent_reply,
                "waiting_reason": task.waiting_reason,
                "error_message": task.error_message,
                "final_summary": final_summary,
                "output_artifact_path": output_artifact_path,
                "recent_steps": recent_steps
            }))?)
            .with_touched_task(task_id))
        }
        "send_to_task" => {
            reject_protected_control_plane_fields(
                args,
                PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS,
                "设置界面（Settings UI）",
            )?;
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
            let model = args
                .get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let provider = args
                .get("provider")
                .and_then(|v| v.as_str())
                .map(normalize_provider_id);
            let attachment_ids = parse_attachment_ids(args);
            let continuation_goal = args
                .get("continuation_goal")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let task = orch.send_to_task(
                &task_id,
                message,
                None,
                model,
                provider,
                false,
                attachment_ids,
            )?;
            let dispatched_id = task.id.clone();
            if let Some(goal_text) = continuation_goal {
                let session_key = orch.active_master_session_key();
                orch.continuation.register_continuation_intent(
                    &session_key,
                    vec![dispatched_id.clone()],
                    goal_text,
                );
                orch.emit_continuations_changed();
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
                "provider": task.provider,
                "message": "已向子 Agent 发送指令并恢复执行"
            }))?)
            .with_dispatched_task(dispatched_id))
        }
        "get_task_diff" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let diff = orch.get_task_diff(&task_id)?;
            let preview_diff: String = diff.raw_diff.chars().take(6000).collect();
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&json!({
                "branch": diff.branch,
                "files": diff.files,
                "total_additions": diff.total_additions,
                "total_deletions": diff.total_deletions,
                "diff_preview": preview_diff
            }))?)
            .with_touched_task(task_id))
        }
        "stop_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.stop_task(&task_id)?;
            Ok(ToolExecResult::mutation(format!("任务 {} 已停止。", task_id))
                .with_touched_task(task_id))
        }
        "merge_task_worktree" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let res = orch.merge_task_worktree(&task_id)?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&res)?)
                .with_touched_task(task_id))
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
            Ok(ToolExecResult::mutation(msg))
        }
        "cleanup_merged_tasks" => {
            let project_filter = args.get("project").and_then(|v| v.as_str());
            let dry_run = args
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let report = orch.cleanup_merged_worktrees(project_filter, dry_run)?;
            let text = serde_json::to_string_pretty(&report)?;
            if dry_run {
                Ok(ToolExecResult::query(text))
            } else {
                Ok(ToolExecResult::mutation(text))
            }
        }
        "archive_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let force = args
                .get("force")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let task_id = resolve_task_id(orch, raw_id)?;
            let outcome = orch.archive_task_safe(&task_id, force)?;
            if !outcome.archived {
                return Ok(ToolExecResult::query(serde_json::to_string_pretty(&json!({
                    "archived": false,
                    "blocked": true,
                    "task_id": task_id,
                    "preflight": outcome.preflight,
                    "message": format!("已拦截高风险归档：{}。如需强行归档，请先与用户确认后再显式传 force: true。", outcome.preflight.detail)
                }))?));
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "archived": true,
                "forced": outcome.forced,
                "task_id": task_id,
                "preflight": outcome.preflight,
                "message": format!("任务 {} 已归档。", task_id)
            }))?))
        }
        "unarchive_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.unarchive_task(&task_id)?;
            Ok(ToolExecResult::mutation(format!(
                "任务 {} 已取消归档。",
                task_id
            )))
        }
        "archive_completed_tasks" => {
            let project_filter = args.get("project").and_then(|v| v.as_str());
            let include_unmerged = args
                .get("include_unmerged")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let report = orch.archive_completed_tasks(None, project_filter, include_unmerged)?;
            let payload = serde_json::to_string_pretty(&json!({
                "archived_count": report.archived_count,
                "skipped_count": report.skipped_count,
                "protected_skipped_count": report.protected_skipped_count,
                "unmerged_skipped_count": report.unmerged_skipped_count,
                "task_ids": report.archived_ids,
                "skipped": report.skipped
            }))?;
            if report.archived_count == 0 {
                Ok(ToolExecResult::query(payload))
            } else {
                Ok(ToolExecResult::mutation(payload))
            }
        }
        "delete_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.delete_task(&task_id)?;
            Ok(ToolExecResult::mutation(format!(
                "已永久删除任务 {}。",
                task_id
            )))
        }
        "open_in_ide" | "open_in_terminal" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 target"))?
                .trim();
            let mut touched_tid: Option<String> = None;
            let resolved_path = if let Ok(tid) = resolve_task_id(orch, target) {
                touched_tid = Some(tid.clone());
                orch.db
                    .get_task(&tid)?
                    .ok_or_else(|| anyhow::anyhow!("找不到任务"))?
                    .workdir
            } else if let Some(proj) = orch.db.find_project_by_name_or_id(target)? {
                proj.path
            } else {
                return Err(anyhow::anyhow!("找不到匹配的任务或项目: {}", target));
            };
            let msg = if name == "open_in_ide" {
                orch.open_path_in_ide(&resolved_path)?;
                format!("已在外部 IDE 中打开：{}", resolved_path)
            } else {
                orch.open_path_in_terminal(&resolved_path)?;
                format!("已在外置终端中打开：{}", resolved_path)
            };
            let mut res = ToolExecResult::mutation(msg);
            if let Some(tid) = touched_tid {
                res = res.with_touched_task(tid);
            }
            Ok(res)
        }
        other => Err(anyhow::anyhow!("未知任务工具: {}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        execute_tool, execute_tool_structured, tool_definitions, TASK_DETAIL_SUMMARY_MAX_CHARS,
    };
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::{
        CreateTeamInput, CreateTeamMemberInput, DispatchTaskInput, Project, Task,
        BUILTIN_WORKSPACE_PROJECT_ID,
    };
    use crate::orchestrator::Orchestrator;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use uuid::Uuid;

    struct NoopHost;
    impl HostBridge for NoopHost {
        fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
        fn notify(&self, _title: &str, _body: &str) {}
    }

    #[tokio::test]
    async fn test_data_read_tools_do_not_implicitly_attach_ui_cards() {
        let tmp = std::env::temp_dir().join(format!("agent-teams-cards-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let tasks_res =
            execute_tool_structured(&orch, "list_tasks", &json!({ "include_archived": true }))
                .unwrap();
        assert!(
            tasks_res.effective_ui_cards().is_empty(),
            "list_tasks is a pure data read and must not implicitly pop a tasks UI card"
        );

        let projects_res = execute_tool_structured(&orch, "list_projects", &json!({})).unwrap();
        assert!(
            projects_res.effective_ui_cards().is_empty(),
            "list_projects is a pure data read and must not implicitly pop a projects UI card"
        );

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_get_task_detail_caps_long_final_summary_at_4000_chars() {
        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-detail-summary-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let project = Project {
            id: "proj-detail".to_string(),
            name: "demo".to_string(),
            path: "/tmp/demo".to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        };
        db.upsert_project(&project).unwrap();

        let make_task = |id: &str, summary: String| Task {
            id: id.to_string(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: "Long summary test".to_string(),
            prompt: "Summarize".to_string(),
            status: "done".to_string(),
            mode: "plan".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "direct".to_string(),
            workdir: project.path.clone(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "已完成".to_string(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some(summary),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        };

        let huge_summary = "报告内容".repeat(1250); // 5000 chars
        assert_eq!(huge_summary.chars().count(), 5000);
        db.insert_task(&make_task("task-huge-summary", huge_summary))
            .unwrap();
        db.insert_task(&make_task(
            "task-short-summary",
            "短结论完整保留".to_string(),
        ))
        .unwrap();

        let raw_huge = execute_tool(
            &orch,
            "get_task_detail",
            &json!({ "task_id": "task-huge-summary" }),
        )
        .unwrap();
        let parsed_huge: Value = serde_json::from_str(&raw_huge).unwrap();
        let capped = parsed_huge["final_summary"].as_str().unwrap();
        assert!(capped.chars().count() <= TASK_DETAIL_SUMMARY_MAX_CHARS);
        assert!(capped.ends_with("…(truncated)"));

        let raw_short = execute_tool(
            &orch,
            "get_task_detail",
            &json!({ "task_id": "task-short-summary" }),
        )
        .unwrap();
        let parsed_short: Value = serde_json::from_str(&raw_short).unwrap();
        assert_eq!(parsed_short["final_summary"].as_str(), Some("短结论完整保留"));

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_builtin_general_workspace_supports_projectless_tasks_teams_and_isolation() {
        // Schema contract: neither dispatch_task nor create_team members require `project`
        let defs = tool_definitions();
        let dispatch_tool = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "dispatch_task")
            .unwrap();
        let dispatch_req: Vec<&str> = dispatch_tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!dispatch_req.contains(&"project"));
        assert!(dispatch_req.contains(&"title"));
        assert!(dispatch_req.contains(&"prompt"));

        let team_tool = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "create_team")
            .unwrap();
        let member_req: Vec<&str> = team_tool["inputSchema"]["properties"]["members"]["items"]
            ["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!member_req.contains(&"project"));
        assert!(member_req.contains(&"member_name"));
        assert!(member_req.contains(&"prompt"));

        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-workspace-test-{}.db",
            Uuid::new_v4()
        ));
        let ws_root = tmp.with_extension("workspace");
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        // 1. Dispatch two projectless standalone tasks -> each gets its own clean subfolder
        let t1 = orch
            .dispatch_task(DispatchTaskInput {
                project_id: String::new(),
                title: "调研 Rust 状态机".to_string(),
                prompt: "对比 Rust 状态机方案".to_string(),
                isolation: None,
                mode: Some("plan".to_string()),
                model: None,
                provider: Some("agy".to_string()),
                attachment_ids: vec![],
                depends_on: vec![],
                allow_mode_escalation: false,
                native_team: false,
                team_id: None,
                member_name: None,
                share_workdir_from_task_id: None,
                extra_dirs: vec![],
                start_immediately: false,
            })
            .unwrap();
        let t2 = orch
            .dispatch_task(DispatchTaskInput {
                project_id: "通用".to_string(),
                title: "调研 Tauri 更新机制".to_string(),
                prompt: "分析自动更新流程".to_string(),
                isolation: None,
                mode: Some("plan".to_string()),
                model: None,
                provider: Some("agy".to_string()),
                attachment_ids: vec![],
                depends_on: vec![],
                allow_mode_escalation: false,
                native_team: false,
                team_id: None,
                member_name: None,
                share_workdir_from_task_id: None,
                extra_dirs: vec![],
                start_immediately: false,
            })
            .unwrap();

        assert_eq!(t1.project_id, BUILTIN_WORKSPACE_PROJECT_ID);
        assert_eq!(t2.project_id, BUILTIN_WORKSPACE_PROJECT_ID);
        assert_ne!(t1.workdir, t2.workdir);
        assert!(std::path::Path::new(&t1.workdir).is_dir());
        assert!(std::path::Path::new(&t2.workdir).is_dir());

        // 2. Built-in workspace stays invisible in user `list_projects` and is protected from delete/update
        assert!(db.list_projects().unwrap().is_empty());
        assert!(execute_tool(
            &orch,
            "delete_project",
            &json!({ "project": BUILTIN_WORKSPACE_PROJECT_ID })
        )
        .is_err());
        assert!(execute_tool(
            &orch,
            "update_project",
            &json!({ "project": BUILTIN_WORKSPACE_PROJECT_ID, "name": "hacked" })
        )
        .is_err());

        // 3. Projectless research-review team shares one isolated workspace subfolder
        let detail = orch
            .create_team(CreateTeamInput {
                title: "方案调研与复核".to_string(),
                goal: "对比方案并复核".to_string(),
                project: None,
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![
                    CreateTeamMemberInput {
                        member_name: "researcher".to_string(),
                        project: String::new(),
                        title: Some("调研员".to_string()),
                        prompt: "做调研".to_string(),
                        provider: Some("agy".to_string()),
                        model: None,
                        isolation: None,
                        share_workdir_with: None,
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "reviewer".to_string(),
                        project: String::new(),
                        title: Some("复核员".to_string()),
                        prompt: "复核调研结论".to_string(),
                        provider: Some("agy".to_string()),
                        model: None,
                        isolation: None,
                        share_workdir_with: Some("researcher".to_string()),
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                ],
            })
            .unwrap();
        assert_eq!(detail.members.len(), 2);
        let shared_dir = detail.members[0].workdir.clone();
        assert_eq!(detail.members[1].workdir, shared_dir);
        assert_eq!(detail.members[1].isolation_type, "shared");
        assert!(std::path::Path::new(&shared_dir).is_dir());

        // 4. Deleting one member preserves the shared subfolder; deleting the last member cleans it up
        orch.delete_task(&detail.members[0].id).unwrap();
        assert!(std::path::Path::new(&shared_dir).is_dir());
        orch.delete_task(&detail.members[1].id).unwrap();
        assert!(!std::path::Path::new(&shared_dir).exists());

        // Deleting standalone workspace tasks cleans up their dedicated subfolders
        orch.delete_task(&t1.id).unwrap();
        orch.delete_task(&t2.id).unwrap();
        assert!(!std::path::Path::new(&t1.workdir).exists());
        assert!(!std::path::Path::new(&t2.workdir).exists());

        let _ = std::fs::remove_dir_all(ws_root);
        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_mcp_cleanup_merged_tasks_and_pr_url_visibility() {
        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-mcp-clean-{}",
            Uuid::new_v4()
        ));
        let repo_dir = base_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

        let run_git = |dir: &str, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&repo_str, &["init", "-b", "main"]);
        run_git(&repo_str, &["config", "user.email", "test@local"]);
        run_git(&repo_str, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&repo_str, &["add", "-A"]);
        run_git(&repo_str, &["commit", "-m", "init"]);

        let db = Arc::new(Database::open(base_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let defs = tool_definitions();
        assert!(
            defs.as_array()
                .expect("tool_definitions must be an array")
                .iter()
                .any(|d| d["name"].as_str() == Some("cleanup_merged_tasks")),
            "cleanup_merged_tasks must be exposed in Master MCP schemas"
        );

        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-mcp-clean".into(),
            name: "mcp-clean-repo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let wt = crate::git::prepare_workdir_in_root(
            &repo_str,
            "mcp-clean-repo",
            "1111aaaa-clean",
            "Cleanable wt",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let pr_url = "https://github.com/acme/mcp-clean-repo/pull/7";
        db.insert_task(&Task {
            id: "1111aaaa-clean".into(),
            project_id: "proj-mcp-clean".into(),
            project_name: "mcp-clean-repo".into(),
            title: "Cleanable wt".into(),
            prompt: "work".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir.clone(),
            branch_name: wt.branch_name.clone(),
            base_branch: wt.base_branch.clone(),
            pr_url: Some(pr_url.into()),
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("done".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        // list_tasks & get_task_detail must include pr_url
        let list_out = execute_tool_structured(&orch, "list_tasks", &json!({})).unwrap();
        assert!(list_out.text.contains(pr_url));
        let detail_out = execute_tool_structured(
            &orch,
            "get_task_detail",
            &json!({ "task_id": "1111aaaa-clean" }),
        )
        .unwrap();
        assert!(detail_out.text.contains(pr_url));

        // dry_run=true -> Query intent & preserves worktree
        let dry = execute_tool_structured(
            &orch,
            "cleanup_merged_tasks",
            &json!({ "project": "mcp-clean-repo", "dry_run": true }),
        )
        .unwrap();
        assert_eq!(dry.intent, crate::mcp::result::ToolIntent::Query);
        assert!(std::path::Path::new(&wt.workdir).exists());

        // dry_run=false -> Mutation intent, removes worktree, marks worktree_cleaned + archived
        let real = execute_tool_structured(
            &orch,
            "cleanup_merged_tasks",
            &json!({ "project": "mcp-clean-repo", "dry_run": false }),
        )
        .unwrap();
        assert_eq!(real.intent, crate::mcp::result::ToolIntent::Mutation);
        assert!(!std::path::Path::new(&wt.workdir).exists());
        let updated = db.get_task("1111aaaa-clean").unwrap().unwrap();
        assert_eq!(updated.status, "archived");
        assert_eq!(
            updated.isolation_type,
            crate::models::ISOLATION_WORKTREE_CLEANED
        );

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn test_mcp_dispatch_and_create_team_context_from_task_ids_and_output_artifact_path() {
        let base_dir = std::env::temp_dir().join(format!(
            "agent-teams-mcp-ctx-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&base_dir).unwrap();
        let db = Arc::new(Database::open(base_dir.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-mcp-ctx".into(),
            name: "ctx-demo".into(),
            path: base_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let mk_task = |id: &str, title: &str, status: &str, summary: Option<&str>| Task {
            id: id.into(),
            project_id: "proj-mcp-ctx".into(),
            project_name: "ctx-demo".into(),
            title: title.into(),
            prompt: "调研".into(),
            status: status.into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: base_dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: status.into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: summary.map(str::to_string),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };

        db.insert_task(&mk_task(
            "res-done-00001",
            "前序调研",
            "done",
            Some("MCP 调研结论全文"),
        ))
        .unwrap();
        db.insert_task(&mk_task("res-live-00002", "进行中调研", "running", None))
            .unwrap();

        // 1. Schema exposes `context_from_task_ids` on dispatch_task and `context_from_task_ids`/`depends_on` on create_team
        let defs = crate::mcp::master_tools::tool_definitions();
        let dispatch_props = &defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "dispatch_task")
            .unwrap()["inputSchema"]["properties"];
        assert!(dispatch_props.get("context_from_task_ids").is_some());

        let team_props = &defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "create_team")
            .unwrap()["inputSchema"]["properties"];
        assert!(team_props.get("context_from_task_ids").is_some());
        assert!(team_props.get("depends_on").is_some());
        assert!(team_props["members"]["items"]["properties"]
            .get("context_from_task_ids")
            .is_some());

        // 2. get_task_detail returns materialized `output_artifact_path` for completed task
        let detail = execute_tool_structured(
            &orch,
            "get_task_detail",
            &json!({ "task_id": "res-done" }),
        )
        .unwrap();
        let detail_json: serde_json::Value = serde_json::from_str(&detail.text).unwrap();
        let art = detail_json["output_artifact_path"].as_str().unwrap();
        assert!(std::path::Path::new(art).is_file());

        // 3. Fail-Fast: create_team with running task in `context_from_task_ids` fails cleanly
        let bad = execute_tool_structured(
            &orch,
            "create_team",
            &json!({
                "title": "应拒绝的小队",
                "project": "proj-mcp-ctx",
                "context_from_task_ids": ["res-live-00002"],
                "members": [{ "member_name": "coder", "prompt": "work", "start_immediately": false }]
            }),
        );
        assert!(bad.is_err());
        assert!(bad.unwrap_err().to_string().contains("depends_on"));
        assert!(db.list_teams(10).unwrap().is_empty());

        // 4. create_team with completed `context_from_task_ids` + running `depends_on` succeeds
        let team_out = execute_tool_structured(
            &orch,
            "create_team",
            &json!({
                "title": "关联小队",
                "project": "proj-mcp-ctx",
                "context_from_task_ids": ["res-done"],
                "depends_on": ["res-live-00002"],
                "members": [
                    { "member_name": "coder", "prompt": "code", "start_immediately": true },
                    { "member_name": "reviewer", "prompt": "review", "share_workdir_with": "coder", "start_immediately": false }
                ]
            }),
        )
        .unwrap();
        let team_json: serde_json::Value = serde_json::from_str(&team_out.text).unwrap();
        let coder_id = team_json["members"][0]["task_id"].as_str().unwrap();
        let reviewer_id = team_json["members"][1]["task_id"].as_str().unwrap();
        assert_eq!(db.get_task(coder_id).unwrap().unwrap().status, "queued");
        assert_eq!(db.get_task(reviewer_id).unwrap().unwrap().status, "standby");
        assert_eq!(
            db.list_task_dependency_ids(coder_id).unwrap(),
            vec!["res-live-00002".to_string()]
        );
        assert!(db.list_task_dependency_ids(reviewer_id).unwrap().is_empty());
        assert_eq!(db.list_task_context_refs(reviewer_id).unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
