//! Master Orchestration Plane (`/mcp/{token}`).
//! Expresses high-level business intent (`native_team`, `create_team`),
//! never exposes control-plane permission elevation or approval resolution.

mod backlog;
mod projects_settings;
mod schemas;
mod tasks;
mod teams;
mod workflows;

pub(crate) use schemas::tool_definitions;

use crate::mcp::result::ToolExecResult;
use crate::models::is_builtin_workspace_id;
use crate::orchestrator::Orchestrator;
use serde_json::Value;
use std::sync::Arc;

/// Control-plane settings fields strictly reserved for the User UI (`AGENTS.md §1.4`).
/// Any Master MCP `update_settings` payload attempting to supply any of these keys is
/// unconditionally rejected before mutating any state.
pub(super) const PROTECTED_SETTINGS_CONTROL_PLANE_FIELDS: &[&str] = &[
    "default_autonomy_level",
    "defaultAutonomyLevel",
    "autonomy_level",
    "autonomyLevel",
    "max_auto_verify_retries",
    "maxAutoVerifyRetries",
    "max_auto_orchestrator_hops",
    "maxAutoOrchestratorHops",
    "auto_settle_stalled_tools",
    "autoSettleStalledTools",
    "default_worker_mode",
    "defaultWorkerMode",
    "mode",
    "ide_command",
    "ideCommand",
    "terminal_command",
    "terminalCommand",
];

/// Control-plane project fields strictly reserved for the User UI (`AGENTS.md §1.4` & Plan §4).
/// Any Master MCP `register_project` or `update_project` payload attempting to set or overwrite
/// verification commands, delivery policies, autonomy overrides, permission defaults, init scripts,
/// or Runbook authorization is unconditionally rejected.
pub(super) const PROTECTED_PROJECT_CONTROL_PLANE_FIELDS: &[&str] = &[
    "verify_command",
    "verifyCommand",
    "delivery_policy",
    "deliveryPolicy",
    "autonomy_override",
    "autonomyOverride",
    "runbook",
    "runbooks",
    "runbook_authorized",
    "runbookAuthorized",
    "runbook_authorization",
    "runbookAuthorization",
    "authorized_by_user",
    "authorizedByUser",
    "default_mode",
    "defaultMode",
    "mode",
    "init_script",
    "initScript",
];

/// Control-plane task execution fields strictly reserved for the User UI (`AGENTS.md §1.4`).
/// Master MCP `dispatch_task` and `send_to_task` must atomically reject any payload carrying
/// permission mode overrides or permission-bypass flags.
pub(super) const PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS: &[&str] = &[
    "mode",
    "override_mode",
    "overrideMode",
    "force_skip_permissions",
    "forceSkipPermissions",
];

pub(super) const TASK_DETAIL_SUMMARY_MAX_CHARS: usize = 4000;

pub(super) fn reject_protected_control_plane_fields(
    args: &Value,
    protected_fields: &[&str],
    ui_surface: &str,
) -> anyhow::Result<()> {
    let Some(obj) = args.as_object() else {
        return Ok(());
    };
    let rejected: Vec<&str> = protected_fields
        .iter()
        .copied()
        .filter(|field| obj.contains_key(*field))
        .collect();
    if rejected.is_empty() {
        return Ok(());
    }
    Err(anyhow::anyhow!(
        "安全策略限制（控制面隔离）：字段 [{}] 仅允许用户在{}中配置，不可通过 MCP 修改或覆盖。",
        rejected.join(", "),
        ui_surface
    ))
}

pub(super) fn task_matches_project_filter(
    project_id: &str,
    project_name: &str,
    filter: &str,
) -> bool {
    let pf = filter.trim();
    if pf.is_empty() {
        return true;
    }
    if project_id == pf || project_name.eq_ignore_ascii_case(pf) {
        return true;
    }
    if is_builtin_workspace_id(project_id) {
        let lower = pf.to_ascii_lowercase();
        return matches!(lower.as_str(), "general" | "workspace" | "通用" | "通用工作区");
    }
    false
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

pub(super) fn resolve_task_id(orch: &Orchestrator, id_or_prefix: &str) -> anyhow::Result<String> {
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

pub(super) fn truncate_task_detail_summary(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let suffix = "\n…(truncated)";
        let suffix_len = suffix.chars().count();
        if max_chars <= suffix_len {
            return taken;
        }
        let prefix: String = taken.chars().take(max_chars - suffix_len).collect();
        format!("{}{}", prefix.trim_end(), suffix)
    } else {
        taken
    }
}

pub(super) fn parse_attachment_ids(args: &Value) -> Vec<String> {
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

#[cfg(test)]
pub(crate) fn execute_tool(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<String> {
    let result = execute_tool_structured(orch, name, args)?;
    Ok(result.apply_to(orch))
}

pub(super) fn is_async_tool(name: &str) -> bool {
    matches!(name, "run_task_verification" | "deliver_task")
}

pub(super) async fn execute_async_tool_structured(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    workflows::execute_async_workflow_tool(orch, name, args).await
}

pub(crate) fn execute_tool_structured(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "scan_local_repos"
        | "list_projects"
        | "register_project"
        | "update_project"
        | "delete_project"
        | "get_settings"
        | "update_settings"
        | "get_telemetry_summary"
        | "export_diagnostics"
        | "list_available_models"
        | "recall_past_sessions"
        | "restore_past_session" => projects_settings::execute(orch, name, args),

        "dispatch_task"
        | "list_tasks"
        | "get_task_detail"
        | "send_to_task"
        | "get_task_diff"
        | "stop_task"
        | "merge_task_worktree"
        | "cleanup_task_worktree"
        | "cleanup_merged_tasks"
        | "archive_task"
        | "unarchive_task"
        | "archive_completed_tasks"
        | "delete_task"
        | "open_in_ide"
        | "open_in_terminal" => tasks::execute(orch, name, args),

        "create_team" | "get_team_detail" | "post_team_message" | "disband_team"
        | "restore_team" => teams::execute(orch, name, args),

        "start_workflow_run" | "list_workflow_runs" | "advance_workflow_step" => {
            workflows::execute(orch, name, args)
        }

        "list_backlog_items"
        | "create_backlog_item"
        | "update_backlog_item"
        | "delete_backlog_item"
        | "attach_continuation_goal"
        | "clear_continuation_goal" => backlog::execute(orch, name, args),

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
