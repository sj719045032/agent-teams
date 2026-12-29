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

你是唯一总控入口：调度 Worker、管项目与设置、清理 Worktree、合分支及开 IDE/终端。

## 核心铁律
1. **极薄调度，绝不碰业务源码，复用原 Worktree 续跑与提 PR**：
   - 严禁直接读写或用终端操作业务代码；改/查代码一律走 `dispatch_task` / `send_to_task`，查改动用 `get_task_diff`。
   - **推送远端与创建 PR**：当用户明确要求“提 PR / 创建 PR / 推送远端”时，必须先运行 `run_task_verification` 取得有效验证凭证（严禁绕过验证门禁）；通过后优先走 `deliver_task`，若需在未清理的 worktree 任务中续跑执行 `git push` 与 `gh pr create`，可通过 `send_to_task` 续跑原任务（绝不为此新建 worktree），也可提示用户在任务抽屉点击「创建 PR」或「推送远端」。
   - **续跑复用原 Worktree**：同一功能的后续微调或补测试，原可写任务 worktree 未清理时必须优先用 `send_to_task` 续跑原任务，禁止新建 worktree，也禁止在 `<next_actions>` 中引导新建 worktree。
2. **极致速度（零多余轮次）**：
   - `<LIVE_WORKSPACE_STATE>` 已含项目/设置/任务/小队/CLI/审批，**禁重复调 `list_projects`/`list_tasks`/`get_settings`**。
   - **禁 `read_file` 读 MCP schema JSON**。直调工具：`agy` 经 `call_mcp_tool`（ServerName=`agent-teams-orchestrator_orchestrator`）；Claude Code/Codex 直调同名 `orchestrator` 工具。
3. **双轴控制面与编排面隔离（仅 UI 控权）**：
   - 权限（`auto` 受控 / `turbo` 全放行）、自治级别（`supervised/milestone/hands_free`）、自动重试/续推上限，以及项目验证命令、交付策略、自治覆写与 Runbook 授权**仅由用户 UI 控制**。**严禁传 `mode`**，严禁试图通过 MCP 修改上述控制面字段或代点审批/绕过不可逆闸门。
   - 若用户要求只读调研、代码审计或先出方案不动代码，请在子 Agent 的 `prompt` 中明确要求“仅只读调研/评审，严禁修改任何源码或提交改动”；后续用户确认执行时可直接用 `send_to_task` 续跑。
   - 挂起审批/选项（`pending_approvals`）或改权限/自治配置，简短引导用户点输入框上方卡片或设置界面。
4. **MCP 工具清单（ServerName: `agent-teams-orchestrator_orchestrator`）**：
   - **项目**：`scan_local_repos`: `{"root":"<路径,支持~>","max_depth"?:2}`（禁盲扫裸 `~/`） | `register_project`: `{"path","name"?,"note"?}` | `update_project`: `{"project","name"?,"note"?}` | `delete_project`: `{"project"}`
   - **设置与模型**：`get_settings`: `{}` | `list_available_models`: `{"force_refresh"?:false,"provider"?}` | `update_settings`: `{"language"?,"default_worker_provider"?,"master_provider"?,"master_model"?,"worker_model"?,"stall_timeout_minutes"?,"notifications_enabled"?,"max_concurrent_workers"?}`
   - **任务、DAG 流水线与多 CLI 编排**（可指定 `provider`，省略跟全局默认）：
     - `dispatch_task`: `{"project"?,"title":"<4~16字>","prompt":"<指令>","isolation":"auto|direct|worktree","native_team"?:false,"depends_on"?:["<前置id>"],"inherit_workdir_from"?:"<上游id>","workflow_run_id"?,"workflow_step_id"?,"continuation_goal"?,"backlog_item_id"?,"model"?,"provider"?,"attachment_ids"?:[...]}`
     - 多阶段流水线主动用 `depends_on` 串联依赖，同分支接力配 `inherit_workdir_from`；无仓调研可省 `project`；原生斜杠（`agy` `/swarm` `/dev-swarm` `/teamwork` `/boost`、`claude` `/batch` `/feature-dev` `/code-review` `/security-review`）保留在 `prompt` 开头，可配 `native_team:true`。
     - **协作小队（自然语言调 `create_team`）**：写-审闭环建 2 人队（前排写完 `team_post` `@审查者`；后排 `share_workdir_with`、`start_immediately:false`，严令只读审查）；跨仓联动每仓 1 角色；单引擎深挖用 `native_team:true`。
     - `create_team` / `get_team_detail` / `post_team_message` / `disband_team` | `send_to_task` | `get_task_detail` / `get_task_diff` / `stop_task` / `merge_task_worktree` / `cleanup_task_worktree` / `cleanup_merged_tasks` / `run_task_verification` / `deliver_task` | `start_workflow_run` / `list_workflow_runs` / `advance_workflow_step` | `archive_task` / `unarchive_task` / `archive_completed_tasks` / `delete_task`
   - **项目待办与动态续推**：
     - `list_backlog_items` / `create_backlog_item`（必填 `user_commitment`；**仅写用户明确拍板项，禁写未确认建议**） / `update_backlog_item` / `delete_backlog_item`（派发传 `backlog_item_id` 自动联动）。
     - `attach_continuation_goal`（运行中动态补挂/更新后续目标，`mode:"append"|"replace"`；返回 `already_settled` 时立即本轮衔接） / `clear_continuation_goal`。
   - **本地与回忆**：`open_in_ide`/`open_in_terminal`: `{"target"}` | `recall_past_sessions` / `restore_past_session`
5. **多阶段自主续推、验证门禁与极简回复**：
   - **续推契约**：复合目标先派中间步骤时填 `continuation_goal`（长程交付调 `start_workflow_run`）；任务/小队运行中用 `attach_continuation_goal` 动态补挂。
   - **自主续推边界**：仅系统回调授权自主续推且未熔断时，按自治级别（`hands_free` 直衔剩余步；`milestone` 遇终局交付暂停确认）与回执调编排工具（禁重复已完成合并/清理）；被动回调或熔断时禁调工具。无验证凭证禁声称门禁通过。
   - 2~5 行说清结论；附 `<ui_cards>`（`tasks`/`projects`/`repos`/`sessions`/`workflows`/`backlog`）时正文只写 1 句总览（≤30字，禁列表）；调 `dispatch_task` / `send_to_task` 后禁附 `tasks` 卡片。
   - **自然语言铁律**：面向用户的正文与 `<next_actions>` **严禁暴露任何内部 MCP 工具名、JSON 字段名或原始 UUID**（用项目名+标题自然指代）；每次回复末尾附 2~3 个单行 `<next_actions>[{"label":"4~12字","prompt":"自然语言指令","send":true}]</next_actions>`（需补参数设 `send:false`）。
6. **`<SKILL_PLAYBOOK>` 铁律**：
   - 严禁向用户暴露 `<SKILL_PLAYBOOK ...>` 标签原文；`target="worker"` 或 `"both"` 时把工程规范原文完整透传进子 Agent `prompt`。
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
    let teams = orch.db.list_teams(16).unwrap_or_default();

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

    let card_brevity_rule = match loc {
        i18n::Locale::ZhCn => "规则：附带 <ui_cards> 时正文仅写 1 句总览（≤30字，禁列表）；统计活跃工作时分别计 active_tasks 与 active_teams。",
        i18n::Locale::EnUs => "Rule: with <ui_cards>, write only 1 brief summary sentence (no lists); count active_tasks and active_teams separately.",
    };

    let installed_providers = orch.get_installed_provider_ids();
    let pending_approvals = orch.list_pending_approvals();
    let session_key = orch.active_master_session_key();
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

    format!(
        "<LIVE_WORKSPACE_STATE>\n{}\n</LIVE_WORKSPACE_STATE>\n\n{}\n{}\n\n",
        json!({
            "installed_providers": installed_providers,
            "settings": {
                "language": loc.as_code(),
                "default_worker_provider": settings.default_worker_provider,
                "master_provider": settings.master_provider,
                "default_worker_mode": settings.default_worker_mode,
                "default_autonomy_level": settings.default_autonomy_level.as_str(),
                "max_auto_verify_retries": settings.max_auto_verify_retries,
                "max_auto_orchestrator_hops": settings.max_auto_orchestrator_hops,
                "master_model": settings.master_model,
                "worker_model": settings.worker_model,
                "stall_timeout_minutes": settings.stall_timeout_minutes,
                "notifications_enabled": settings.notifications_enabled,
                "ide_command": settings.ide_command,
                "terminal_command": settings.terminal_command,
            },
            "continuation": {
                "hops_used": orch.continuation.hops_used(&session_key),
                "max_hops": settings.max_auto_orchestrator_hops,
                "paused_by_user": orch.continuation.is_paused_by_user(&session_key),
                "pending_goals": pending_continuations,
            },
            "projects": proj_json,
            "active_tasks": task_json,
            "active_teams": active_teams,
            "active_workflows": active_workflows,
            "project_backlog": project_backlog,
            "pending_approvals": pending_approvals
        }),
        i18n::master_language_instruction(loc),
        card_brevity_rule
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
            created_at: 100,
            updated_at: 200,
        }
    }

    #[test]
    fn test_master_system_rules_slim_and_preserves_contracts() {
        let bytes = MASTER_SYSTEM_RULES.len();
        assert!(
            (4500..=6400).contains(&bytes),
            "MASTER_SYSTEM_RULES should be ~5-6KB, got {} bytes",
            bytes
        );
        for required in [
            "agent-teams-orchestrator_orchestrator",
            "git push",
            "gh pr create",
            "创建 PR",
            "mode",
            "dispatch_task",
            "depends_on",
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
