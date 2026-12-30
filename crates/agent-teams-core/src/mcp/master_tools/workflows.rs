//! Master MCP handlers for persistent workflows, deterministic verification, and delivery.

use super::resolve_task_id;
use crate::mcp::result::ToolExecResult;
use crate::models::{DeliveryAction, WorkflowFailurePolicy, WorkflowStepKind};
use crate::orchestrator::Orchestrator;
use crate::services::workflow_service::{WorkflowStepOutcome, WorkflowStepSpec};
use serde_json::Value;
use std::sync::Arc;

pub(super) async fn execute_async_workflow_tool(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "run_task_verification" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let receipt = orch
                .run_task_verification(&task_id)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&receipt)?)
                .with_touched_task(task_id))
        }
        "deliver_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            let raw_action = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 action"))?;
            let action = DeliveryAction::from_str_opt(raw_action)
                .ok_or_else(|| anyhow::anyhow!("不支持的交付动作: {}", raw_action))?;
            // Control-plane invariant: MCP delivery ALWAYS enforces verification gate.
            let outcome = orch
                .deliver_task(&task_id, action, true)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&outcome)?)
                .with_touched_task(task_id))
        }
        other => Err(anyhow::anyhow!("未知异步工具: {}", other)),
    }
}

pub(super) fn execute(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "start_workflow_run" => {
            let project = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?;
            let goal = args
                .get("goal")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 goal"))?;
            let raw_steps = args
                .get("steps")
                .and_then(|v| v.as_array())
                .ok_or_else(|| anyhow::anyhow!("缺少 steps"))?;
            let mut specs = Vec::with_capacity(raw_steps.len());
            for item in raw_steps {
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("步骤缺少 name"))?
                    .to_string();
                let kind_raw = item
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("步骤缺少 kind"))?;
                let kind = WorkflowStepKind::from_str_lossy(kind_raw);
                let on_failure = item
                    .get("on_failure")
                    .and_then(|v| v.as_str())
                    .map(WorkflowFailurePolicy::from_str_lossy)
                    .unwrap_or_default();
                let irreversible = item
                    .get("irreversible")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                specs.push(WorkflowStepSpec {
                    name,
                    kind,
                    linked_task_id: None,
                    linked_team_id: None,
                    on_failure,
                    max_retries: None,
                    command: None,
                    irreversible,
                    summary: None,
                });
            }
            let session_key = orch.active_master_session_key();
            let run = orch
                .start_workflow_run(project, Some(&session_key), goal, specs, None)
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&run)?))
        }
        "list_workflow_runs" => {
            let project_filter = match args
                .get("project")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(key) => {
                    let resolved = orch
                        .db
                        .find_project_by_name_or_id(key)?
                        .map(|p| p.id)
                        .unwrap_or_else(|| key.to_string());
                    Some(resolved)
                }
                None => None,
            };
            let runs = orch
                .list_workflow_runs(project_filter.as_deref())
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&runs)?))
        }
        "advance_workflow_step" => {
            let run_id = args
                .get("workflow_run_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 workflow_run_id"))?;
            let step_index = args
                .get("step_index")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| anyhow::anyhow!("缺少 step_index"))?
                as usize;
            let outcome_raw = args
                .get("outcome")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 outcome"))?;
            let outcome = match outcome_raw.trim().to_ascii_lowercase().as_str() {
                "passed" => WorkflowStepOutcome::Passed {
                    summary: args.get("summary").and_then(|v| v.as_str()).map(str::to_string),
                    linked_task_id: args
                        .get("linked_task_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    linked_team_id: args
                        .get("linked_team_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    verification_receipt_id: None,
                },
                "failed" => WorkflowStepOutcome::Failed {
                    error: args
                        .get("error")
                        .or_else(|| args.get("summary"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("步骤执行失败")
                        .to_string(),
                    verification_receipt_id: None,
                },
                "skipped" => WorkflowStepOutcome::Skipped {
                    reason: args.get("summary").and_then(|v| v.as_str()).map(str::to_string),
                },
                other => return Err(anyhow::anyhow!("不支持的 outcome: {}", other)),
            };
            let updated = orch
                .advance_workflow_step(run_id, step_index, outcome)
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&updated)?))
        }
        other => Err(anyhow::anyhow!("未知工作流工具: {}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{execute_async_tool_structured, execute_tool, tool_definitions};
    use crate::db::Database;
    use crate::host::NoopHostBridge;
    use crate::models::{DeliveryPolicy, Project, Task};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_master_tools_expose_continuation_workflow_and_enforce_gate_and_verify() {
        // 1. Tool schema checks
        let defs = tool_definitions();
        let arr = defs.as_array().unwrap();
        let find_tool = |name: &str| arr.iter().find(|t| t["name"] == name).unwrap();

        let dispatch_props = find_tool("dispatch_task")["inputSchema"]["properties"]
            .as_object()
            .unwrap();
        assert!(dispatch_props.contains_key("inherit_workdir_from"));
        assert!(dispatch_props.contains_key("workflow_run_id"));
        assert!(dispatch_props.contains_key("workflow_step_id"));
        assert!(dispatch_props.contains_key("continuation_goal"));

        let send_props = find_tool("send_to_task")["inputSchema"]["properties"]
            .as_object()
            .unwrap();
        assert!(send_props.contains_key("continuation_goal"));

        let team_props = find_tool("create_team")["inputSchema"]["properties"]
            .as_object()
            .unwrap();
        assert!(team_props.contains_key("continuation_goal"));

        for expected in [
            "start_workflow_run",
            "list_workflow_runs",
            "advance_workflow_step",
            "run_task_verification",
            "deliver_task",
        ] {
            assert!(
                arr.iter().any(|t| t["name"] == expected),
                "missing expected MCP orchestration tool: {}",
                expected
            );
        }

        // 2. Workflow MCP roundtrip + irreversible gate rejection + deliver_task verification guard
        let dir = std::env::temp_dir().join(format!("baton-mcp-wf-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-wf-mcp".into(),
            name: "mcp-demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let started_raw = execute_tool(
            &orch,
            "start_workflow_run",
            &json!({
                "project": "mcp-demo",
                "goal": "端到端交付",
                "steps": [
                    { "name": "编码", "kind": "implement" },
                    { "name": "发版闸门", "kind": "release_checkpoint", "irreversible": true }
                ]
            }),
        )
        .unwrap();
        let started: Value = serde_json::from_str(&started_raw).unwrap();
        let run_id = started["id"].as_str().unwrap().to_string();
        assert_eq!(started["status"], "running");

        // Advance step 0 -> hits irreversible step 1 (AwaitingGate)
        let advanced_raw = execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 0,
                "outcome": "passed",
                "summary": "编码完成"
            }),
        )
        .unwrap();
        let advanced: Value = serde_json::from_str(&advanced_raw).unwrap();
        assert_eq!(advanced["status"], "awaiting_gate");

        // Attempting to bypass AwaitingGate via MCP MUST fail
        let gate_err = execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 1,
                "outcome": "passed"
            }),
        )
        .unwrap_err();
        assert!(gate_err.to_string().contains("闸门"));

        // `deliver_task` via MCP MUST enforce verification invariant (fails when verify_command is missing)
        db.insert_task(&Task {
            id: "task-unverified-1".into(),
            project_id: "proj-wf-mcp".into(),
            project_name: "mcp-demo".into(),
            title: "Unverified".into(),
            prompt: "test".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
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
        let deliv_err = execute_async_tool_structured(
            &orch,
            "deliver_task",
            &json!({
                "task_id": "task-unverified-1",
                "action": "merge_and_cleanup"
            }),
        )
        .await
        .unwrap_err();
        assert!(deliv_err.to_string().contains("verify_command"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
