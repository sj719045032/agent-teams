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
                let linked_task_id = item
                    .get("linked_task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|raw| resolve_task_id(orch, raw).unwrap_or_else(|_| raw.to_string()));
                let linked_team_id = item
                    .get("linked_team_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                specs.push(WorkflowStepSpec {
                    name,
                    kind,
                    linked_task_id,
                    linked_team_id,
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
            let linked_task_id = args
                .get("linked_task_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|raw| resolve_task_id(orch, raw).unwrap_or_else(|_| raw.to_string()));
            let linked_team_id = args
                .get("linked_team_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let outcome = match outcome_raw.trim().to_ascii_lowercase().as_str() {
                "passed" => WorkflowStepOutcome::Passed {
                    summary: args.get("summary").and_then(|v| v.as_str()).map(str::to_string),
                    linked_task_id,
                    linked_team_id,
                    verification_receipt_id: None,
                },
                "failed" => WorkflowStepOutcome::Failed {
                    error: args
                        .get("error")
                        .or_else(|| args.get("summary"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("步骤执行失败")
                        .to_string(),
                    linked_task_id,
                    linked_team_id,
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

    #[tokio::test]
    async fn test_workflow_step_linking_across_start_dispatch_team_and_failed_advance() {
        use crate::host::HostBridge;
        use crate::models::{CreateTeamInput, CreateTeamMemberInput, DispatchTaskInput};
        use crate::services::task_service::TaskDispatchOptions;
        use std::sync::Mutex;

        struct EventCaptureHost(Mutex<Vec<(String, Value)>>);
        impl HostBridge for EventCaptureHost {
            fn emit_event(&self, event: &str, payload: Value) {
                self.0
                    .lock()
                    .unwrap()
                    .push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!("baton-wf-links-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let host = Arc::new(EventCaptureHost(Mutex::new(Vec::new())));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            host.clone(),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-wf-links".into(),
            name: "links-demo".into(),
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

        // 1. start_workflow_run accepts initial linked_task_id / linked_team_id on steps
        let started_raw = execute_tool(
            &orch,
            "start_workflow_run",
            &json!({
                "project": "links-demo",
                "goal": "端到端步骤跳转链路",
                "steps": [
                    { "name": "调研", "kind": "research", "linked_task_id": "prelinked-task-0" },
                    { "name": "编码", "kind": "implement" },
                    { "name": "写审小队", "kind": "team_review" },
                    { "name": "失败验证", "kind": "verify_gate", "on_failure": "pause" }
                ]
            }),
        )
        .unwrap();
        let started: Value = serde_json::from_str(&started_raw).unwrap();
        let run_id = started["id"].as_str().unwrap().to_string();
        assert_eq!(started["steps"][0]["linkedTaskId"], "prelinked-task-0");

        // Advance step 0 -> current step becomes step 1 (implement)
        execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 0,
                "outcome": "passed"
            }),
        )
        .unwrap();

        // 2. Dispatching a task with workflow_run_id (omitting workflow_step_id) binds to current
        //    step 1 and emits workflow-run-updated with linkedTaskId populated.
        host.0.lock().unwrap().clear();
        let impl_task = orch
            .dispatch_task_with_options(
                DispatchTaskInput {
                    project_id: "proj-wf-links".into(),
                    title: "实现跳转".into(),
                    prompt: "implement".into(),
                    isolation: Some("direct".into()),
                    mode: Some("auto".into()),
                    model: None,
                    provider: Some("agy".into()),
                    attachment_ids: vec![],
                    depends_on: vec![],
                    allow_mode_escalation: false,
                    native_team: false,
                    team_id: None,
                    member_name: None,
                    share_workdir_from_task_id: None,
                    extra_dirs: vec![],
                    start_immediately: false,
                },
                TaskDispatchOptions {
                    workflow_run_id: Some(run_id.clone()),
                    workflow_step_id: None,
                    ..TaskDispatchOptions::default()
                },
            )
            .unwrap();
        let after_task = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(
            after_task.steps[1].linked_task_id.as_deref(),
            Some(impl_task.id.as_str())
        );
        assert_eq!(
            impl_task.workflow_step_id.as_deref(),
            Some(after_task.steps[1].id.as_str())
        );
        assert!(
            host.0
                .lock()
                .unwrap()
                .iter()
                .any(|(evt, payload)| evt == "workflow-run-updated"
                    && payload["workflowRun"]["steps"][1]["linkedTaskId"] == impl_task.id),
            "dispatching task with workflow_run_id must emit workflow-run-updated with linkedTaskId"
        );

        // Advance step 1 -> current step becomes step 2 (team_review)
        execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 1,
                "outcome": "passed"
            }),
        )
        .unwrap();

        // 3. Creating a team with workflow_run_id (omitting workflow_step_id) binds step 2's
        //    linkedTeamId (not individual member task ID) and emits workflow-run-updated.
        host.0.lock().unwrap().clear();
        let team = orch
            .create_team(CreateTeamInput {
                title: "写审小队".into(),
                goal: "审查改动".into(),
                project: Some("proj-wf-links".into()),
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: Some(run_id.clone()),
                workflow_step_id: None,
                members: vec![CreateTeamMemberInput {
                    member_name: "reviewer".into(),
                    project: String::new(),
                    title: None,
                    prompt: "review".into(),
                    provider: Some("agy".into()),
                    model: None,
                    isolation: Some("direct".into()),
                    share_workdir_with: None,
                    access_mode: crate::models::WorkspaceAccessMode::ReadOnly,
                    mount_members: vec![],
                    native_team: false,
                    start_immediately: false,
                    depends_on_members: vec![],
                    context_from_task_ids: vec![],
                }],
            })
            .unwrap();
        let after_team = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(after_team.steps[2].linked_task_id, None);
        assert_eq!(
            after_team.steps[2].linked_team_id.as_deref(),
            Some(team.team.id.as_str())
        );
        assert_eq!(
            team.members[0].workflow_run_id.as_deref(),
            Some(run_id.as_str())
        );
        assert_eq!(
            team.members[0].workflow_step_id.as_deref(),
            Some(after_team.steps[2].id.as_str())
        );
        assert!(
            host.0
                .lock()
                .unwrap()
                .iter()
                .any(|(evt, payload)| evt == "workflow-run-updated"
                    && payload["workflowRun"]["steps"][2]["linkedTeamId"] == team.team.id),
            "creating team with workflow_run_id must emit workflow-run-updated with linkedTeamId"
        );

        // Advance step 2 -> step 3, then fail step 3 with linked_task_id -> preserves link on failure
        execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 2,
                "outcome": "passed"
            }),
        )
        .unwrap();
        let failed_raw = execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 3,
                "outcome": "failed",
                "error": "lint failed",
                "linked_task_id": impl_task.id
            }),
        )
        .unwrap();
        let failed_wf: Value = serde_json::from_str(&failed_raw).unwrap();
        assert_eq!(failed_wf["steps"][3]["linkedTaskId"], impl_task.id);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_link_task_to_workflow_persists_broadcasts_and_clears_opposite_link_on_rebind() {
        use crate::host::HostBridge;
        use crate::models::DispatchTaskInput;
        use crate::services::task_service::TaskDispatchOptions;
        use std::sync::Mutex;

        struct EventCaptureHost(Mutex<Vec<(String, Value)>>);
        impl HostBridge for EventCaptureHost {
            fn emit_event(&self, event: &str, payload: Value) {
                self.0
                    .lock()
                    .unwrap()
                    .push((event.to_string(), payload));
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!("baton-wf-rebind-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let host = Arc::new(EventCaptureHost(Mutex::new(Vec::new())));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            host.clone(),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-wf-rebind".into(),
            name: "rebind-demo".into(),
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

        let started_raw = execute_tool(
            &orch,
            "start_workflow_run",
            &json!({
                "project": "rebind-demo",
                "goal": "验证补绑落库与跨类型重绑互斥",
                "steps": [
                    { "name": "核心执行", "kind": "implement" },
                    { "name": "收尾", "kind": "verify_gate" }
                ]
            }),
        )
        .unwrap();
        let started: Value = serde_json::from_str(&started_raw).unwrap();
        let run_id = started["id"].as_str().unwrap().to_string();
        let step0_id = started["steps"][0]["id"].as_str().unwrap().to_string();
        assert!(started["steps"][0]["linkedTaskId"].is_null());
        assert!(started["steps"][0]["linkedTeamId"].is_null());

        let make_input = |title: &str| DispatchTaskInput {
            project_id: "proj-wf-rebind".into(),
            title: title.into(),
            prompt: title.into(),
            isolation: Some("direct".into()),
            mode: Some("auto".into()),
            model: None,
            provider: Some("agy".into()),
            attachment_ids: vec![],
            depends_on: vec![],
            allow_mode_escalation: false,
            native_team: false,
            team_id: None,
            member_name: None,
            share_workdir_from_task_id: None,
            extra_dirs: vec![],
            start_immediately: false,
        };

        // 1. Linking an existing standalone task to an unlinked step must persist into
        //    `workflow_steps` AND broadcast `workflow-run-updated` (never shadowed by read hydration).
        let unlinked_task = orch
            .dispatch_task_with_options(make_input("补绑任务A"), TaskDispatchOptions::default())
            .unwrap();
        host.0.lock().unwrap().clear();
        let linked = orch
            .link_task_to_workflow(&unlinked_task.id, Some(&run_id), None)
            .unwrap();
        assert_eq!(linked.workflow_run_id.as_deref(), Some(run_id.as_str()));
        assert_eq!(linked.workflow_step_id.as_deref(), Some(step0_id.as_str()));
        assert!(
            host.0
                .lock()
                .unwrap()
                .iter()
                .any(|(evt, payload)| evt == "workflow-run-updated"
                    && payload["workflowRun"]["steps"][0]["linkedTaskId"] == unlinked_task.id
                    && payload["workflowRun"]["steps"][0]["linkedTeamId"].is_null()),
            "link_task_to_workflow must broadcast workflow-run-updated for previously unlinked step"
        );
        // Clear `tasks.workflow_step_id` directly to prove `workflow_steps.linked_task_id` itself
        // was persisted rather than hydrated on read.
        db.update_task_workflow_link(&unlinked_task.id, None, None)
            .unwrap();
        let persisted = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(
            persisted.steps[0].linked_task_id.as_deref(),
            Some(unlinked_task.id.as_str())
        );
        assert_eq!(persisted.steps[0].linked_team_id, None);

        // 2. Rebinding a task-linked step to a team via MCP `create_team` (omitting `project`
        //    to also verify inheritance from `workflow_run.project_id`) must set `linked_team_id`
        //    and clear the stale `linked_task_id`.
        host.0.lock().unwrap().clear();
        let team_raw = crate::mcp::master_tools::execute_tool(
            &orch,
            "create_team",
            &json!({
                "title": "重绑写审小队",
                "goal": "接管步骤0",
                "workflow_run_id": run_id,
                "workflow_step_id": step0_id,
                "members": [
                    {
                        "member_name": "coder",
                        "prompt": "do work",
                        "isolation": "direct",
                        "start_immediately": false
                    }
                ]
            }),
        )
        .unwrap();
        let team_val: Value = serde_json::from_str(&team_raw).unwrap();
        let team_id = team_val["team_id"].as_str().unwrap().to_string();
        let member_task_id = team_val["members"][0]["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(team_val["members"][0]["project"], "rebind-demo");
        let after_team_rebind = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(
            after_team_rebind.steps[0].linked_team_id.as_deref(),
            Some(team_id.as_str())
        );
        assert_eq!(after_team_rebind.steps[0].linked_task_id, None);
        assert!(
            host.0
                .lock()
                .unwrap()
                .iter()
                .any(|(evt, payload)| evt == "workflow-run-updated"
                    && payload["workflowRun"]["steps"][0]["linkedTeamId"] == team_id
                    && payload["workflowRun"]["steps"][0]["linkedTaskId"].is_null()),
            "rebinding step from task to team must broadcast cleared linkedTaskId"
        );

        // 3. Rebinding that team-linked step back to a standalone task via `link_task_to_workflow`
        //    must clear the stale `linked_team_id`.
        let replacement_task = orch
            .dispatch_task_with_options(make_input("替代独立任务B"), TaskDispatchOptions::default())
            .unwrap();
        host.0.lock().unwrap().clear();
        orch.link_task_to_workflow(&replacement_task.id, Some(&run_id), Some(&step0_id))
            .unwrap();
        let after_task_rebind = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(
            after_task_rebind.steps[0].linked_task_id.as_deref(),
            Some(replacement_task.id.as_str())
        );
        assert_eq!(after_task_rebind.steps[0].linked_team_id, None);
        assert!(
            host.0
                .lock()
                .unwrap()
                .iter()
                .any(|(evt, payload)| evt == "workflow-run-updated"
                    && payload["workflowRun"]["steps"][0]["linkedTaskId"] == replacement_task.id
                    && payload["workflowRun"]["steps"][0]["linkedTeamId"].is_null()),
            "rebinding step from team to task via link_task_to_workflow must clear linkedTeamId"
        );

        // 4. Rebinding via team-member `link_task_to_workflow` restores team & clears task,
        //    then dispatching a new standalone task directly onto the same step clears team again.
        orch.link_task_to_workflow(&member_task_id, Some(&run_id), Some(&step0_id))
            .unwrap();
        let after_member_rebind = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(
            after_member_rebind.steps[0].linked_team_id.as_deref(),
            Some(team_id.as_str())
        );
        assert_eq!(after_member_rebind.steps[0].linked_task_id, None);

        let direct_retry_task = orch
            .dispatch_task_with_options(
                make_input("重试独立任务C"),
                TaskDispatchOptions {
                    workflow_run_id: Some(run_id.clone()),
                    workflow_step_id: Some(step0_id.clone()),
                    ..TaskDispatchOptions::default()
                },
            )
            .unwrap();
        let after_dispatch_rebind = orch.get_workflow_run(&run_id).unwrap().unwrap();
        assert_eq!(
            after_dispatch_rebind.steps[0].linked_task_id.as_deref(),
            Some(direct_retry_task.id.as_str())
        );
        assert_eq!(after_dispatch_rebind.steps[0].linked_team_id, None);

        // 5. Advancing the task-linked step with an explicit `linked_team_id` clears `linked_task_id`.
        let advanced_raw = execute_tool(
            &orch,
            "advance_workflow_step",
            &json!({
                "workflow_run_id": run_id,
                "step_index": 0,
                "outcome": "passed",
                "linked_team_id": team_id
            }),
        )
        .unwrap();
        let advanced_wf: Value = serde_json::from_str(&advanced_raw).unwrap();
        assert_eq!(advanced_wf["steps"][0]["linkedTeamId"], team_id);
        assert!(advanced_wf["steps"][0]["linkedTaskId"].is_null());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
