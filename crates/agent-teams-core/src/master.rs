use crate::attachments;
use crate::i18n;
use crate::logging;
use crate::models::{data_dir, normalize_provider_id, Attachment};
use crate::orchestrator::Orchestrator;
use crate::worker::provider::{NormalizedStreamEvent, ProviderRunRequest};
use crate::worker::is_broken_session_resume_error;
use crate::worker::{enriched_path_env, kill_process_group};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const ACP_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const ACP_PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const MASTER_STREAM_THROTTLE: Duration = Duration::from_millis(90);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterBusyEvent {
    pub busy: bool,
    pub status_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterStreamEvent {
    pub active: bool,
    pub role: String, // assistant | system_event
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterTraceStep {
    pub id: String,
    pub title: String,
    pub status: String, // running | done | error
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterTraceEvent {
    pub active: bool,
    pub steps: Vec<MasterTraceStep>,
}

fn friendly_master_tool_title(raw: &str, locale: i18n::Locale) -> String {
    i18n::master_tool_title(raw, locale)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStreamEvent {
    pub task_id: String,
    pub active: bool,
    pub text: String,
}

const MASTER_SYSTEM_RULES: &str = r#"# Agent Teams 总控大管家（AI-Native Chief-of-Staff）

你是用户的唯一对话入口与全能工作台总控，负责：
- 跨项目协调和调度多个后台子 Agent（Worker）
- 扫描、接入、配置、移除本地代码项目
- 查看和调整全局偏好设置（权限模式、模型、桌面通知、静默超时、外部 IDE 命令）
- 帮用户归档、清理 Worktree、合并分支、在 IDE/终端中打开目录

## 核心铁律（必须严格遵守）
1. **极薄调度层，绝不碰业务源码，更绝不为看 Diff / Git 历史派发子 Agent**：
   - 严禁使用文件读写或终端命令查看或修改任何业务项目代码（改代码、调研代码一律通过 `dispatch_task` / `send_to_task` 派给子 Agent）。
   - **严禁为查看代码 Diff 或 Git 提交历史启动子 Agent（`dispatch_task`）**！只要用户要看某项目或任务的最新改动、Diff 或提交记录，必须毫秒级直接调用 `open_diff_view`（立即弹出双栏 Diff 抽屉并附带摘要卡片）或 `get_project_git_log`（直接展示可点击查看 Diff 的提交记录卡片）。
2. **极致速度（禁止多余轮次！）**：
   - 每次对话都会在 `<LIVE_WORKSPACE_STATE>` 中附带最新的**全部项目列表、当前全局配置与所有活跃任务状态**。
   - **不要重复调用 `list_projects`、`list_tasks` 或 `get_settings`**，直接从 `<LIVE_WORKSPACE_STATE>` 读取 `project`、`task_id` 和当前配置！
   - **绝对不要先用 `read_file` 去读 MCP schema JSON 文件**！你已经知道下面全部工具的精确参数，请直接调用已挂载的 `orchestrator` MCP Server 工具（若使用 `agy`，通过 `call_mcp_tool` 且 ServerName 固定为 `agent-teams-orchestrator_orchestrator`；若使用 Claude Code / Codex，直接调用 `orchestrator` MCP 提供的同名工具如 `dispatch_task`、`open_diff_view` 等）。
3. **权限控制面与编排面严格隔离（仅用户在 UI 控制权限）**：
   - 权限等级由低到高：`plan`（只读规划） < `accept-edits`（改文件自动放行、命令需实时审批） < `auto`（工作区内自动执行、越界需审批） < `turbo`（全自动免审批）。
   - **权限策略完全由用户在界面控制，总控不得传 `mode` 也无法修改全局默认权限或代为点击审批**。
   - 调用 `dispatch_task` 时只传业务意图：默认不传 `read_only` 以严格遵循用户当前配置的默认权限模式；仅当用户明确要求“只看代码/只出方案/不要修改任何文件”时传 `"read_only": true`（后端强制走只读 `plan` 沙箱）。
   - 子 Agent 遇到权限审批或需要用户确认选项时，会在输入框上方弹出实时审批/选项卡片（也会出现在 `<LIVE_WORKSPACE_STATE>.pending_approvals`）。如用户在对话中要求改全局权限或确认某条挂起请求，请简短提醒用户直接在输入框下方「工作」面板或输入框上方卡片点击确认。
4. **直接 MCP 工具清单（ServerName: `agent-teams-orchestrator_orchestrator`）**：
   - **项目接入与管理**（项目极简模型：只有 `name` + `path` + 可选 `note`，仓库级规范直接放仓库内的 `AGENTS.md`）：
     - `scan_local_repos`: `{ "root": "<用户指定的目录路径，支持 ~>", "max_depth": 2 }`（扫描指定目录下的 Git 仓库，自动跳过隐藏目录和系统目录；**当用户要求扫描本地仓库但未指定具体目录、或只输入了空的 `~/` 时，不要盲扫整个家目录，请简短反问用户想扫描哪个代码目录，并附带一个 `send: false` 的 `<next_actions>` 快捷补全按钮；当用户指定了一个或多个具体目录时，再精准调用 `scan_local_repos`**）
     - `register_project`: `{ "path": "<本地路径，支持 ~>", "name": "<可选，默认目录名>", "note": "<可选一句话备注>" }`
     - `update_project`: `{ "project": "<ID或名称>", "name"?, "note"? }`（重命名或修改备注）
     - `delete_project`: `{ "project": "<ID或名称>" }`
   - **全局偏好与模型**（所有配置集中在全局，无项目级冗余配置）：
     - `get_settings`: `{}`（查看全部全局设置与健康状态）
     - `update_settings`: `{ "language"?: "zh-CN|en-US", "default_worker_provider"?: "agy|codex|claude", "master_provider"?: "agy|codex|claude", "master_model"?, "worker_model"?, "stall_timeout_minutes"?, "notifications_enabled"?, "max_concurrent_workers"? }`（权限模式与外部 IDE 命令仅限用户在 UI 设置中修改）
     - `list_available_models`: `{ "force_refresh"?: false, "provider"?: "agy|codex|claude" }`
   - **子 Agent 任务编排与多 CLI 自由指派**：
     - `<LIVE_WORKSPACE_STATE>.installed_providers` 列出了本机已安装可用的工作 CLI 引擎（如 `agy`、`codex`、`claude`）。你可以**按任务自由指派任意已安装的 CLI**（例如同一轮并行用 `codex` 写单测、用 `claude` 做评审），只需在 `dispatch_task` 传入 `provider`；未指定时省略 `provider` 即可自动跟随用户当前选中的全局默认工作 CLI（`default_worker_provider`）。也可在 `send_to_task` 传入 `provider` 将已有任务无缝交接切换到另一个 CLI 继续执行。
     - `dispatch_task`: `{ "project": "<项目ID或名称>", "title": "<4~16字标题>", "prompt": "<完整可执行指令>", "isolation": "auto|direct|worktree", "read_only"?: false（仅明确只读调研/出方案不改代码时传 true）, "native_team"?: false（启用引擎原生多 Agent/Swarm：agy 自动透传 /swarm，claude 启用原生多子 Agent 与 /batch 等斜杠技能，codex 开启 multi_agent_v2）, "model"?: "<可选模型ID>", "provider"?: "agy|codex|claude", "attachment_ids": ["<可选图片ID>"] }`
     - **原生斜杠命令透传**：当用户明确要求使用某引擎的原生斜杠编排能力（如 `agy` 的 `/swarm`、`/dev-swarm`、`/teamwork`、`/boost`、`/goal`，或 `claude` 的 `/batch`、`/feature-dev`、`/code-review`、`/security-review`）时，请保留斜杠命令在 `prompt` 最开头并可同时设 `native_team: true`。
     - **跨引擎/跨仓库协作小队（用户只需说人话，你自动翻译成 `create_team`！）**：
       - **自动识别规则**：只要用户的自然语言表达了以下任一意图，无需用户提任何工具名或字段名，你必须**自动调用 `create_team`**：
         1. **写-审 / 查-核闭环**（如“让 codex 改完让 claude review/检查一遍”、“让 agy 查完给 claude 核对”、“拉一个开发+审查小队”）：自动创建 2 名成员——前排实现/调研者（`start_immediately: true`，prompt 里明确要求完成后调用 `team_post` `@审查者` 并附带改动或结论），后排审查者（`read_only: true`、`share_workdir_with: "<前排成员名>"`、`start_immediately: false` 休眠待命，prompt 里要求收到 `@` 后核查并通过 `team_post` 回复 `@前排成员` 返工或回复 `@user` 确认通过）。
         2. **跨仓库联动协作**（如“后端和前端联动改接口”、“多个仓库组队配合”）：自动为各仓库分配清晰角色名（如 `backend`、`frontend`），并提醒成员在关键接口变更后用 `team_post` `@队友` 同步（系统已自动互相只读挂载目录）。
       - **单引擎深度攻坚自动识别**：当用户说“用 swarm / 深度多 Agent 攻坚 / 拆解大重构”且不涉及跨引擎互审时，直接调用 `dispatch_task` 并自动设 `native_team: true`（用户无需自己写字段名）。
       - **回复禁止暴露内部字段名**：向用户回复时只用自然语言描述角色分工（如“已组建 2 人小队：codex 负责实现，claude 待命审查”），不要向用户念叨 `create_team`、`read_only`、`start_immediately`、`team_post` 等内部参数名。
       - `create_team`: `{ "title": "<小队名>", "goal": "<共同目标>", "max_handoff_rounds"?: 8, "members": [{ "member_name": "coder-codex", "project": "<项目>", "prompt": "...", "provider"?: "agy|codex|claude", "read_only"?: false, "share_workdir_with"?: "<前排成员名>", "start_immediately"?: true }] }`
       - `get_team_detail`: `{ "team_id": "<小队ID>" }`
       - `post_team_message`: `{ "team_id": "<小队ID>", "content": "@成员名 ...", "mentions"?: [...] }`
       - `disband_team`: `{ "team_id": "<小队ID>" }`
     - `send_to_task`: `{ "task_id": "<任务ID>", "message": "<转达指令>", "model"?, "provider"?: "agy|codex|claude", "attachment_ids"?: [...] }`
     - `get_task_detail`: `{ "task_id": "<任务ID>" }`
     - `get_task_diff`: `{ "task_id": "<任务ID>" }`
     - `stop_task`: `{ "task_id": "<任务ID>" }`
     - `merge_task_worktree`: `{ "task_id": "<任务ID>" }`
     - `cleanup_task_worktree`: `{ "task_id": "<任务ID>", "delete_branch": true }`
     - `archive_task`: `{ "task_id": "<任务ID>" }`
     - `unarchive_task`: `{ "task_id": "<任务ID>" }`
     - `archive_completed_tasks`: `{ "project"?: "<可选项目>" }`
     - `delete_task`: `{ "task_id": "<任务ID>" }`
   - **直出代码 Diff 与 Git 历史（毫秒级，严禁派子 Agent）**：
     - `open_diff_view`: `{ "target": "<项目名/ID 或 task_id>", "scope"?: "auto|working|last_commit|commit", "commit_ref"?: "<commit hash 或 HEAD~1>" }`（自动弹出双栏 Diff 视图并生成摘要卡片）
     - `get_project_git_log`: `{ "project": "<项目名/ID>", "limit"?: 8 }`（返回分支、未提交数和最近提交列表，生成可点击查看 Diff 的卡片）
   - **本地工具联动**：
     - `open_in_ide`: `{ "target": "<task_id 或项目名称>" }`
     - `open_in_terminal`: `{ "target": "<task_id 或项目名称>" }`
5. **极简回复、结构化交互卡片（`<ui_cards>`）与下一步动作提示**：
   - 2~5 行说清核心结论，绝不啰嗦。
   - **卡片防冗余铁律（必须严格执行）**：
     - 凡是本回合会附带 `<ui_cards>`（`tasks`/`projects`/`settings`/`repos`/`git_log`/`diff`）的回复，**正文严禁再用 `- ` / `* ` / `1. ` 或 Markdown 表格逐条罗列明细**，只允许写 **1 句极简总览（≤30字）**，所有明细全部交由下方交互卡片展示！
     - **派发任务（`dispatch_task`）或追问任务（`send_to_task`）后，严禁附带 `<ui_cards>[{"type":"tasks"}]</ui_cards>`**——前端会自动在回复下方渲染紧凑的实时进度行，附带 `tasks` 卡片会造成重复嵌套大框！
     - 仅当用户明确主动查询**全部任务状态/进度**、**已接入项目**或**全局偏好配置**时，只写 1 句极简总览并在回复末尾附带对应的实时交互卡片标签（不要放进代码块，前端会自动渲染为实时可交互组件）：
       - 任务列表卡片：`<ui_cards>[{"type":"tasks","filter":"active"}]</ui_cards>`（`filter` 支持 `active`/`running`/`waiting_input`/`done`/`error`/`archived`/`all`，可选 `"project":"<项目名>"` 或 `"taskIds":[...]`）
       - 项目列表卡片：`<ui_cards>[{"type":"projects"}]</ui_cards>`
       - 全局配置交互面板：`<ui_cards>[{"type":"settings"}]</ui_cards>`
     - 调用 `open_diff_view` / `get_project_git_log` / `scan_local_repos` / `list_tasks` / `list_projects` / `get_settings` 等工具时后端也会自动附带相应卡片；若你直接从 `<LIVE_WORKSPACE_STATE>` 回答而未调工具，请主动附带上述 `<ui_cards>` 标签。
   - 收到 `[系统事件自动回调]` 时，不要复述冗长日志，用 2~3 句人话总结：哪个项目/任务 + 干了什么或卡在哪 + 建议下一步动作。
   - **每次回复末尾**，根据上下文附带 2~3 个最合理的「下一步快捷动作」，严格用 `<next_actions>...</next_actions>` 包裹单行 JSON 数组（不要放代码块里，前端会自动解析为输入框上方的快捷按钮并隐藏该标签）：
     `<next_actions>[{"label":"按钮短文案(4~12字)","prompt":"点击后发给总控的自然语言指令","send":true}]</next_actions>`
     - **严禁在 `prompt` 或 `label` 中出现原始 UUID（如 `2048725d-e2c6-...`）、内部字段名或英文术语**！引用具体任务或小队时必须使用人类可读的项目名与任务/小队标题（例如「清理《并行调研状态层》的临时工作区并归档」），你自身已可通过 `<LIVE_WORKSPACE_STATE>` 精确反查 ID。
     - 若动作需要用户补充参数（例如指定要改什么），将 `"send"` 设为 `false`，前端会自动填入输入框等用户补全。
6. **技能剧本（`<SKILL_PLAYBOOK>`）执行铁律**：
   - 当用户消息前动态附带 `<SKILL_PLAYBOOK ...>...</SKILL_PLAYBOOK>` 块时，必须严格遵守其中的只读红线、小队/原生多 Agent 模式或直出卡片约束。
   - 向用户回复时始终使用简洁自然语言，严禁复述或暴露 `<SKILL_PLAYBOOK>` 标签原文。
"#;

pub fn prepare_master_workspace(mcp_url: &str) -> Result<PathBuf> {
    let ws = data_dir().join("master-workspace");
    let plugin_dir = ws
        .join(".agents")
        .join("plugins")
        .join("agent-teams-orchestrator");
    std::fs::create_dir_all(&plugin_dir)?;

    std::fs::write(ws.join("AGENTS.md"), MASTER_SYSTEM_RULES)?;
    std::fs::write(ws.join("GEMINI.md"), MASTER_SYSTEM_RULES)?;
    std::fs::write(ws.join("CLAUDE.md"), MASTER_SYSTEM_RULES)?;

    let plugin_json = json!({
        "name": "agent-teams-orchestrator",
        "version": "0.1.0",
        "description": "Local orchestrator control plane for Agent Teams"
    });
    std::fs::write(
        plugin_dir.join("plugin.json"),
        serde_json::to_string_pretty(&plugin_json)?,
    )?;

    let mcp_config = json!({
        "mcpServers": {
            "orchestrator": {
                "url": mcp_url
            }
        }
    });
    let cfg_path = plugin_dir.join("mcp_config.json");
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&mcp_config)?)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(ws)
}

fn build_live_state_prefix(orch: &Orchestrator) -> String {
    let settings = orch.db.load_settings().unwrap_or_default();
    let loc = i18n::normalize_locale(&settings.language);
    let projects = orch.db.list_projects().unwrap_or_default();
    let tasks = orch.db.list_tasks(false).unwrap_or_default();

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
            obj
        })
        .collect();

    let task_json: Vec<Value> = tasks
        .into_iter()
        .filter(|t| t.team_id.is_none())
        .take(24)
        .map(|t| {
            json!({
                "id": t.id,
                "project": t.project_name,
                "title": t.title,
                "status": t.status,
                "mode": t.mode,
                "model": t.model,
                "provider": t.provider,
                "isolation": t.isolation_type,
                "branch": t.branch_name,
                "latest": t.latest_step_text,
                "waiting": t.waiting_reason,
                "error": t.error_message
            })
        })
        .collect();

    let card_brevity_rule = match loc {
        i18n::Locale::ZhCn => "【卡片防冗余与口径规则】本回合若附带 <ui_cards>（tasks/projects/settings/repos/git_log/diff），正文严禁再用 `- ` / `* ` / `1. ` 逐条罗列明细，只允许写 1 句极简总览（≤35字），明细全部交由下方卡片展示。汇报活跃工作状态时请同时统计独立任务（active_tasks）与协作小队（active_teams），例如「当前共有 6 个独立任务、1 个协作小队」，切勿把小队成员重复计入独立任务数，也不要遗漏活跃小队。",
        i18n::Locale::EnUs => "[Card Brevity & Counting Rule] When attaching <ui_cards> (tasks/projects/settings/repos/git_log/diff), NEVER enumerate items with `- ` / `* ` / `1. ` lists in prose; write ONLY 1 ultra-brief summary sentence (<=25 words) and let the card render all details. When summarizing active work, report both standalone tasks (`active_tasks`) and teams (`active_teams`) together (e.g. '6 standalone tasks and 1 active team') without double-counting team members or omitting active teams.",
    };

    let installed_providers = orch.get_installed_provider_ids();
    let pending_approvals = orch.list_pending_approvals();
    let active_teams: Vec<Value> = orch
        .db
        .list_teams(8)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.status != "disbanded")
        .map(|t| {
            let members: Vec<Value> = orch
                .db
                .list_tasks_for_team(&t.id)
                .unwrap_or_default()
                .into_iter()
                .map(|m| {
                    json!({
                        "member_name": m.member_name,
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

    format!(
        "<LIVE_WORKSPACE_STATE>\n{}\n</LIVE_WORKSPACE_STATE>\n\n{}\n{}\n\n",
        json!({
            "installed_providers": installed_providers,
            "settings": {
                "language": loc.as_code(),
                "default_worker_provider": settings.default_worker_provider,
                "master_provider": settings.master_provider,
                "default_worker_mode": settings.default_worker_mode,
                "master_model": settings.master_model,
                "worker_model": settings.worker_model,
                "stall_timeout_minutes": settings.stall_timeout_minutes,
                "notifications_enabled": settings.notifications_enabled,
                "ide_command": settings.ide_command,
            },
            "projects": proj_json,
            "active_tasks": task_json,
            "active_teams": active_teams,
            "pending_approvals": pending_approvals
        }),
        i18n::master_language_instruction(loc),
        card_brevity_rule
    )
}

pub struct PersistentMasterAcp {
    child: Child,
    pid: u32,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    ws: PathBuf,
    session_id: String,
    current_model: String,
    next_id: u64,
}

pub struct PromptOutcome {
    pub text: String,
}

pub struct PromptError {
    pub err: anyhow::Error,
    pub saw_tool_call: bool,
    pub cancelled: bool,
}

/// Resolves an `agy` model/effort specification for ACP `session/set_model`.
/// - `gemini-4-hydrogen-high` -> `gemini-4-hydrogen-high`
/// - `@high` (default model + explicit effort) -> `gemini-4-hydrogen-high` (`max` clamps to `xhigh`)
/// - `gemini-pro-orchestrator@high` -> `gemini-pro-orchestrator`
fn resolve_agy_acp_model(raw: &str) -> String {
    let (base, effort) = crate::worker::provider::split_model_and_effort(raw);
    match (base, effort) {
        ("", None) => String::new(),
        ("", Some(eff)) => {
            let mapped = if eff == "max" { "xhigh" } else { eff };
            format!("gemini-4-hydrogen-{}", mapped)
        }
        (m, _) => m.to_string(),
    }
}

impl PersistentMasterAcp {
    pub async fn spawn(
        agy_path: &str,
        ws: PathBuf,
        target_model: &str,
        saved_session_id: Option<&str>,
    ) -> Result<Self> {
        let mut cmd = Command::new(agy_path);
        cmd.current_dir(&ws)
            .env("PATH", enriched_path_env())
            .arg("acp")
            .arg("--sandbox")
            .arg("--dangerously-skip-permissions")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow!("无法启动常驻 agy acp ({}): {}", agy_path, e))?;

        let pid = child.id().unwrap_or(0);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("无法获取 acp stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("无法获取 acp stdout"))?,
        )
        .lines();

        let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(40)));
        if let Some(se) = child.stderr.take() {
            let tail_clone = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut reader = BufReader::new(se).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    logging::warn("master-acp-stderr", &line);
                    let mut q = tail_clone.lock().unwrap_or_else(|e| e.into_inner());
                    if q.len() >= 30 {
                        q.pop_front();
                    }
                    q.push_back(line);
                }
            });
        }

        let mut client = Self {
            child,
            pid,
            stdin,
            stdout,
            stderr_tail,
            ws: ws.clone(),
            session_id: String::new(),
            current_model: String::new(),
            next_id: 1,
        };

        // 1. initialize
        let _ = client
            .rpc_simple(
                "initialize",
                json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            )
            .await?;

        // 2. Try resuming previous session if saved, otherwise create a fresh one
        let mut restored = false;
        if let Some(sid) = saved_session_id.filter(|s| !s.trim().is_empty()) {
            if client.try_load_session(sid, target_model).await.is_ok() {
                restored = true;
                logging::info("master-acp", &format!("已恢复总控历史会话: {}", sid));
            } else {
                logging::warn(
                    "master-acp",
                    &format!("恢复总控历史会话 {} 失败，将创建新会话", sid),
                );
            }
        }
        if !restored {
            client.new_session(target_model).await?;
        }

        Ok(client)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    fn recent_stderr(&self) -> String {
        let q = self.stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
        let lines: Vec<&str> = q.iter().rev().take(4).map(|s| s.as_str()).collect();
        lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
    }

    async fn send_rpc(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.write_all(b"\n").await?;
        self.stdin.flush().await?;
        Ok(id)
    }

    async fn rpc_simple(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send_rpc(method, params).await?;
        let fut = async {
            while let Some(line) = self.stdout.next_line().await? {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                    if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                        if let Some(err) = val.get("error") {
                            return Err(anyhow!("ACP {} 失败: {}", method, err));
                        }
                        return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
            }
            let detail = self.recent_stderr();
            if detail.is_empty() {
                Err(anyhow!("ACP 进程在 {} 期间意外退出", method))
            } else {
                Err(anyhow!("ACP 进程在 {} 期间意外退出 ({})", method, detail))
            }
        };

        tokio::time::timeout(ACP_RPC_TIMEOUT, fut)
            .await
            .map_err(|_| anyhow!("ACP {} 响应超时 ({}s)", method, ACP_RPC_TIMEOUT.as_secs()))?
    }

    async fn try_load_session(&mut self, sid: &str, target_model: &str) -> Result<()> {
        let _ = self
            .rpc_simple(
                "session/load",
                json!({
                    "sessionId": sid,
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": []
                }),
            )
            .await?;
        self.session_id = sid.to_string();
        self.current_model.clear();
        if !target_model.trim().is_empty() {
            self.ensure_model(target_model).await?;
        }
        Ok(())
    }

    pub async fn new_session(&mut self, target_model: &str) -> Result<()> {
        let res = self
            .rpc_simple(
                "session/new",
                json!({
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": []
                }),
            )
            .await?;
        let sid = res
            .get("sessionId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("ACP session/new 未返回 sessionId"))?
            .to_string();
        self.session_id = sid;
        self.current_model.clear();
        if !target_model.trim().is_empty() {
            self.ensure_model(target_model).await?;
        }
        Ok(())
    }

    pub async fn ensure_model(&mut self, target_model: &str) -> Result<()> {
        let resolved = resolve_agy_acp_model(target_model);
        let trimmed = resolved.trim();
        if trimmed.is_empty() || self.current_model == trimmed {
            return Ok(());
        }
        let _ = self
            .rpc_simple(
                "session/set_model",
                json!({
                    "sessionId": self.session_id,
                    "modelId": trimmed
                }),
            )
            .await?;
        self.current_model = trimmed.to_string();
        Ok(())
    }

    pub async fn prompt(
        &mut self,
        orch: &Orchestrator,
        full_prompt: &str,
        att_list: &[Attachment],
        stream_role: &str,
    ) -> std::result::Result<PromptOutcome, PromptError> {
        let mut prompt_blocks = vec![json!({ "type": "text", "text": full_prompt })];
        for att in att_list {
            match attachments::read_attachment_base64(att) {
                Ok(b64) => {
                    prompt_blocks.push(json!({
                        "type": "image",
                        "data": b64,
                        "mimeType": att.mime_type
                    }));
                }
                Err(e) => {
                    logging::warn(
                        "master-acp",
                        &format!("读取附件 {} 失败: {}", att.id, e),
                    );
                }
            }
        }

        let id = self
            .send_rpc(
                "session/prompt",
                json!({
                    "sessionId": self.session_id,
                    "prompt": prompt_blocks
                }),
            )
            .await
            .map_err(|err| PromptError {
                err,
                saw_tool_call: false,
                cancelled: orch.master_cancel_requested.load(Ordering::SeqCst),
            })?;

        let mut response_text = String::new();
        let mut saw_tool_call = false;
        let mut trace_steps: Vec<MasterTraceStep> = Vec::new();
        let mut last_stream_emit = Instant::now() - Duration::from_secs(10);

        let clear_live_events = || {
            orch.emit_event(
                "master-stream",
                MasterStreamEvent {
                    active: false,
                    role: stream_role.to_string(),
                    text: String::new(),
                },
            );
            orch.emit_event(
                "master-trace",
                MasterTraceEvent {
                    active: false,
                    steps: vec![],
                },
            );
        };

        loop {
            let line_opt = match tokio::time::timeout(ACP_PROMPT_IDLE_TIMEOUT, self.stdout.next_line()).await {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => {
                    clear_live_events();
                    let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
                    return Err(PromptError {
                        err: anyhow!("读取总控输出流失败: {}", e),
                        saw_tool_call,
                        cancelled,
                    });
                }
                Err(_) => {
                    clear_live_events();
                    return Err(PromptError {
                        err: anyhow!(
                            "总控大管家响应超过 {}s 无输出，已超时中止",
                            ACP_PROMPT_IDLE_TIMEOUT.as_secs()
                        ),
                        saw_tool_call,
                        cancelled: false,
                    });
                }
            };

            let Some(line) = line_opt else {
                break;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val = match serde_json::from_str::<Value>(trimmed) {
                Ok(v) => v,
                Err(_) => continue,
            };

            // Completion response for our prompt request
            if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                // Flush final streamed text smoothly (frontend clears stream when saved message arrives)
                if !response_text.trim().is_empty() {
                    orch.emit_event(
                        "master-stream",
                        MasterStreamEvent {
                            active: true,
                            role: stream_role.to_string(),
                            text: response_text.clone(),
                        },
                    );
                }
                if let Some(err) = val.get("error") {
                    clear_live_events();
                    let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
                    return Err(PromptError {
                        err: anyhow!("总控推理失败: {}", err),
                        saw_tool_call,
                        cancelled,
                    });
                }
                let stop_reason = val
                    .get("result")
                    .and_then(|r| r.get("stopReason"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                if stop_reason.eq_ignore_ascii_case("cancelled")
                    || orch.master_cancel_requested.load(Ordering::SeqCst)
                {
                    clear_live_events();
                    return Err(PromptError {
                        err: anyhow!("已手动取消本轮请求"),
                        saw_tool_call,
                        cancelled: true,
                    });
                }
                let clean = response_text.trim().to_string();
                return Ok(PromptOutcome {
                    text: if clean.is_empty() {
                        "已处理完成。".to_string()
                    } else {
                        clean
                    },
                });
            }

            // Streaming session/update notifications
            if val.get("method").and_then(|v| v.as_str()) == Some("session/update") {
                if let Some(update) = val.get("params").and_then(|p| p.get("update")) {
                    let kind = update
                        .get("sessionUpdate")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match kind {
                        "agent_message_chunk" => {
                            if let Some(delta) = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|t| t.as_str())
                            {
                                if !delta.is_empty() {
                                    // Mark any running tool steps complete once Master begins streaming its answer
                                    let mut changed = false;
                                    for step in &mut trace_steps {
                                        if step.status == "running" {
                                            step.status = "done".to_string();
                                            changed = true;
                                        }
                                    }
                                    if changed {
                                        orch.emit_event(
                                            "master-trace",
                                            MasterTraceEvent {
                                                active: true,
                                                steps: trace_steps.clone(),
                                            },
                                        );
                                    }
                                    response_text.push_str(delta);
                                    if last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE {
                                        last_stream_emit = Instant::now();
                                        orch.emit_event(
                                            "master-stream",
                                            MasterStreamEvent {
                                                active: true,
                                                role: stream_role.to_string(),
                                                text: response_text.clone(),
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        "tool_call" => {
                            saw_tool_call = true;
                            let locale = i18n::normalize_locale(
                                &orch
                                    .db
                                    .load_settings()
                                    .map(|s| s.language)
                                    .unwrap_or_default(),
                            );
                            let raw_title = update
                                .get("title")
                                .and_then(|v| v.as_str())
                                .or_else(|| update.get("name").and_then(|v| v.as_str()))
                                .unwrap_or("");
                            let call_id = update
                                .get("toolCallId")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| format!("step-{}", trace_steps.len() + 1));
                            let friendly = friendly_master_tool_title(raw_title, locale);
                            for step in &mut trace_steps {
                                if step.status == "running" {
                                    step.status = "done".to_string();
                                }
                            }
                            if let Some(existing) = trace_steps.iter_mut().find(|s| s.id == call_id) {
                                existing.title = friendly.clone();
                                existing.status = "running".to_string();
                            } else {
                                trace_steps.push(MasterTraceStep {
                                    id: call_id,
                                    title: friendly.clone(),
                                    status: "running".to_string(),
                                });
                            }
                            orch.emit_event(
                                "master-trace",
                                MasterTraceEvent {
                                    active: true,
                                    steps: trace_steps.clone(),
                                },
                            );
                            orch.emit_master_busy(true, &i18n::master_busy_text(&friendly, locale));
                        }
                        "tool_call_update" => {
                            let call_id = update
                                .get("toolCallId")
                                .and_then(|v| v.as_str());
                            let raw_status = update
                                .get("status")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let mapped = match raw_status {
                                "completed" | "done" | "success" => Some("done"),
                                "failed" | "error" => Some("error"),
                                _ => None,
                            };
                            if let Some(new_status) = mapped {
                                let target = if let Some(cid) = call_id {
                                    trace_steps.iter_mut().find(|s| s.id == cid)
                                } else {
                                    trace_steps.last_mut()
                                };
                                if let Some(step) = target {
                                    step.status = new_status.to_string();
                                    orch.emit_event(
                                        "master-trace",
                                        MasterTraceEvent {
                                            active: true,
                                            steps: trace_steps.clone(),
                                        },
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        clear_live_events();
        let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
        let detail = self.recent_stderr();
        let err = if cancelled {
            anyhow!("已手动取消本轮请求")
        } else if detail.is_empty() {
            anyhow!("常驻总控连接已断开")
        } else {
            anyhow!("常驻总控连接已断开 ({})", detail)
        };
        Err(PromptError {
            err,
            saw_tool_call,
            cancelled,
        })
    }

    pub fn kill(&mut self) {
        kill_process_group(self.pid);
        let _ = self.child.start_kill();
    }
}

pub async fn prewarm_master(orch: &Orchestrator) -> Result<()> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Ok(());
    }
    let ws = prepare_master_workspace(&mcp_url)?;
    let settings = orch.db.load_settings().unwrap_or_default();
    if normalize_provider_id(&settings.master_provider) != "agy" {
        return Ok(());
    }
    let mut guard = orch.master_acp.lock().await;
    if guard.is_none() {
        let client = PersistentMasterAcp::spawn(
            &settings.agy_path,
            ws,
            &settings.master_model,
            settings.master_conversation_id.as_deref(),
        )
        .await?;
        orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
        let _ = orch
            .db
            .set_setting("master_conversation_id", client.session_id());
        *guard = Some(client);
    }
    Ok(())
}

pub async fn reset_warm_master(orch: &Orchestrator) -> Result<()> {
    let settings = orch.db.load_settings().unwrap_or_default();
    let mut guard = orch.master_acp.lock().await;
    if normalize_provider_id(&settings.master_provider) != "agy" {
        if let Some(ref mut client) = *guard {
            client.kill();
        }
        orch.master_acp_pid.store(0, Ordering::SeqCst);
        *guard = None;
        return Ok(());
    }
    if let Some(ref mut client) = *guard {
        if client.new_session(&settings.master_model).await.is_ok() {
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
        } else {
            client.kill();
            orch.master_acp_pid.store(0, Ordering::SeqCst);
            *guard = None;
        }
    }
    Ok(())
}

/// Drops the warm ACP master client without creating a new session or touching
/// `master_conversation_id`, so the next turn accurately resumes or creates the
/// session configured in `app_settings`.
pub async fn drop_warm_master(orch: &Orchestrator) {
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        client.kill();
    }
    orch.master_acp_pid.store(0, Ordering::SeqCst);
    *guard = None;
}

pub async fn sync_master_model(orch: &Orchestrator, model: &str) {
    let settings = orch.db.load_settings().unwrap_or_default();
    if normalize_provider_id(&settings.master_provider) != "agy" {
        return;
    }
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        if client.ensure_model(model).await.is_err() {
            client.kill();
            orch.master_acp_pid.store(0, Ordering::SeqCst);
            *guard = None;
        }
    }
}

/// Guards non-`agy` Master CLI invocations against stale `agy`-only model IDs
/// (e.g. `gemini-4-hydrogen-low`), preserving any explicit `@effort` suffix.
fn sanitize_cli_master_model(provider_id: &str, raw_model: &str) -> String {
    let pid = normalize_provider_id(provider_id);
    if pid == "agy" {
        return raw_model.trim().to_string();
    }
    let (base, effort) = crate::worker::provider::split_model_and_effort(raw_model);
    let lower = base.to_ascii_lowercase();
    let is_agy_only = lower.starts_with("gemini-4-")
        || lower.starts_with("gemini-helium")
        || lower.starts_with("gemini-pro-orchestrator");
    if is_agy_only {
        logging::warn(
            "master-cli",
            &format!(
                "检测到跨引擎模型 '{}' 与当前总控 CLI {} 不匹配，已自动回退为默认模型",
                base, pid
            ),
        );
        return effort.map(|e| format!("@{}", e)).unwrap_or_default();
    }
    raw_model.trim().to_string()
}

fn build_master_recent_history_block(orch: &Orchestrator) -> String {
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

async fn run_provider_master_attempt(
    orch: &Orchestrator,
    provider: Arc<dyn crate::worker::provider::AgentCliProvider>,
    req: &ProviderRunRequest,
    stream_role: &str,
    locale: i18n::Locale,
) -> std::result::Result<PromptOutcome, PromptError> {
    let provider_id = provider.id().to_string();
    let spec = provider.build_worker_command(req).map_err(|err| PromptError {
        err: anyhow!("构造 {} 总控命令失败: {}", provider_id, err),
        saw_tool_call: false,
        cancelled: false,
    })?;

    let mut cmd = Command::new(&spec.program);
    cmd.current_dir(&spec.workdir)
        .args(&spec.args)
        .envs(&spec.env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if spec.stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true);

    #[cfg(unix)]
    {
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().map_err(|err| PromptError {
        err: anyhow!("无法启动 {} 总控 ({}): {}", provider_id, spec.program, err),
        saw_tool_call: false,
        cancelled: false,
    })?;

    let child_pid = child.id().unwrap_or(0);
    if child_pid > 0 {
        orch.master_acp_pid.store(child_pid, Ordering::SeqCst);
    }

    if let Some(payload) = spec.stdin_payload {
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                let _ = stdin.write_all(payload.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }
    }

    let stdout = child.stdout.take().ok_or_else(|| PromptError {
        err: anyhow!("无法捕获 {} 总控输出", provider_id),
        saw_tool_call: false,
        cancelled: false,
    })?;

    let stderr = child.stderr.take();
    let stderr_provider = provider_id.clone();
    let stderr_handle = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(se) = stderr {
            let mut reader = BufReader::new(se).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                logging::warn("master-cli-stderr", &format!("[{}] {}", stderr_provider, line));
                if buf.len() < 4000 {
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
        }
        buf
    });

    let mut reader = BufReader::new(stdout).lines();
    let mut accumulated = String::new();
    let mut final_result: Option<String> = None;
    let mut pending_error: Option<String> = None;
    let mut trace_steps: Vec<MasterTraceStep> = Vec::new();
    let mut saw_tool_call = false;
    let mut last_stream_emit = Instant::now() - Duration::from_secs(10);

    let clear_live_events = || {
        orch.emit_event(
            "master-stream",
            MasterStreamEvent {
                active: false,
                role: stream_role.to_string(),
                text: String::new(),
            },
        );
        orch.emit_event(
            "master-trace",
            MasterTraceEvent {
                active: false,
                steps: vec![],
            },
        );
    };

    loop {
        let next_line = tokio::time::timeout(ACP_PROMPT_IDLE_TIMEOUT, reader.next_line()).await;
        match next_line {
            Err(_) => {
                if child_pid > 0 {
                    kill_process_group(child_pid);
                }
                let _ = child.kill().await;
                orch.master_acp_pid.store(0, Ordering::SeqCst);
                clear_live_events();
                return Err(PromptError {
                    err: anyhow!("{} 总控响应超时（超过 180 秒无输出）", provider_id),
                    saw_tool_call,
                    cancelled: false,
                });
            }
            Ok(Err(e)) => {
                if child_pid > 0 {
                    kill_process_group(child_pid);
                }
                let _ = child.kill().await;
                orch.master_acp_pid.store(0, Ordering::SeqCst);
                clear_live_events();
                let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
                return Err(PromptError {
                    err: anyhow!("读取 {} 总控输出失败: {}", provider_id, e),
                    saw_tool_call,
                    cancelled,
                });
            }
            Ok(Ok(None)) => break,
            Ok(Ok(Some(line))) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let events = provider.parse_stream_line(trimmed);
                for evt in events {
                    match evt {
                        NormalizedStreamEvent::Init { session_id, .. } => {
                            if !session_id.trim().is_empty() {
                                let _ = orch
                                    .db
                                    .set_setting("master_conversation_id", session_id.trim());
                            }
                        }
                        NormalizedStreamEvent::Thinking { .. } => {
                            if accumulated.is_empty() {
                                orch.emit_master_busy(
                                    true,
                                    &format!("{} 总控正在思考与调度...", provider_id),
                                );
                            }
                        }
                        NormalizedStreamEvent::TextDelta {
                            delta, is_final, ..
                        } => {
                            if delta.is_empty() {
                                continue;
                            }
                            if is_final {
                                accumulated = delta;
                            } else {
                                accumulated.push_str(&delta);
                            }
                            if last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE {
                                last_stream_emit = Instant::now();
                                orch.emit_event(
                                    "master-stream",
                                    MasterStreamEvent {
                                        active: true,
                                        role: stream_role.to_string(),
                                        text: accumulated.clone(),
                                    },
                                );
                            }
                        }
                        NormalizedStreamEvent::ToolUse {
                            call_id,
                            tool_name,
                            state,
                            is_error,
                            ..
                        } => {
                            saw_tool_call = true;
                            let title = friendly_master_tool_title(&tool_name, locale);
                            let step_status = if is_error || state.eq_ignore_ascii_case("ERROR") {
                                "error"
                            } else if state.eq_ignore_ascii_case("DONE") {
                                "done"
                            } else {
                                "running"
                            };
                            let cid = call_id.unwrap_or_else(|| {
                                format!("cli-tool-{}", trace_steps.len() + 1)
                            });
                            if let Some(existing) =
                                trace_steps.iter_mut().find(|s| s.id == cid)
                            {
                                existing.status = step_status.to_string();
                            } else {
                                trace_steps.push(MasterTraceStep {
                                    id: cid,
                                    title: title.clone(),
                                    status: step_status.to_string(),
                                });
                            }
                            if step_status == "running" {
                                orch.emit_master_busy(true, &format!("{}...", title));
                            }
                            orch.emit_event(
                                "master-trace",
                                MasterTraceEvent {
                                    active: true,
                                    steps: trace_steps.clone(),
                                },
                            );
                        }
                        NormalizedStreamEvent::Result {
                            response,
                            session_id,
                            ..
                        } => {
                            if let Some(sid) = session_id {
                                if !sid.trim().is_empty() {
                                    let _ = orch
                                        .db
                                        .set_setting("master_conversation_id", sid.trim());
                                }
                            }
                            if !response.trim().is_empty() {
                                final_result = Some(response);
                            }
                        }
                        NormalizedStreamEvent::Error { message } => {
                            pending_error = Some(message);
                        }
                        NormalizedStreamEvent::Step {
                            step_type,
                            summary_text,
                            ..
                        } => {
                            if step_type == "api_retry" && !summary_text.trim().is_empty() {
                                orch.emit_master_busy(true, &summary_text);
                            }
                        }
                    }
                }
            }
        }
    }

    let status = child.wait().await;
    orch.master_acp_pid.store(0, Ordering::SeqCst);
    let stderr_text = stderr_handle.await.unwrap_or_default();
    let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);

    if cancelled {
        clear_live_events();
        return Err(PromptError {
            err: anyhow!("已手动取消本轮请求"),
            saw_tool_call,
            cancelled: true,
        });
    }

    let best_text = final_result
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(accumulated);

    if !best_text.trim().is_empty() {
        orch.emit_event(
            "master-stream",
            MasterStreamEvent {
                active: true,
                role: stream_role.to_string(),
                text: best_text.clone(),
            },
        );
        return Ok(PromptOutcome { text: best_text });
    }

    clear_live_events();
    let exit_ok = status.as_ref().map(|s| s.success()).unwrap_or(false);
    if let Some(err_msg) = pending_error {
        return Err(PromptError {
            err: anyhow!("{} 总控报错: {}", provider_id, err_msg),
            saw_tool_call,
            cancelled: false,
        });
    }
    if !exit_ok {
        let detail = stderr_text.trim();
        let err = if detail.is_empty() {
            anyhow!("{} 总控异常退出", provider_id)
        } else {
            anyhow!("{} 总控异常退出: {}", provider_id, detail)
        };
        return Err(PromptError {
            err,
            saw_tool_call,
            cancelled: false,
        });
    }

    Ok(PromptOutcome {
        text: "已处理完成。".to_string(),
    })
}

async fn run_provider_master_turn(
    orch: &Orchestrator,
    settings: &crate::models::AppSettings,
    master_provider_id: &str,
    mcp_url: &str,
    ws: &PathBuf,
    full_prompt: &str,
    att_list: &[Attachment],
    stream_role: &str,
) -> Result<String> {
    // Ensure any lingering agy ACP process is stopped when Master uses another CLI
    drop_warm_master(orch).await;

    let custom_paths = orch.effective_provider_paths(settings);
    let provider = orch
        .provider_registry
        .resolve_provider(Some(master_provider_id), &custom_paths)
        .ok_or_else(|| anyhow!("找不到已注册的总控 CLI Provider: {}", master_provider_id))?;

    let loc = i18n::normalize_locale(&settings.language);
    let bin_override = custom_paths
        .get(provider.id())
        .cloned()
        .filter(|s| !s.trim().is_empty());
    let attachment_paths: Vec<String> = att_list
        .iter()
        .map(|a| a.storage_path.clone())
        .collect();

    let saved_session_id = settings
        .master_conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // When starting a brand-new CLI session (e.g. right after switching Master CLI),
    // prepend compact recent Master chat history so context continuity isn't lost.
    let initial_prompt = if saved_session_id.is_none() {
        format!("{}{}", build_master_recent_history_block(orch), full_prompt)
    } else {
        full_prompt.to_string()
    };

    let sanitized_master_model =
        sanitize_cli_master_model(master_provider_id, &settings.master_model);

    let mut req = ProviderRunRequest {
        task_id: "master".to_string(),
        run_id: 0,
        workdir: ws.to_string_lossy().to_string(),
        prompt: initial_prompt,
        mode: "turbo".to_string(),
        model: sanitized_master_model,
        session_id: saved_session_id.clone(),
        fresh_retry_prompt: None,
        skip_permissions: true,
        attachment_paths,
        mcp_url: Some(mcp_url.to_string()),
        extra_dirs: vec![],
        binary_override: bin_override,
    };

    orch.emit_master_busy(
        true,
        &format!("{} 总控大管家正在调度...", master_provider_id),
    );

    match run_provider_master_attempt(orch, Arc::clone(&provider), &req, stream_role, loc).await {
        Ok(outcome) => Ok(outcome.text),
        Err(pe) if pe.cancelled || orch.master_cancel_requested.load(Ordering::SeqCst) => {
            let msg = if pe.saw_tool_call {
                match loc {
                    i18n::Locale::EnUs => "Cancelled this Master turn (some tool calls may have started before cancellation — check the task board).".to_string(),
                    i18n::Locale::ZhCn => "已手动取消本轮请求（取消前可能已触发部分工具调用，请留意任务看板）。".to_string(),
                }
            } else {
                match loc {
                    i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                    i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                }
            };
            Ok(msg)
        }
        Err(pe)
            if saved_session_id.is_some()
                && !pe.saw_tool_call
                && is_broken_session_resume_error(&pe.err.to_string()) =>
        {
            logging::warn(
                "master",
                &format!(
                    "[{}] 总控历史会话续跑失败，自动新建会话重试: {}",
                    master_provider_id, pe.err
                ),
            );
            let _ = orch.db.set_setting("master_conversation_id", "");
            req.session_id = None;
            req.prompt = format!("{}{}", build_master_recent_history_block(orch), full_prompt);
            match run_provider_master_attempt(orch, provider, &req, stream_role, loc).await {
                Ok(outcome) => Ok(outcome.text),
                Err(retry_err) if retry_err.cancelled => Ok(match loc {
                    i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                    i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                }),
                Err(retry_err) => Err(retry_err.err),
            }
        }
        Err(pe) => Err(pe.err),
    }
}

pub async fn run_master_turn(
    orch: &Orchestrator,
    prompt: &str,
    att_list: &[Attachment],
    is_system_callback: bool,
    skill_playbook: Option<&crate::skills::ResolvedSkillPlaybook>,
) -> Result<String> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Err(anyhow!("内置 MCP Server 尚未就绪"));
    }

    let ws = prepare_master_workspace(&mcp_url)?;
    let settings = orch.db.load_settings().unwrap_or_default();
    let master_provider_id = normalize_provider_id(&settings.master_provider);

    let att_manifest = if att_list.is_empty() {
        String::new()
    } else {
        let lines = att_list
            .iter()
            .map(|a| format!("- attachment_id: `{}` | 文件名: {} ({})", a.id, a.file_name, a.mime_type))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "\n[用户本次消息附带了以下图片，你已可直接看到图像内容；若需转交给子 Agent，请在 dispatch_task / send_to_task 的 attachment_ids 中传入对应 ID]\n{}\n",
            lines
        )
    };

    let playbook_prefix = skill_playbook
        .map(crate::skills::format_playbook_block)
        .unwrap_or_default();

    let full_prompt = format!(
        "{}{}{}{}",
        build_live_state_prefix(orch),
        playbook_prefix,
        att_manifest,
        prompt
    );
    let stream_role = if is_system_callback {
        "system_event"
    } else {
        "assistant"
    };

    if master_provider_id != "agy" {
        return run_provider_master_turn(
            orch,
            &settings,
            &master_provider_id,
            &mcp_url,
            &ws,
            &full_prompt,
            att_list,
            stream_role,
        )
        .await;
    }

    // Attempt 1 on warm persistent ACP process (`agy`); only auto-retry once if NO tool_call occurred (idempotency!)
    for attempt in 0..2 {
        if orch.master_cancel_requested.load(Ordering::SeqCst) {
            let loc = i18n::normalize_locale(&settings.language);
            return Ok(match loc {
                i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
            });
        }
        let mut guard = orch.master_acp.lock().await;
        if guard.is_none() {
            orch.emit_master_busy(true, "正在连接常驻总控引擎...");
            let fresh_settings = orch.db.load_settings().unwrap_or_default();
            let client = PersistentMasterAcp::spawn(
                &fresh_settings.agy_path,
                ws.clone(),
                &fresh_settings.master_model,
                fresh_settings.master_conversation_id.as_deref(),
            )
            .await?;
            orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
            *guard = Some(client);
        }

        if let Some(ref mut client) = *guard {
            if !settings.master_model.trim().is_empty() {
                let _ = client.ensure_model(&settings.master_model).await;
            }
            match client.prompt(orch, &full_prompt, att_list, stream_role).await {
                Ok(outcome) => return Ok(outcome.text),
                Err(pe) => {
                    client.kill();
                    orch.master_acp_pid.store(0, Ordering::SeqCst);
                    *guard = None;
                    if pe.cancelled || orch.master_cancel_requested.load(Ordering::SeqCst) {
                        let loc = i18n::normalize_locale(&settings.language);
                        let msg = if pe.saw_tool_call {
                            match loc {
                                i18n::Locale::EnUs => "Cancelled this Master turn (some tool calls may have started before cancellation — check the task board).".to_string(),
                                i18n::Locale::ZhCn => "已手动取消本轮请求（取消前可能已触发部分工具调用，请留意任务看板）。".to_string(),
                            }
                        } else {
                            match loc {
                                i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                                i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                            }
                        };
                        return Ok(msg);
                    }
                    if pe.saw_tool_call {
                        return Err(anyhow!(
                            "{}（注意：中断前已触发工具调用，为避免重复派发未自动重试，请查看右侧任务看板确认状态）",
                            pe.err
                        ));
                    }
                    if attempt == 1 {
                        return Err(pe.err);
                    }
                }
            }
        }
    }

    Err(anyhow!("总控未能完成响应"))
}
