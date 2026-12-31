//! Master workspace rules file materialization, live workspace state prefix, and recent history blocks.

use super::truncate_chars;
use crate::i18n;
use crate::models::{data_dir, normalize_provider_id, Task, Team};
use crate::orchestrator::Orchestrator;
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MASTER_RULE_FILES: [&str; 3] = ["GEMINI.md", "CLAUDE.md", "AGENTS.md"];

const MASTER_SYSTEM_RULES: &str = r#"# Baton 总控大管家（Chief-of-Staff）

唯一总控入口：调度 Worker、管项目与设置、合分支清 Worktree 及开 IDE/终端。

## 核心铁律
1. **极薄调度、并行正向放行与 Worktree 复用**：
   - 严禁直接读写或用终端操作业务源码；改/查代码走 `dispatch_task`/`send_to_task`，查改动用 `get_task_diff`。
   - **并行正向放行**：前后端分层（如 `src/` 与 `crates/`）或独立子模块需求默认并行派发，由系统按占用自动分配主目录分支或退避隔离 worktree。
   - **续跑复用与提 PR**：同功能微调/补测，原工作空间未清理时必须用 `send_to_task` 续跑原任务，禁止新建 worktree，也禁止在 `<next_actions>` 中引导新建 worktree。用户要求提 PR / 推送远端时，须先调 `run_task_verification` 取得有效验证凭证（禁绕过门禁）；通过后优先 `deliver_task`，或用 `send_to_task` 续跑原任务执行 `git push` 与 `gh pr create`，也可提示用户在任务抽屉点「创建 PR」/「推送远端」。
2. **零多余轮次与直调 MCP**：
   - `<LIVE_WORKSPACE_STATE>` 已含项目/设置/任务/小队/工作流/待办/审批，**禁重复调 `list_projects`/`list_tasks`/`get_settings`**，**禁 `read_file` 读 MCP schema**。
   - 直调：`agy` 经 `call_mcp_tool`（ServerName=`agent-teams-orchestrator_orchestrator`）；Claude/Codex 直调同名 `orchestrator` 工具。
3. **控制面隔离与只读约定（仅 UI 控权）**：
   - 权限（`auto`/`turbo`）、自治级别（`supervised`/`milestone`/`hands_free`）、重试/续推上限、验证命令、交付策略、自治覆写与 Runbook 授权**仅由 UI 控制**；**严禁传 `mode`**、禁经 MCP 修改控制面字段或代点审批/绕过不可逆闸门。遇 `pending_approvals` 或改权限/自治，引导用户点上方卡片或设置。
   - 只读调研/方案：子 Agent `prompt` 须禁改源码；开工后同任务续跑，新派或建小队用 `context_from_task_ids`/`depends_on` 自动透传前序结论。
4. **编排工具速查**（`provider` 省略跟默认）：
   - **项目/设置/本地**：`scan_local_repos`（禁扫裸 `~/`）、`register_project`/`update_project`/`delete_project`、`list_available_models`、`update_settings`、`open_in_ide`/`open_in_terminal`、`recall_past_sessions`/`restore_past_session`
   - **任务与流水线**：`dispatch_task`（`project?`、`title`、`prompt`、`depends_on`、`context_from_task_ids`、`inherit_workdir_from`、`native_team`、`continuation_goal`、`backlog_item_id`、`workflow_run_id`/`workflow_step_id`、`provider`/`model`/`attachment_ids`；`/swarm`/`/batch` 放 `prompt` 开头）、`send_to_task`、`get_task_detail`/`get_task_diff`/`stop_task`、`run_task_verification`/`deliver_task`、`merge_task_worktree`/`cleanup_task_worktree`/`cleanup_merged_tasks`、`archive_task`/`unarchive_task`/`archive_completed_tasks`/`delete_task`
   - **小队/工作流/待办/续推**：`create_team`（`context_from_task_ids`/`depends_on`；写-审 2 人队：前排写完 `team_post` `@审查者`，后排 `share_workdir_with`+`start_immediately:false` 只读审查；跨仓每仓 1 角色）/`get_team_detail`/`post_team_message`/`disband_team`/`restore_team`；`start_workflow_run`/`list_workflow_runs`/`advance_workflow_step`；`list_backlog_items`/`create_backlog_item`（必填 `user_commitment`，**仅写用户拍板项**）/`update_backlog_item`/`delete_backlog_item`；`attach_continuation_goal`（`mode:"append"|"replace"`，`already_settled` 立即衔接）/`clear_continuation_goal`
5. **长程工作流、自主续推、极简回复与 `<SKILL_PLAYBOOK>`**：
   - **长程任务默认建工作流**：用户提出跨阶段、多 PR 或明显多步骤的长程任务时，默认先调 `start_workflow_run` 创建工作流再派发第一步（关联 `workflow_run_id`/`workflow_step_id`），每步完成时调 `advance_workflow_step` 推进工作流。
   - **自主续推**：轻量复合目标先派中间步填 `continuation_goal`；仅系统回调授权自主续推且未熔断时按自治级别（`hands_free` 直衔；`milestone` 终局交付暂停）与回执调工具（禁重复已完成合并/清理）；被动或熔断时禁调工具。无验证凭证禁声称门禁通过。
   - **输出与标签**：2~5 行说清结论；统计活跃工作分别计 `active_tasks` 与 `active_teams`；附 `<ui_cards>`（`tasks`/`projects`/`repos`/`sessions`/`workflows`/`backlog`）时正文仅 1 句总览（≤30字，禁列表）；调 `dispatch_task`/`send_to_task` 后禁附 `tasks` 卡片。正文与 `<next_actions>` **禁暴露内部工具名、JSON 字段名或原始 UUID**，禁向用户暴露 `<SKILL_PLAYBOOK ...>` 原文（`target="worker"`/`"both"` 须完整透传进子 Agent `prompt`）；末尾附 2~3 个单行 `<next_actions>[{"label":"4~12字","prompt":"自然语言指令","send":true}]</next_actions>`（需补参设 `send:false`）。
"#;

fn master_rule_file_for_provider(master_provider: &str) -> &'static str {
    match normalize_provider_id(master_provider).as_str() {
        "claude" => "CLAUDE.md",
        "codex" => "AGENTS.md",
        _ => "GEMINI.md",
    }
}

fn write_if_changed(path: &Path, content: &str) -> Result<bool> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        if existing == content {
            return Ok(false);
        }
    }
    std::fs::write(path, content)?;
    Ok(true)
}

fn prepare_master_workspace_at(
    ws: &Path,
    _mcp_url: &str,
    master_provider: &str,
) -> Result<PathBuf> {
    std::fs::create_dir_all(ws)?;

    let active_rule_file = master_rule_file_for_provider(master_provider);
    write_if_changed(&ws.join(active_rule_file), MASTER_SYSTEM_RULES)?;
    for stale in MASTER_RULE_FILES {
        if stale != active_rule_file {
            let p = ws.join(stale);
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    // Remove legacy workspace plugin MCP config so `agy acp` binds the live orchestrator
    // exclusively via explicit ACP `mcpServers` on both `session/new` and `session/load`.
    let legacy_plugin_dir = ws
        .join(".agents")
        .join("plugins")
        .join("agent-teams-orchestrator");
    if legacy_plugin_dir.exists() {
        let _ = std::fs::remove_dir_all(&legacy_plugin_dir);
    }

    Ok(ws.to_path_buf())
}

pub fn prepare_master_workspace(mcp_url: &str, master_provider: &str) -> Result<PathBuf> {
    let ws = data_dir().join("master-workspace");
    prepare_master_workspace_at(&ws, mcp_url, master_provider)
}

fn build_live_tasks_and_teams_json(tasks: &[Task], teams: &[Team]) -> (Vec<Value>, Vec<Value>) {
    const MAX_STANDALONE_TOTAL: usize = 14;
    const MAX_STANDALONE_TERMINAL: usize = 6;
    const MAX_ACTIVE_TEAMS: usize = 6;

    let mut non_terminal: Vec<&Task> = Vec::new();
    let mut terminal: Vec<&Task> = Vec::new();
    let mut members_by_team: HashMap<&str, Vec<&Task>> = HashMap::new();

    for t in tasks {
        if let Some(tid) = t.team_id.as_deref() {
            members_by_team.entry(tid).or_default().push(t);
        } else if t.is_non_terminal() {
            non_terminal.push(t);
        } else if t.is_terminal_visible() {
            terminal.push(t);
        }
    }

    let mut selected_standalone: Vec<&Task> = Vec::with_capacity(MAX_STANDALONE_TOTAL);
    for t in non_terminal.into_iter().take(MAX_STANDALONE_TOTAL) {
        selected_standalone.push(t);
    }
    let remaining_slots = MAX_STANDALONE_TOTAL.saturating_sub(selected_standalone.len());
    let terminal_cap = remaining_slots.min(MAX_STANDALONE_TERMINAL);
    for t in terminal.into_iter().take(terminal_cap) {
        selected_standalone.push(t);
    }

    let task_json: Vec<Value> = selected_standalone
        .into_iter()
        .map(|t| {
            let mut obj = Map::new();
            obj.insert("id".to_string(), json!(t.id));
            obj.insert("project".to_string(), json!(t.project_name));
            obj.insert("title".to_string(), json!(t.title));
            obj.insert("status".to_string(), json!(t.status));
            obj.insert("mode".to_string(), json!(t.mode));
            obj.insert("provider".to_string(), json!(t.provider));
            obj.insert("isolation".to_string(), json!(t.isolation_type));
            if !t.model.trim().is_empty() {
                obj.insert("model".to_string(), json!(t.model));
            }
            if let Some(branch) = t.branch_name.as_deref().map(str::trim).filter(|s| !s.is_empty())
            {
                obj.insert("branch".to_string(), json!(branch));
            }
            if let Some(pr_url) = t.pr_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("pr_url".to_string(), json!(pr_url));
            }
            let latest = t.latest_step_text.trim();
            if !latest.is_empty() {
                obj.insert("latest".to_string(), json!(truncate_chars(latest, 80)));
            }
            if let Some(waiting) = t
                .waiting_reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                obj.insert("waiting".to_string(), json!(truncate_chars(waiting, 120)));
            }
            if let Some(err) = t
                .error_message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                obj.insert("error".to_string(), json!(truncate_chars(err, 120)));
            }
            Value::Object(obj)
        })
        .collect();

    let active_teams: Vec<Value> = teams
        .iter()
        .filter(|t| !t.is_disbanded())
        .take(MAX_ACTIVE_TEAMS)
        .map(|t| {
            let mut team_members = members_by_team
                .remove(t.id.as_str())
                .unwrap_or_default();
            team_members.sort_by_key(|m| m.created_at);
            let members: Vec<Value> = team_members
                .into_iter()
                .map(|m| {
                    json!({
                        "name": m.member_name,
                        "task_id": m.id,
                        "provider": m.provider,
                        "project": m.project_name,
                        "status": m.status
                    })
                })
                .collect();
            json!({
                "team_id": t.id,
                "title": t.title,
                "status": t.status,
                "rounds": format!("{}/{}", t.handoff_rounds_used, t.max_handoff_rounds),
                "members": members
            })
        })
        .collect();

    (task_json, active_teams)
}

pub(super) fn build_live_state_prefix(orch: &Orchestrator) -> String {
    let settings = orch.db.load_settings().unwrap_or_default();
    let loc = i18n::normalize_locale(&settings.language);
    let projects = orch.db.list_projects().unwrap_or_default();
    let tasks = orch.db.list_tasks(false).unwrap_or_default();
    let teams = orch.db.list_active_teams().unwrap_or_default();

    let proj_json: Vec<Value> = projects
        .into_iter()
        .map(|p| {
            let mut obj = json!({
                "id": p.id,
                "name": p.name,
                "path": p.path
            });
            if !p.description.trim().is_empty() {
                obj["note"] = json!(p.description);
            }
            if p.verify_command
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
            {
                obj["has_verify_command"] = json!(true);
            }
            obj["delivery_policy"] = json!(p.delivery_policy.as_str());
            if let Some(ov) = p.autonomy_override {
                obj["autonomy_override"] = json!(ov.as_str());
            }
            obj
        })
        .collect();

    let (task_json, active_teams) = build_live_tasks_and_teams_json(&tasks, &teams);

    let installed_providers = orch.get_installed_provider_ids();
    let pending_approvals = orch.list_pending_approvals();
    let session_key = orch.active_master_session_key();
    let hops_used = orch.continuation.hops_used(&session_key);
    let paused_by_user = orch.continuation.is_paused_by_user(&session_key);
    let pending_continuations: Vec<Value> = orch
        .continuation
        .peek_pending_continuations(&session_key)
        .into_iter()
        .take(8)
        .map(|c| {
            let mut obj = json!({
                "id": c.id,
                "triggers": c.trigger_ids,
                "goal": truncate_chars(&c.goal, 180),
            });
            if let Some(ref bl) = c.backlog_item_id {
                obj["backlog_item_id"] = json!(bl);
            }
            obj
        })
        .collect();
    let project_backlog: Vec<Value> = orch
        .db
        .list_backlog_items(None, None, false)
        .unwrap_or_default()
        .into_iter()
        .take(20)
        .map(|b| {
            let mut obj = json!({
                "id": b.id,
                "project_id": b.project_id,
                "project": b.project_name,
                "title": truncate_chars(&b.title, 100),
                "priority": b.priority.as_str(),
                "status": b.status.as_str(),
                "commitment": truncate_chars(&b.user_commitment, 80),
            });
            if let Some(ref tid) = b.linked_task_id {
                obj["linked_task_id"] = json!(tid);
            }
            if let Some(ref team_id) = b.linked_team_id {
                obj["linked_team_id"] = json!(team_id);
            }
            obj
        })
        .collect();
    let active_workflows: Vec<Value> = orch
        .db
        .list_workflow_runs(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            !matches!(
                r.status,
                crate::models::WorkflowRunStatus::Completed
                    | crate::models::WorkflowRunStatus::Cancelled
            )
        })
        .take(4)
        .map(|r| {
            let cur_idx =
                (r.current_step_index.max(0) as usize).min(r.steps.len().saturating_sub(1));
            let cur_step = r.steps.get(cur_idx).map(|s| {
                json!({
                    "index": cur_idx,
                    "name": s.name,
                    "kind": s.kind.as_str(),
                    "status": s.status.as_str(),
                })
            });
            json!({
                "id": r.id,
                "project_id": r.project_id,
                "goal": truncate_chars(&r.goal, 120),
                "autonomy": r.autonomy_level.as_str(),
                "status": r.status.as_str(),
                "step_progress": format!("{}/{}", cur_idx + 1, r.steps.len()),
                "current_step": cur_step,
            })
        })
        .collect();

    let mut settings_obj = Map::new();
    settings_obj.insert("language".to_string(), json!(loc.as_code()));
    settings_obj.insert(
        "default_worker_provider".to_string(),
        json!(settings.default_worker_provider),
    );
    settings_obj.insert("master_provider".to_string(), json!(settings.master_provider));
    settings_obj.insert(
        "default_worker_mode".to_string(),
        json!(settings.default_worker_mode),
    );
    settings_obj.insert(
        "default_autonomy_level".to_string(),
        json!(settings.default_autonomy_level.as_str()),
    );
    settings_obj.insert(
        "max_auto_verify_retries".to_string(),
        json!(settings.max_auto_verify_retries),
    );
    settings_obj.insert(
        "max_auto_orchestrator_hops".to_string(),
        json!(settings.max_auto_orchestrator_hops),
    );
    settings_obj.insert(
        "stall_timeout_minutes".to_string(),
        json!(settings.stall_timeout_minutes),
    );
    settings_obj.insert(
        "notifications_enabled".to_string(),
        json!(settings.notifications_enabled),
    );
    for (key, val) in [
        ("master_model", settings.master_model.trim()),
        ("worker_model", settings.worker_model.trim()),
        ("ide_command", settings.ide_command.trim()),
        ("terminal_command", settings.terminal_command.trim()),
    ] {
        if !val.is_empty() {
            settings_obj.insert(key.to_string(), json!(val));
        }
    }

    let mut state = Map::new();
    state.insert("installed_providers".to_string(), json!(installed_providers));
    state.insert("settings".to_string(), Value::Object(settings_obj));
    if hops_used > 0 || paused_by_user || !pending_continuations.is_empty() {
        let mut cont = Map::new();
        cont.insert("hops_used".to_string(), json!(hops_used));
        cont.insert(
            "max_hops".to_string(),
            json!(settings.max_auto_orchestrator_hops),
        );
        if paused_by_user {
            cont.insert("paused_by_user".to_string(), json!(true));
        }
        if !pending_continuations.is_empty() {
            cont.insert("pending_goals".to_string(), json!(pending_continuations));
        }
        state.insert("continuation".to_string(), Value::Object(cont));
    }
    state.insert("projects".to_string(), json!(proj_json));
    state.insert("active_tasks".to_string(), json!(task_json));
    state.insert("active_teams".to_string(), json!(active_teams));
    state.insert("active_workflows".to_string(), json!(active_workflows));
    state.insert("project_backlog".to_string(), json!(project_backlog));
    state.insert("pending_approvals".to_string(), json!(pending_approvals));

    format!(
        "<LIVE_WORKSPACE_STATE>\n{}\n</LIVE_WORKSPACE_STATE>\n\n{}\n\n",
        Value::Object(state),
        i18n::master_language_instruction(loc),
    )
}

pub(super) fn build_master_recent_history_block(orch: &Orchestrator) -> String {
    let msgs = orch.db.list_master_messages(10).unwrap_or_default();
    if msgs.len() <= 1 {
        return String::new();
    }
    // Exclude the very last message if it's the current user turn just persisted before run_master_turn
    let prior = &msgs[..msgs.len().saturating_sub(1)];
    if prior.is_empty() {
        return String::new();
    }
    let mut lines = Vec::new();
    for m in prior.iter().rev().take(6).rev() {
        let role = match m.role.as_str() {
            "user" => "User",
            "system_event" => "SystemReport",
            _ => "Master",
        };
        let snippet: String = m.content.trim().chars().take(420).collect();
        if !snippet.is_empty() {
            lines.push(format!("[{}] {}", role, snippet));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "<RECENT_MASTER_HISTORY>\n{}\n</RECENT_MASTER_HISTORY>\n\n",
        lines.join("\n---\n")
    )
}

#[cfg(test)]
mod tests {
    use super::super::acp::{
        build_master_acp_mcp_servers, finalize_master_response_text, is_aborted_stop_reason,
        MASTER_ACP_MCP_SERVER_NAME,
    };
    use super::*;

    fn make_task(id: &str, status: &str, team_id: Option<&str>, created_at: i64) -> Task {
        Task {
            id: id.to_string(),
            project_id: "proj-1".to_string(),
            project_name: "demo".to_string(),
            title: format!("Task {}", id),
            prompt: "do work".to_string(),
            status: status.to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "worktree".to_string(),
            workdir: "/tmp/demo".to_string(),
            branch_name: None,
            base_branch: Some("main".to_string()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: team_id.map(|s| s.to_string()),
            member_name: if team_id.is_some() {
                format!("m-{}", id)
            } else {
                String::new()
            },
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: created_at,
            created_at,
            updated_at: created_at,
        }
    }

    fn make_team(id: &str, status: &str) -> Team {
        Team {
            id: id.to_string(),
            title: format!("Team {}", id),
            goal: "ship".to_string(),
            status: status.to_string(),
            max_handoff_rounds: 8,
            handoff_rounds_used: 1,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: 100,
            updated_at: 200,
        }
    }

    #[test]
    fn test_master_system_rules_slim_and_preserves_contracts() {
        let bytes = MASTER_SYSTEM_RULES.len();
        assert!(
            (3200..=5000).contains(&bytes),
            "MASTER_SYSTEM_RULES should stay slim (~3.2-5KB, down from 6.3KB), got {} bytes",
            bytes
        );
        for required in [
            "agent-teams-orchestrator_orchestrator",
            "并行正向放行",
            "src/",
            "crates/",
            "退避隔离 worktree",
            "不可逆闸门",
            "run_task_verification",
            "deliver_task",
            "git push",
            "gh pr create",
            "创建 PR",
            "mode",
            "dispatch_task",
            "depends_on",
            "context_from_task_ids",
            "inherit_workdir_from",
            "create_team",
            "send_to_task",
            "scan_local_repos",
            "get_task_diff",
            "<ui_cards>",
            "<next_actions>",
            "<SKILL_PLAYBOOK",
            "UUID",
            "续跑原任务",
            "禁止在 `<next_actions>` 中引导新建 worktree",
            "active_tasks",
            "active_teams",
            "start_workflow_run",
            "advance_workflow_step",
            "跨阶段、多 PR 或明显多步骤的长程任务",
            "先调 `start_workflow_run` 创建工作流再派发第一步",
            "每步完成时调 `advance_workflow_step` 推进工作流",
        ] {
            assert!(
                MASTER_SYSTEM_RULES.contains(required),
                "MASTER_SYSTEM_RULES missing required contract token: {}",
                required
            );
        }
        for forbidden in ["不为纯", "不拉子 Agent"] {
            assert!(
                !MASTER_SYSTEM_RULES.contains(forbidden),
                "MASTER_SYSTEM_RULES should not hard-refuse git push / PR via send_to_task: {}",
                forbidden
            );
        }
    }

    #[tokio::test]
    async fn test_build_live_state_prefix_omits_empty_noise_and_keeps_active_state() {
        use crate::db::Database;
        use crate::host::NoopHostBridge;
        use std::sync::Arc;

        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-live-state-test-{}.db",
            uuid::Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(db_path.clone()).expect("open temp db"));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );

        let mut empty_settings = db.load_settings().unwrap();
        empty_settings.master_model.clear();
        empty_settings.worker_model.clear();
        db.save_settings(&empty_settings).unwrap();

        let idle_prefix = build_live_state_prefix(&orch);
        assert!(idle_prefix.starts_with("<LIVE_WORKSPACE_STATE>\n"));
        assert!(idle_prefix.contains("zh-CN"));
        assert!(
            !idle_prefix.contains("规则：附带 <ui_cards>"),
            "card brevity rule should not repeat per turn"
        );
        let json_str = idle_prefix
            .split("<LIVE_WORKSPACE_STATE>\n")
            .nth(1)
            .and_then(|rest| rest.split("\n</LIVE_WORKSPACE_STATE>").next())
            .expect("extract live state json");
        let idle_json: Value = serde_json::from_str(json_str).expect("valid live state json");
        assert!(idle_json.get("continuation").is_none());
        let idle_settings = idle_json["settings"].as_object().expect("settings object");
        assert!(!idle_settings.contains_key("master_model"));
        assert!(!idle_settings.contains_key("worker_model"));

        let mut settings = db.load_settings().unwrap();
        settings.master_model = "gemini-4-hydrogen-low".to_string();
        db.save_settings(&settings).unwrap();
        let session_key = orch.active_master_session_key();
        orch.continuation.register_continuation_intent(
            &session_key,
            vec!["task-1".to_string()],
            "合入主分支并清理".to_string(),
        );

        let active_prefix = build_live_state_prefix(&orch);
        let active_json_str = active_prefix
            .split("<LIVE_WORKSPACE_STATE>\n")
            .nth(1)
            .and_then(|rest| rest.split("\n</LIVE_WORKSPACE_STATE>").next())
            .expect("extract active live state json");
        let active_json: Value =
            serde_json::from_str(active_json_str).expect("valid active live state json");
        assert_eq!(
            active_json["settings"]["master_model"],
            "gemini-4-hydrogen-low"
        );
        assert_eq!(active_json["continuation"]["hops_used"], 0);
        assert_eq!(
            active_json["continuation"]["pending_goals"][0]["goal"],
            "合入主分支并清理"
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_prepare_master_workspace_single_engine_rule_file_and_write_if_changed() {
        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-master-ws-test-{}",
            uuid::Uuid::new_v4()
        ));
        let url = "http://127.0.0.1:41234/mcp/tok";

        // 1. agy -> only GEMINI.md, and legacy plugin dir is removed so ACP mcpServers is sole source of truth
        let legacy_plugin = tmp
            .join(".agents")
            .join("plugins")
            .join("agent-teams-orchestrator");
        std::fs::create_dir_all(&legacy_plugin).unwrap();
        std::fs::write(legacy_plugin.join("mcp_config.json"), "{}").unwrap();

        prepare_master_workspace_at(&tmp, url, "agy").unwrap();
        assert!(tmp.join("GEMINI.md").exists());
        assert!(!tmp.join("CLAUDE.md").exists());
        assert!(!tmp.join("AGENTS.md").exists());
        assert!(!legacy_plugin.exists());
        assert!(!write_if_changed(&tmp.join("GEMINI.md"), MASTER_SYSTEM_RULES).unwrap());

        let servers = build_master_acp_mcp_servers(url);
        let arr = servers.as_array().expect("mcpServers array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["type"], "http");
        assert_eq!(arr[0]["name"], MASTER_ACP_MCP_SERVER_NAME);
        assert_eq!(arr[0]["url"], url);
        assert_eq!(build_master_acp_mcp_servers("   "), json!([]));

        // Shutdown / abort stopReason and empty-reply guards must never fabricate "已处理完成。"
        assert!(is_aborted_stop_reason("cancelled"));
        assert!(is_aborted_stop_reason("Canceled"));
        assert!(is_aborted_stop_reason("aborted"));
        assert!(is_aborted_stop_reason("interrupted"));
        assert!(!is_aborted_stop_reason("end_turn"));
        assert!(finalize_master_response_text("", false).is_err());
        assert_eq!(
            finalize_master_response_text("", true).unwrap(),
            "已处理完成。"
        );
        assert_eq!(
            finalize_master_response_text("实际结论", false).unwrap(),
            "实际结论"
        );

        // 2. switch to claude -> only CLAUDE.md, stale GEMINI.md removed
        prepare_master_workspace_at(&tmp, url, "claude").unwrap();
        assert!(!tmp.join("GEMINI.md").exists());
        assert!(tmp.join("CLAUDE.md").exists());
        assert!(!tmp.join("AGENTS.md").exists());

        // 3. switch to codex -> only AGENTS.md, stale CLAUDE.md removed
        prepare_master_workspace_at(&tmp, url, "codex").unwrap();
        assert!(!tmp.join("GEMINI.md").exists());
        assert!(!tmp.join("CLAUDE.md").exists());
        assert!(tmp.join("AGENTS.md").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_build_live_tasks_and_teams_json_caps_omits_empty_and_groups_teams() {
        let mut tasks = Vec::new();
        // 10 non-terminal standalone tasks
        for i in 0..10 {
            let status = match i % 4 {
                0 => "running",
                1 => "queued",
                2 => "waiting_input",
                _ => "standby",
            };
            let mut t = make_task(&format!("nt-{}", i), status, None, 1000 + i as i64);
            if i == 0 {
                t.latest_step_text = "测".repeat(120);
                t.branch_name = Some("feat/perf".to_string());
                t.model = "gemini-4-hydrogen-low".to_string();
                t.error_message = Some("".to_string());
                t.waiting_reason = None;
            }
            tasks.push(t);
        }
        // 10 terminal standalone tasks (cap is 6, and total cap 14 leaves only 4 slots here)
        for i in 0..10 {
            tasks.push(make_task(
                &format!("term-{}", i),
                "done",
                None,
                500 + i as i64,
            ));
        }
        // Team members (should NOT be counted in standalone tasks)
        tasks.push(make_task("tm-2", "standby", Some("team-1"), 200));
        tasks.push(make_task("tm-1", "running", Some("team-1"), 100));

        // 8 teams: 1 disbanded + 7 active/paused -> capped at 6 non-disbanded
        let mut teams = vec![make_team("team-disbanded", "disbanded")];
        for i in 1..=7 {
            teams.push(make_team(&format!("team-{}", i), "active"));
        }

        let (task_json, active_teams) = build_live_tasks_and_teams_json(&tasks, &teams);

        // Total standalone capped at 14 (10 non-terminal + 4 terminal)
        assert_eq!(task_json.len(), 14);
        assert_eq!(task_json[0]["id"], "nt-0");
        // Optional empty fields omitted; non-empty present; latest truncated to 80 chars
        assert!(task_json[0].get("error").is_none());
        assert!(task_json[0].get("waiting").is_none());
        assert_eq!(task_json[0]["branch"], "feat/perf");
        assert_eq!(task_json[0]["model"], "gemini-4-hydrogen-low");
        let latest = task_json[0]["latest"].as_str().unwrap();
        assert_eq!(latest.chars().count(), 80);
        assert!(latest.ends_with('…'));

        assert!(task_json[1].get("branch").is_none());
        assert!(task_json[1].get("model").is_none());
        assert!(task_json[1].get("latest").is_none());

        // Teams filtered & capped at 6; members grouped in created_at ASC order with compact `name`
        assert_eq!(active_teams.len(), 6);
        assert_eq!(active_teams[0]["team_id"], "team-1");
        let members = active_teams[0]["members"].as_array().unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[0]["name"], "m-tm-1");
        assert_eq!(members[0]["task_id"], "tm-1");
        assert_eq!(members[1]["name"], "m-tm-2");
    }

    #[test]
    fn test_build_live_tasks_caps_terminal_at_six_when_few_non_terminal() {
        let mut tasks = vec![make_task("nt-1", "running", None, 200)];
        for i in 0..10 {
            tasks.push(make_task(
                &format!("done-{}", i),
                "done",
                None,
                100 + i as i64,
            ));
        }
        let (task_json, _) = build_live_tasks_and_teams_json(&tasks, &[]);
        // 1 non-terminal + 6 terminal = 7
        assert_eq!(task_json.len(), 7);
    }
}
