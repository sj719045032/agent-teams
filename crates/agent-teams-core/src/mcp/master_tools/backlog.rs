//! Master MCP handlers for Project Backlog Ledger CRUD and dynamic continuation goals.

use crate::mcp::result::ToolExecResult;
use crate::models::{
    AttachContinuationOutcome, BacklogPriority, BacklogStatus, ContinuationUpdateMode,
};
use crate::orchestrator::Orchestrator;
use crate::services::backlog_service::{
    BacklogCreateSource, CreateBacklogRequest, UpdateBacklogRequest,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn execute(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "list_backlog_items" => {
            let project_filter = args
                .get("project")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let status_filter = match args
                .get("status")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => Some(
                    BacklogStatus::from_str_opt(raw)
                        .ok_or_else(|| anyhow::anyhow!("不支持的待办状态: {}", raw))?,
                ),
                None => None,
            };
            let include_closed = args
                .get("include_closed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let items = orch.list_backlog_items(project_filter, status_filter, include_closed)?;
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&items)?))
        }
        "create_backlog_item" => {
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
            let description = args
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let priority = match args
                .get("priority")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => BacklogPriority::from_str_opt(raw)
                    .ok_or_else(|| anyhow::anyhow!("不支持的优先级: {}", raw))?,
                None => BacklogPriority::P1,
            };
            let user_commitment = args
                .get("user_commitment")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let sort_order = args
                .get("sort_order")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let item = orch.create_backlog_item(
                CreateBacklogRequest {
                    project,
                    title,
                    description,
                    priority,
                    user_commitment,
                    sort_order,
                },
                BacklogCreateSource::MasterMcp,
            )?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&item)?))
        }
        "update_backlog_item" => {
            let item_id = args
                .get("item_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 item_id"))?;
            let status = match args
                .get("status")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => Some(
                    BacklogStatus::from_str_opt(raw)
                        .ok_or_else(|| anyhow::anyhow!("不支持的待办状态: {}", raw))?,
                ),
                None => None,
            };
            let priority = match args
                .get("priority")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => Some(
                    BacklogPriority::from_str_opt(raw)
                        .ok_or_else(|| anyhow::anyhow!("不支持的优先级: {}", raw))?,
                ),
                None => None,
            };
            let parse_opt_link = |key: &str| -> Option<Option<String>> {
                args.get(key).map(|v| {
                    v.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
            };
            let updated = orch.update_backlog_item(
                item_id,
                UpdateBacklogRequest {
                    title: args.get("title").and_then(|v| v.as_str()).map(str::to_string),
                    description: args
                        .get("description")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    status,
                    priority,
                    user_commitment: None,
                    linked_task_id: parse_opt_link("linked_task_id"),
                    linked_team_id: parse_opt_link("linked_team_id"),
                    linked_workflow_run_id: parse_opt_link("linked_workflow_run_id"),
                    sort_order: args.get("sort_order").and_then(|v| v.as_i64()),
                },
            )?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&updated)?))
        }
        "delete_backlog_item" => {
            let item_id = args
                .get("item_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 item_id"))?;
            let deleted = orch.delete_backlog_item(item_id)?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(
                &json!({ "deleted": deleted, "item_id": item_id }),
            )?))
        }
        "attach_continuation_goal" => {
            let goal = args
                .get("goal")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("缺少 goal"))?
                .to_string();
            let mut targets: Vec<String> = args
                .get("targets")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::trim))
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(tid) = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                targets.push(tid.to_string());
            }
            if let Some(team_id) = args
                .get("team_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if team_id.starts_with("team:") {
                    targets.push(team_id.to_string());
                } else {
                    targets.push(format!("team:{}", team_id));
                }
            }
            let mode = match args
                .get("mode")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => ContinuationUpdateMode::from_str_opt(raw)
                    .ok_or_else(|| anyhow::anyhow!("不支持的 mode: {}（请用 append 或 replace）", raw))?,
                None => ContinuationUpdateMode::Append,
            };
            let backlog_item_id = args
                .get("backlog_item_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let res = orch.attach_continuation_goal(targets, goal, mode, backlog_item_id, false)?;
            let guidance = match res.outcome {
                AttachContinuationOutcome::AlreadySettled => {
                    "目标任务/小队已完成，无需等待回调，请现在直接在本轮衔接执行后续目标。"
                }
                AttachContinuationOutcome::Updated => "已安全更新运行中目标的后续续推计划。",
                AttachContinuationOutcome::Attached => {
                    "已安全挂载后续续推目标，目标收敛后将自动触发衔接。"
                }
            };
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(
                &json!({
                    "outcome": res.outcome,
                    "already_settled": res.outcome == AttachContinuationOutcome::AlreadySettled,
                    "continuation_id": res.continuation_id,
                    "active_triggers": res.active_triggers,
                    "already_settled_triggers": res.already_settled_triggers,
                    "goal": res.goal,
                    "backlog_item_id": res.backlog_item_id,
                    "message": guidance
                }),
            )?))
        }
        "clear_continuation_goal" => {
            let continuation_id = args.get("continuation_id").and_then(|v| v.as_str());
            let target = args
                .get("target")
                .or_else(|| args.get("task_id"))
                .or_else(|| args.get("team_id"))
                .and_then(|v| v.as_str());
            let removed = orch.clear_continuation_goal(continuation_id, target)?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(
                &json!({ "removed": removed }),
            )?))
        }
        other => Err(anyhow::anyhow!("未知待办/续推工具: {}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{execute_tool, execute_tool_structured, tool_definitions};
    use crate::db::Database;
    use crate::host::NoopHostBridge;
    use crate::models::{DeliveryPolicy, Project, Task, TaskStatus};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_master_mcp_backlog_anti_noise_crud_and_dynamic_continuation_tools() {
        let defs = tool_definitions();
        let arr = defs.as_array().unwrap();
        for expected in [
            "list_backlog_items",
            "create_backlog_item",
            "update_backlog_item",
            "delete_backlog_item",
            "attach_continuation_goal",
            "clear_continuation_goal",
        ] {
            assert!(
                arr.iter().any(|t| t["name"] == expected),
                "missing expected MCP tool: {}",
                expected
            );
        }

        let dir = std::env::temp_dir().join(format!("baton-mcp-bl-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-bl-mcp".into(),
            name: "baton-demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // 1. Anti-noise: create_backlog_item without user_commitment MUST fail
        let no_commit_err = execute_tool(
            &orch,
            "create_backlog_item",
            &json!({
                "project": "baton-demo",
                "title": "未确认的想法",
                "user_commitment": ""
            }),
        )
        .unwrap_err();
        assert!(no_commit_err.to_string().contains("user_commitment"));

        // 2. Valid create_backlog_item succeeds and appears in list_backlog_items (query, no auto-card)
        let created_raw = execute_tool(
            &orch,
            "create_backlog_item",
            &json!({
                "project": "baton-demo",
                "title": "落地 Backlog 账本",
                "priority": "p0",
                "user_commitment": "用户拍板：本周优先完成防断档能力"
            }),
        )
        .unwrap();
        let created: Value = serde_json::from_str(&created_raw).unwrap();
        let item_id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["status"], "pending");
        assert_eq!(created["priority"], "p0");

        let listed_res = execute_tool_structured(
            &orch,
            "list_backlog_items",
            &json!({ "project": "baton-demo" }),
        )
        .unwrap();
        assert!(listed_res.effective_ui_cards().is_empty());
        let listed: Vec<Value> = serde_json::from_str(&listed_res.text).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], item_id);

        // 3. update_backlog_item transitions status cleanly
        let updated_raw = execute_tool(
            &orch,
            "update_backlog_item",
            &json!({
                "item_id": &item_id[..8],
                "status": "in_progress"
            }),
        )
        .unwrap();
        let updated: Value = serde_json::from_str(&updated_raw).unwrap();
        assert_eq!(updated["status"], "in_progress");

        // 4. Dynamic continuation MCP tools on running & already-settled tasks
        db.insert_task(&Task {
            id: "task-mcp-running-1".into(),
            project_id: "proj-bl-mcp".into(),
            project_name: "baton-demo".into(),
            title: "Active Worker".into(),
            prompt: "code".into(),
            status: TaskStatus::Running.as_str().into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "working".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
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

        let attach_raw = execute_tool(
            &orch,
            "attach_continuation_goal",
            &json!({
                "task_id": "task-mcp-running-1",
                "goal": "完成后自动验证并合并",
                "backlog_item_id": item_id
            }),
        )
        .unwrap();
        let attach_val: Value = serde_json::from_str(&attach_raw).unwrap();
        assert_eq!(attach_val["outcome"], "attached");
        assert_eq!(attach_val["already_settled"], false);
        assert_eq!(attach_val["backlog_item_id"], item_id);

        let clear_raw = execute_tool(
            &orch,
            "clear_continuation_goal",
            &json!({ "target": "task-mcp-running-1" }),
        )
        .unwrap();
        let clear_val: Value = serde_json::from_str(&clear_raw).unwrap();
        assert_eq!(clear_val["removed"], 1);

        // 5. Invalid backlog_item_id on dispatch_task fails upfront instead of silently ignoring
        let bad_bl_dispatch = execute_tool(
            &orch,
            "dispatch_task",
            &json!({
                "project": "baton-demo",
                "title": "Bad backlog link",
                "prompt": "noop",
                "backlog_item_id": "nonexistent-backlog-id"
            }),
        );
        assert!(bad_bl_dispatch.is_err());

        // 6. delete_backlog_item deletes cleanly
        let del_raw = execute_tool(
            &orch,
            "delete_backlog_item",
            &json!({ "item_id": item_id }),
        )
        .unwrap();
        let del_val: Value = serde_json::from_str(&del_raw).unwrap();
        assert_eq!(del_val["deleted"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
