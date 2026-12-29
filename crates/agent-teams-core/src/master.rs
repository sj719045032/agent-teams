use crate::attachments;
use crate::i18n;
use crate::logging;
use crate::models::{data_dir, normalize_provider_id, Attachment, MasterMessage, Task, Team};
use crate::orchestrator::Orchestrator;
use crate::worker::provider::{NormalizedStreamEvent, ProviderRunRequest};
use crate::worker::is_broken_session_resume_error;
use crate::worker::{enriched_path_env, kill_process_group};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const ACP_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const ACP_PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const MASTER_STREAM_THROTTLE: Duration = Duration::from_millis(90);
const MASTER_THOUGHT_THROTTLE: Duration = Duration::from_millis(400);
const COMPACTION_LLM_TIMEOUT: Duration = Duration::from_secs(25);
const AUTO_COMPACTION_LLM_TIMEOUT: Duration = Duration::from_secs(18);
pub const COMPACTED_SUMMARY_MAX_CHARS: usize = 1200;
const COMPACTION_HOT_TAIL_MAX_MESSAGES: usize = 6;
const COMPACTION_HOT_TAIL_PER_MSG_CHARS: usize = 600;
const COMPACTION_HOT_TAIL_TOTAL_CHARS: usize = 2800;
pub const AUTO_COMPACT_RATIO_THRESHOLD: f64 = 0.65;
pub const AUTO_COMPACT_EMERGENCY_RATIO_THRESHOLD: f64 = 0.85;
pub const AUTO_COMPACT_ABS_TOKEN_CAP: i64 = 110_000;
pub const AUTO_COMPACT_MIN_ACTIVE_MESSAGES: usize = 6;
pub const AUTO_COMPACT_FALLBACK_VISIBLE_TOKENS: i64 = 24_000;
pub const AUTO_COMPACT_FALLBACK_MESSAGE_COUNT: usize = 80;
const DEFAULT_AGY_MASTER_FAST_MODEL: &str = "gemini-4-hydrogen-low";
const MASTER_RULE_FILES: [&str; 3] = ["GEMINI.md", "CLAUDE.md", "AGENTS.md"];
pub const MASTER_COMPACTED_SUMMARY_KEY: &str = "master_compacted_summary";
pub const MASTER_SESSION_BINDING_KEY: &str = "master_session_mcp_binding";
pub const MASTER_CONTEXT_USED_TOKENS_KEY: &str = "master_context_used_tokens";
pub const MASTER_CONTEXT_WINDOW_KEY: &str = "master_context_window";

/// Ensures a persisted `master_conversation_id` is still bound to the live `(mcp_url, ws)`.
///
/// If the embedded MCP server port/secret or master workspace path changed (e.g. first upgrade
/// from an ephemeral port, data-dir migration, or rare preferred-port conflict), any resumed
/// CLI session would fail with `connection refused` against the stale cached MCP endpoint.
/// In that case we seamlessly rotate `master_conversation_id` and seed a concise deterministic
/// digest of recent chat history into `MASTER_COMPACTED_SUMMARY_KEY` so continuity is preserved
/// without deleting any UI messages or surfacing an MCP port error to the user.
pub fn reconcile_master_session_mcp_binding(
    orch: &Orchestrator,
    ws: &Path,
    mcp_url: &str,
) -> Option<String> {
    let current_fp = crate::mcp::compute_mcp_binding_fingerprint(mcp_url, ws);
    let saved_sid = orch
        .db
        .load_settings()
        .ok()
        .and_then(|s| s.master_conversation_id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let saved_fp = orch
        .db
        .get_setting(MASTER_SESSION_BINDING_KEY)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(sid) = saved_sid else {
        let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &current_fp);
        return None;
    };

    if saved_fp.as_deref() == Some(current_fp.as_str()) {
        return Some(sid);
    }

    // Stale MCP port/secret/workspace binding detected — seamlessly rotate CLI session
    let existing_summary = orch
        .db
        .get_setting(MASTER_COMPACTED_SUMMARY_KEY)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if existing_summary.is_none() {
        if let Ok(recent) = orch.db.list_master_messages(40) {
            let (uncompacted, prior) = slice_uncompacted_messages(&recent, 24);
            if !uncompacted.is_empty() {
                let locale = i18n::normalize_locale(
                    &orch
                        .db
                        .load_settings()
                        .map(|s| s.language)
                        .unwrap_or_default(),
                );
                let digest = build_deterministic_compaction_digest(
                    uncompacted,
                    prior.as_deref(),
                    locale,
                );
                if !digest.trim().is_empty() {
                    let _ = orch.db.set_setting(MASTER_COMPACTED_SUMMARY_KEY, &digest);
                }
            }
        }
    }

    let _ = orch.db.set_setting("master_conversation_id", "");
    let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &current_fp);
    let _ = orch.db.set_setting(MASTER_CONTEXT_USED_TOKENS_KEY, "");
    let _ = orch.db.set_setting(MASTER_CONTEXT_WINDOW_KEY, "");
    logging::info(
        "master-acp",
        "检测到本地 MCP 端口或工作区变更，已自动重建总控底层连接并无缝延续近期对话要点",
    );
    None
}
pub const COMPACTION_DIVIDER_PREFIX: &str = "📦 ";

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

/// Authoritative backend snapshot of Master's underlying CLI context occupancy &
/// auto-compaction readiness (single source of truth; no latency heuristics).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterContextUsage {
    /// Real current session context tokens reported by the underlying CLI, if available.
    pub used_tokens: Option<i64>,
    /// Context window capacity (tokens) reported by CLI or inferred from model spec.
    pub context_window: Option<i64>,
    /// Real occupancy ratio `used_tokens / context_window`, if both are known.
    pub usage_ratio: Option<f64>,
    /// True when `used_tokens` came directly from live CLI telemetry.
    pub is_exact: bool,
    /// Effective auto-compaction ratio threshold (e.g. `0.65`).
    pub auto_compact_ratio_threshold: f64,
    /// Effective absolute token cap (e.g. `110_000`) so 1M-window sessions compact before degrading.
    pub auto_compact_token_cap: i64,
    /// Active uncompacted messages accumulated since the latest `📦` compaction divider.
    pub active_message_count: usize,
    /// Whether backend policy recommends / triggers automatic session compaction now.
    pub should_auto_compact: bool,
}

impl Default for MasterContextUsage {
    fn default() -> Self {
        Self {
            used_tokens: None,
            context_window: None,
            usage_ratio: None,
            is_exact: false,
            auto_compact_ratio_threshold: AUTO_COMPACT_RATIO_THRESHOLD,
            auto_compact_token_cap: AUTO_COMPACT_ABS_TOKEN_CAP,
            active_message_count: 0,
            should_auto_compact: false,
        }
    }
}

/// Resolves a conservative context window fallback when a CLI reports `used_tokens`
/// without explicitly sending its model context window (e.g. `codex exec --json`).
pub fn infer_context_window(provider_id: &str, model: &str) -> i64 {
    let lower_model = model.trim().to_ascii_lowercase();
    if lower_model.contains("[1m]") || lower_model.contains("1m") {
        return 1_000_000;
    }
    match normalize_provider_id(provider_id).as_str() {
        "agy" => 1_048_576,
        "claude" => 200_000,
        "codex"
            if lower_model.contains("gpt-5") => {
                272_000
            }
        _ => 200_000,
    }
}

fn is_cjk_char(c: char) -> bool {
    let cp = c as u32;
    (0x3000..=0x303f).contains(&cp)
        || (0x3040..=0x30ff).contains(&cp)
        || (0x3400..=0x4dbf).contains(&cp)
        || (0x4e00..=0x9fff).contains(&cp)
        || (0xac00..=0xd7af).contains(&cp)
        || (0xff00..=0xffef).contains(&cp)
}

/// Fast CJK-aware visible token estimator used strictly as a last-resort fallback when
/// a CLI engine emits no native token usage telemetry at all.
pub(crate) fn estimate_messages_tokens(messages: &[MasterMessage]) -> i64 {
    let mut total: i64 = 0;
    for msg in messages {
        let mut cjk: usize = 0;
        let mut non_cjk: usize = 0;
        for ch in msg.content.chars() {
            if is_cjk_char(ch) {
                cjk += 1;
            } else {
                non_cjk += 1;
            }
        }
        let text_tokens = ((cjk as f64) / 1.5 + (non_cjk as f64) / 4.0).ceil() as i64;
        let attachment_tokens = (msg.attachments.len() as i64) * 512;
        total += text_tokens + attachment_tokens + 12;
    }
    total
}

/// Evaluates Master's underlying context usage and auto-compaction trigger solely from
/// real CLI context occupancy (ratio + absolute cap), falling back to visible-token /
/// message-count bounds only when no CLI telemetry is present. Zero latency heuristics.
pub fn evaluate_master_context_usage(
    used_tokens: Option<i64>,
    context_window: Option<i64>,
    provider_id: &str,
    model: &str,
    active_messages: &[MasterMessage],
) -> MasterContextUsage {
    let clean_used = used_tokens.filter(|&u| u > 0);
    let effective_window = context_window
        .filter(|&w| w > 0)
        .or_else(|| clean_used.map(|_| infer_context_window(provider_id, model)));
    let usage_ratio = match (clean_used, effective_window) {
        (Some(u), Some(w)) if w > 0 => Some((u as f64) / (w as f64)),
        _ => None,
    };
    let active_count = active_messages.len();

    let should_auto_compact = match clean_used {
        Some(used) => {
            let ratio_hit = usage_ratio
                .map(|r| r >= AUTO_COMPACT_RATIO_THRESHOLD)
                .unwrap_or(false);
            let emergency_hit = usage_ratio
                .map(|r| r >= AUTO_COMPACT_EMERGENCY_RATIO_THRESHOLD)
                .unwrap_or(false);
            let cap_hit = used >= AUTO_COMPACT_ABS_TOKEN_CAP;
            emergency_hit || (active_count >= AUTO_COMPACT_MIN_ACTIVE_MESSAGES && (ratio_hit || cap_hit))
        }
        None => {
            active_count >= AUTO_COMPACT_FALLBACK_MESSAGE_COUNT
                || estimate_messages_tokens(active_messages) >= AUTO_COMPACT_FALLBACK_VISIBLE_TOKENS
        }
    };

    MasterContextUsage {
        used_tokens: clean_used,
        context_window: effective_window,
        usage_ratio,
        is_exact: clean_used.is_some(),
        auto_compact_ratio_threshold: AUTO_COMPACT_RATIO_THRESHOLD,
        auto_compact_token_cap: AUTO_COMPACT_ABS_TOKEN_CAP,
        active_message_count: active_count,
        should_auto_compact,
    }
}

/// Formats a compact human-readable token count (`112K`, `1.0M`, `850`).
pub fn format_compact_tokens_label(tokens: i64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", (tokens as f64) / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{}K", ((tokens as f64) / 1_000.0).round() as i64)
    } else {
        tokens.max(0).to_string()
    }
}

/// Parses protocol-verified real context occupancy and window size from raw NDJSON
/// lines emitted by `claude -p --output-format stream-json --verbose` or `codex exec --json`.
pub(crate) fn extract_provider_line_usage(
    provider_id: &str,
    raw_line: &str,
    observed_used: &mut Option<i64>,
    observed_window: &mut Option<i64>,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw_line) else {
        return;
    };
    let pid = normalize_provider_id(provider_id);
    match pid.as_str() {
        "claude" => {
            let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if kind == "assistant" {
                // Each assistant message carries the live context occupancy for that API call;
                // keeping the latest assistant event avoids summing multi-step tool loops.
                if let Some(usage) = val.get("message").and_then(|m| m.get("usage")) {
                    let input = usage.get("input_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                    let cache_read = usage
                        .get("cache_read_input_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let cache_create = usage
                        .get("cache_creation_input_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let output = usage.get("output_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                    let total = input + cache_read + cache_create + output;
                    if total > 0 {
                        *observed_used = Some(total);
                    }
                }
            } else if kind == "result" {
                // `modelUsage.<model>.contextWindow` gives exact context window capacity.
                if let Some(model_map) = val.get("modelUsage").and_then(|v| v.as_object()) {
                    for entry in model_map.values() {
                        if let Some(cw) = entry.get("contextWindow").and_then(|v| v.as_i64()) {
                            if cw > 0 {
                                *observed_window = Some(
                                    observed_window.map(|prev| prev.max(cw)).unwrap_or(cw),
                                );
                            }
                        }
                    }
                }
                // Fallback to result.usage only if no assistant-turn usage was captured.
                if observed_used.is_none() {
                    if let Some(usage) = val.get("usage") {
                        let input = usage.get("input_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                        let cache_read = usage
                            .get("cache_read_input_tokens")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let cache_create = usage
                            .get("cache_creation_input_tokens")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let output = usage.get("output_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                        let total = input + cache_read + cache_create + output;
                        if total > 0 {
                            *observed_used = Some(total);
                        }
                    }
                }
            }
        }
        "codex"
            if val.get("type").and_then(|v| v.as_str()) == Some("turn.completed") => {
                if let Some(usage) = val.get("usage") {
                    // Verified against codex-cli 0.180.0: `cached_input_tokens` is a subset of `input_tokens`.
                    let input = usage.get("input_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                    let output = usage.get("output_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                    let total = input + output;
                    if total > 0 {
                        *observed_used = Some(total);
                    }
                }
            }
        _ => {}
    }
}

/// Snapshot of Master's live execution state for frontend hydration on reload / reconnect.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterRuntimeState {
    pub busy: bool,
    pub status_text: String,
    pub stream: MasterStreamEvent,
    pub trace: MasterTraceEvent,
    #[serde(default)]
    pub context_usage: MasterContextUsage,
}

impl Default for MasterRuntimeState {
    fn default() -> Self {
        Self {
            busy: false,
            status_text: String::new(),
            stream: MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            },
            trace: MasterTraceEvent {
                active: false,
                steps: vec![],
            },
            context_usage: MasterContextUsage::default(),
        }
    }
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
     - `create_team` / `get_team_detail` / `post_team_message` / `disband_team` | `send_to_task` | `get_task_detail` / `get_task_diff` / `stop_task` / `merge_task_worktree` / `cleanup_task_worktree` / `run_task_verification` / `deliver_task` | `start_workflow_run` / `list_workflow_runs` / `advance_workflow_step` | `archive_task` / `unarchive_task` / `archive_completed_tasks` / `delete_task`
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

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        if max_chars <= 1 {
            return "…".to_string();
        }
        let prefix: String = taken.chars().take(max_chars - 1).collect();
        format!("{}…", prefix)
    } else {
        taken
    }
}

fn is_non_terminal_task_status(status: &str) -> bool {
    matches!(status, "queued" | "running" | "waiting_input" | "standby")
}

fn is_terminal_visible_task_status(status: &str) -> bool {
    matches!(status, "done" | "error" | "stopped")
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
        } else if is_non_terminal_task_status(&t.status) {
            non_terminal.push(t);
        } else if is_terminal_visible_task_status(&t.status) {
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
        .filter(|t| t.status != "disbanded")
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

fn build_live_state_prefix(orch: &Orchestrator) -> String {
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
            if p.verify_command.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()) {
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

/// Authoritative MCP server name attached to `agy acp` Master sessions via ACP `mcpServers`.
/// Kept identical to the historical `agent-teams-orchestrator_orchestrator` namespace so both
/// `MASTER_SYSTEM_RULES` and resumed historical `agy` conversations keep working seamlessly.
pub const MASTER_ACP_MCP_SERVER_NAME: &str = "agent-teams-orchestrator_orchestrator";

/// Builds the ACP `mcpServers` array passed to both `session/new` and `session/load`.
/// Explicitly passing the live HTTP MCP endpoint on `session/load` ensures `agy acp`
/// immediately re-handshakes (`initialize` + `tools/list`) after app restarts or turn cancels.
pub fn build_master_acp_mcp_servers(mcp_url: &str) -> Value {
    let trimmed = mcp_url.trim();
    if trimmed.is_empty() {
        json!([])
    } else {
        json!([{
            "type": "http",
            "name": MASTER_ACP_MCP_SERVER_NAME,
            "url": trimmed,
            "headers": []
        }])
    }
}

/// Returns true when an ACP `stopReason` indicates the turn was aborted/cancelled
/// rather than completed normally.
pub(crate) fn is_aborted_stop_reason(stop_reason: &str) -> bool {
    matches!(
        stop_reason.trim().to_ascii_lowercase().as_str(),
        "cancelled" | "canceled" | "aborted" | "interrupted"
    )
}

/// Evaluates whether an empty Master response text is permissible (only when at least one
/// tool call was executed during the turn; otherwise an empty reply indicates an aborted or
/// corrupted turn and must NEVER be masked as "已处理完成。").
pub(crate) fn finalize_master_response_text(clean: &str, saw_tool_call: bool) -> Result<String> {
    if !clean.is_empty() {
        Ok(clean.to_string())
    } else if saw_tool_call {
        Ok("已处理完成。".to_string())
    } else {
        Err(anyhow!("总控未返回有效回复内容（连接可能已中断）"))
    }
}

pub struct PersistentMasterAcp {
    child: Child,
    pid: u32,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    ws: PathBuf,
    mcp_url: String,
    session_id: String,
    current_model: String,
    available_models: Vec<String>,
    next_id: u64,
}

pub struct PromptOutcome {
    pub text: String,
    pub used_tokens: Option<i64>,
    pub context_window: Option<i64>,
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

/// Extracts available model IDs from ACP `session/new` or `session/load` result (`models.availableModels`).
fn extract_acp_available_models(res: &Value) -> Vec<String> {
    res.get("models")
        .and_then(|m| m.get("availableModels"))
        .and_then(|arr| arr.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.get("modelId")
                        .and_then(|v| v.as_str())
                        .or_else(|| item.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn extract_acp_current_model(res: &Value) -> Option<String> {
    res.get("models")
        .and_then(|m| m.get("currentModelId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Resolves the `agy acp` model for Master turns:
/// - If the user explicitly configured `raw` (non-empty), preserves `resolve_agy_acp_model(raw)`.
/// - If `raw` is empty, picks the best fast low-thinking model from `available_models` in priority order:
///   `gemini-4-hydrogen-low` > `gemini-4-neon-low` > `gemini-4-carbon-low` > any `*-low` containing
///   `hydrogen` / `neon` / `flash`. If `available_models` is empty, defaults to `gemini-4-hydrogen-low`.
pub(crate) fn resolve_agy_master_model(raw: &str, available_models: &[String]) -> String {
    if !raw.trim().is_empty() {
        return resolve_agy_acp_model(raw);
    }
    if available_models.is_empty() {
        return DEFAULT_AGY_MASTER_FAST_MODEL.to_string();
    }
    const PREFERRED_EXACT: [&str; 3] = [
        "gemini-4-hydrogen-low",
        "gemini-4-neon-low",
        "gemini-4-carbon-low",
    ];
    for candidate in PREFERRED_EXACT {
        if let Some(found) = available_models
            .iter()
            .find(|m| m.trim().eq_ignore_ascii_case(candidate))
        {
            return found.trim().to_string();
        }
    }
    for keyword in ["hydrogen", "neon", "flash"] {
        if let Some(found) = available_models.iter().find(|m| {
            let lower = m.trim().to_ascii_lowercase();
            lower.ends_with("-low") && lower.contains(keyword)
        }) {
            return found.trim().to_string();
        }
    }
    String::new()
}

fn default_master_thinking_hint(locale: i18n::Locale) -> String {
    match locale {
        i18n::Locale::ZhCn => "总控正在思考调度方案...".to_string(),
        i18n::Locale::EnUs => "Master is thinking...".to_string(),
    }
}

fn clean_thought_candidate(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches(['#', '*', '-', '>', '`', '•', ' '])
        .trim_end_matches(['*', ':', '：', '`', ' '])
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        || trimmed.starts_with('[')
        || trimmed.starts_with('<')
        || trimmed.contains("</")
        || trimmed.contains("```")
    {
        return None;
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let readable_chars = collapsed
        .chars()
        .filter(|c| c.is_alphanumeric() || !c.is_ascii())
        .count();
    if readable_chars < 2 {
        return None;
    }
    Some(truncate_chars(&collapsed, 32))
}

/// Extracts a concise (<= 32 chars) human-readable heading or phrase from Master's streaming
/// thought buffer for transient UI busy status, falling back to a localized default.
pub(crate) fn extract_master_thought_hint(thought_buf: &str, locale: i18n::Locale) -> String {
    // 1. Prefer the latest complete bold markdown heading `**...**`
    let mut scan = thought_buf;
    while let Some(end_idx) = scan.rfind("**") {
        let before_end = &scan[..end_idx];
        if let Some(start_idx) = before_end.rfind("**") {
            let inner = &before_end[start_idx + 2..];
            if !inner.contains('\n') {
                if let Some(clean) = clean_thought_candidate(inner) {
                    return clean;
                }
            }
            scan = &before_end[..start_idx];
        } else {
            break;
        }
    }

    // 2. Otherwise inspect the latest non-empty line
    for line in thought_buf.lines().rev() {
        if let Some(clean) = clean_thought_candidate(line) {
            return clean;
        }
    }

    default_master_thinking_hint(locale)
}

impl PersistentMasterAcp {
    pub async fn spawn(
        agy_path: &str,
        ws: PathBuf,
        mcp_url: String,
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
            mcp_url,
            session_id: String::new(),
            current_model: String::new(),
            available_models: Vec::new(),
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
        let res = self
            .rpc_simple(
                "session/load",
                json!({
                    "sessionId": sid,
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": build_master_acp_mcp_servers(&self.mcp_url)
                }),
            )
            .await?;
        self.session_id = sid.to_string();
        let models = extract_acp_available_models(&res);
        if !models.is_empty() {
            self.available_models = models;
        }
        self.current_model = extract_acp_current_model(&res).unwrap_or_default();
        self.ensure_model(target_model).await?;
        Ok(())
    }

    pub async fn new_session(&mut self, target_model: &str) -> Result<()> {
        let res = self
            .rpc_simple(
                "session/new",
                json!({
                    "cwd": self.ws.to_string_lossy().to_string(),
                    "mcpServers": build_master_acp_mcp_servers(&self.mcp_url)
                }),
            )
            .await?;
        let sid = res
            .get("sessionId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("ACP session/new 未返回 sessionId"))?
            .to_string();
        self.session_id = sid;
        let models = extract_acp_available_models(&res);
        if !models.is_empty() {
            self.available_models = models;
        }
        self.current_model = extract_acp_current_model(&res).unwrap_or_default();
        self.ensure_model(target_model).await?;
        Ok(())
    }

    pub async fn ensure_model(&mut self, target_model: &str) -> Result<()> {
        let is_auto_default = target_model.trim().is_empty();
        let resolved = resolve_agy_master_model(target_model, &self.available_models);
        let trimmed = resolved.trim();
        if trimmed.is_empty() || self.current_model == trimmed {
            return Ok(());
        }
        match self
            .rpc_simple(
                "session/set_model",
                json!({
                    "sessionId": self.session_id,
                    "modelId": trimmed
                }),
            )
            .await
        {
            Ok(_) => {
                self.current_model = trimmed.to_string();
                Ok(())
            }
            Err(e) if is_auto_default => {
                logging::warn(
                    "master-acp",
                    &format!(
                        "自动切换总控快思考模型 '{}' 失败，已忽略并继续使用默认模型: {}",
                        trimmed, e
                    ),
                );
                Ok(())
            }
            Err(e) => Err(e),
        }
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
            if !attachments::is_image_mime(&att.mime_type) {
                continue;
            }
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
                        &format!("读取图片附件 {} 失败: {}", att.id, e),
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

        let locale = i18n::normalize_locale(
            &orch
                .db
                .load_settings()
                .map(|s| s.language)
                .unwrap_or_default(),
        );
        let mut response_text = String::new();
        let mut thought_buf = String::new();
        let mut saw_tool_call = false;
        let mut trace_steps: Vec<MasterTraceStep> = Vec::new();
        let mut observed_used_tokens: Option<i64> = None;
        let mut observed_context_window: Option<i64> = None;
        let mut last_stream_emit = Instant::now() - Duration::from_secs(10);
        let mut last_thought_emit = Instant::now() - Duration::from_secs(10);

        let emit_live = !stream_role.is_empty();
        let clear_live_events = || {
            if !emit_live {
                return;
            }
            orch.emit_master_stream(MasterStreamEvent {
                active: false,
                role: stream_role.to_string(),
                text: String::new(),
            });
            orch.emit_master_trace(MasterTraceEvent {
                active: false,
                steps: vec![],
            });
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
                if emit_live && !response_text.trim().is_empty() {
                    orch.emit_master_stream(MasterStreamEvent {
                        active: true,
                        role: stream_role.to_string(),
                        text: crate::directives::strip_streaming_directive_tail(&response_text),
                    });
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
                if is_aborted_stop_reason(stop_reason)
                    || orch.master_cancel_requested.load(Ordering::SeqCst)
                    || orch.shutting_down.load(Ordering::SeqCst)
                {
                    clear_live_events();
                    return Err(PromptError {
                        err: anyhow!("已手动取消本轮请求"),
                        saw_tool_call,
                        cancelled: true,
                    });
                }
                if let Some(usage) = val.get("result").and_then(|r| r.get("usage")) {
                    if observed_used_tokens.is_none() {
                        if let Some(tot) = usage.get("totalTokens").and_then(|v| v.as_i64()) {
                            if tot > 0 {
                                observed_used_tokens = Some(tot);
                            }
                        } else {
                            let inp = usage.get("inputTokens").and_then(|v| v.as_i64()).unwrap_or(0);
                            let out = usage.get("outputTokens").and_then(|v| v.as_i64()).unwrap_or(0);
                            if inp + out > 0 {
                                observed_used_tokens = Some(inp + out);
                            }
                        }
                    }
                }
                let clean = response_text.trim().to_string();
                let text = match finalize_master_response_text(&clean, saw_tool_call) {
                    Ok(t) => t,
                    Err(err) => {
                        clear_live_events();
                        return Err(PromptError {
                            err,
                            saw_tool_call,
                            cancelled: false,
                        });
                    }
                };
                return Ok(PromptOutcome {
                    text,
                    used_tokens: observed_used_tokens,
                    context_window: observed_context_window,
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
                        "agent_thought_chunk" => {
                            if let Some(delta) = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|t| t.as_str())
                                .or_else(|| update.get("text").and_then(|t| t.as_str()))
                            {
                                if !delta.is_empty() {
                                    thought_buf.push_str(delta);
                                    if thought_buf.len() > 4096 {
                                        let mut cut = thought_buf.len().saturating_sub(2048);
                                        while !thought_buf.is_char_boundary(cut)
                                            && cut < thought_buf.len()
                                        {
                                            cut += 1;
                                        }
                                        thought_buf.drain(..cut);
                                    }
                                    if emit_live && last_thought_emit.elapsed() >= MASTER_THOUGHT_THROTTLE {
                                        last_thought_emit = Instant::now();
                                        let hint = extract_master_thought_hint(&thought_buf, locale);
                                        orch.emit_master_busy(true, &hint);
                                    }
                                }
                            }
                        }
                        "agent_message_chunk" => {
                            if let Some(delta) = update
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(|t| t.as_str())
                            {
                                if !delta.is_empty() {
                                    thought_buf.clear();
                                    // Mark any running tool steps complete once Master begins streaming its answer
                                    let mut changed = false;
                                    for step in &mut trace_steps {
                                        if step.status == "running" {
                                            step.status = "done".to_string();
                                            changed = true;
                                        }
                                    }
                                    if emit_live && changed {
                                        orch.emit_master_trace(MasterTraceEvent {
                                            active: true,
                                            steps: trace_steps.clone(),
                                        });
                                    }
                                    response_text.push_str(delta);
                                    if emit_live && last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE {
                                        last_stream_emit = Instant::now();
                                        orch.emit_master_stream(MasterStreamEvent {
                                            active: true,
                                            role: stream_role.to_string(),
                                            text: crate::directives::strip_streaming_directive_tail(&response_text),
                                        });
                                    }
                                }
                            }
                        }
                        "tool_call" => {
                            saw_tool_call = true;
                            thought_buf.clear();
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
                            if emit_live {
                                orch.emit_master_trace(MasterTraceEvent {
                                    active: true,
                                    steps: trace_steps.clone(),
                                });
                                orch.emit_master_busy(true, &i18n::master_busy_text(&friendly, locale));
                            }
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
                                    if emit_live {
                                        orch.emit_master_trace(MasterTraceEvent {
                                            active: true,
                                            steps: trace_steps.clone(),
                                        });
                                    }
                                }
                            }
                        }
                        "usage_update" => {
                            // Verified against agy 1.6.4 ACP:
                            // `{"sessionUpdate":"usage_update","used":16390,"size":1048576,"_meta":{"antigravity":{"turnUsage":{"totalTokens":16390,...}}}}`
                            if let Some(used) = update
                                .get("used")
                                .and_then(|v| v.as_i64())
                                .filter(|&v| v > 0)
                                .or_else(|| {
                                    update
                                        .get("_meta")
                                        .and_then(|m| m.get("antigravity"))
                                        .and_then(|a| a.get("turnUsage"))
                                        .and_then(|u| u.get("totalTokens"))
                                        .and_then(|v| v.as_i64())
                                        .filter(|&v| v > 0)
                                })
                            {
                                observed_used_tokens = Some(used);
                            }
                            if let Some(size) = update
                                .get("size")
                                .and_then(|v| v.as_i64())
                                .filter(|&v| v > 0)
                            {
                                observed_context_window = Some(size);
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
    let settings = orch.db.load_settings().unwrap_or_default();
    let master_provider_id = normalize_provider_id(&settings.master_provider);
    let ws = prepare_master_workspace(&mcp_url, &master_provider_id)?;
    let saved_sid = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);
    if master_provider_id != "agy" {
        return Ok(());
    }
    let mut guard = orch.master_acp.lock().await;
    if guard.is_none() {
        let agy_bin = orch.resolve_agy_binary_path(&settings);
        let client = PersistentMasterAcp::spawn(
            &agy_bin,
            ws.clone(),
            mcp_url.clone(),
            &settings.master_model,
            saved_sid.as_deref(),
        )
        .await?;
        orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
        let _ = orch
            .db
            .set_setting("master_conversation_id", client.session_id());
        let fp = crate::mcp::compute_mcp_binding_fingerprint(&mcp_url, &ws);
        let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &fp);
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
            let mcp_url = orch.get_mcp_url();
            if !mcp_url.is_empty() {
                let fp = crate::mcp::compute_mcp_binding_fingerprint(&mcp_url, &client.ws);
                let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &fp);
            }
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

struct CleanupFilesGuard(Vec<PathBuf>);

impl Drop for CleanupFilesGuard {
    fn drop(&mut self) {
        for p in self.0.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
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
    let _cleanup_guard = CleanupFilesGuard(spec.cleanup_files);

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
    let mut observed_used_tokens: Option<i64> = None;
    let mut observed_context_window: Option<i64> = None;
    let mut last_stream_emit = Instant::now() - Duration::from_secs(10);

    let emit_live = !stream_role.is_empty();
    let clear_live_events = || {
        if !emit_live {
            return;
        }
        orch.emit_master_stream(MasterStreamEvent {
            active: false,
            role: stream_role.to_string(),
            text: String::new(),
        });
        orch.emit_master_trace(MasterTraceEvent {
            active: false,
            steps: vec![],
        });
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
                extract_provider_line_usage(
                    &provider_id,
                    trimmed,
                    &mut observed_used_tokens,
                    &mut observed_context_window,
                );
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
                            if emit_live && accumulated.is_empty() {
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
                            if emit_live && last_stream_emit.elapsed() >= MASTER_STREAM_THROTTLE {
                                last_stream_emit = Instant::now();
                                orch.emit_master_stream(MasterStreamEvent {
                                    active: true,
                                    role: stream_role.to_string(),
                                    text: crate::directives::strip_streaming_directive_tail(&accumulated),
                                });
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
                            if emit_live {
                                if step_status == "running" {
                                    orch.emit_master_busy(true, &format!("{}...", title));
                                }
                                orch.emit_master_trace(MasterTraceEvent {
                                    active: true,
                                    steps: trace_steps.clone(),
                                });
                            }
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
        if emit_live {
            orch.emit_master_stream(MasterStreamEvent {
                active: true,
                role: stream_role.to_string(),
                text: crate::directives::strip_streaming_directive_tail(&best_text),
            });
        }
        return Ok(PromptOutcome {
            text: best_text,
            used_tokens: observed_used_tokens,
            context_window: observed_context_window,
        });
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
        used_tokens: observed_used_tokens,
        context_window: observed_context_window,
    })
}

async fn run_provider_master_turn(
    orch: &Orchestrator,
    settings: &crate::models::AppSettings,
    master_provider_id: &str,
    mcp_url: &str,
    ws: &Path,
    full_prompt: &str,
    att_list: &[Attachment],
    stream_role: &str,
    has_compacted_summary: bool,
) -> Result<PromptOutcome> {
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
    // prepend compact recent Master chat history unless we already have a freshly compacted summary.
    let initial_prompt = if saved_session_id.is_none() && !has_compacted_summary {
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

    if !stream_role.is_empty() {
        orch.emit_master_busy(
            true,
            &format!("{} 总控大管家正在调度...", master_provider_id),
        );
    }

    match run_provider_master_attempt(orch, Arc::clone(&provider), &req, stream_role, loc).await {
        Ok(outcome) => Ok(outcome),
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
            Ok(PromptOutcome {
                text: msg,
                used_tokens: None,
                context_window: None,
            })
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
                Ok(outcome) => Ok(outcome),
                Err(retry_err) if retry_err.cancelled => Ok(PromptOutcome {
                    text: match loc {
                        i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                        i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                    },
                    used_tokens: None,
                    context_window: None,
                }),
                Err(retry_err) => Err(retry_err.err),
            }
        }
        Err(pe) => Err(pe.err),
    }
}

fn strip_compacted_summary_tag(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let open = "<compacted_session_summary>";
    let close = "</compacted_session_summary>";
    let Some(start) = lower.find(open) else {
        return raw.to_string();
    };
    let body_start = start + open.len();
    if let Some(rel_end) = lower[body_start..].find(close) {
        let mut out = raw.to_string();
        out.replace_range(start..body_start + rel_end + close.len(), "");
        out
    } else {
        raw[..start].to_string()
    }
}

fn clean_message_for_digest(raw: &str) -> String {
    let extracted = crate::directives::extract_master_directives(raw);
    let cleaned = strip_compacted_summary_tag(&extracted.clean_text);
    cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Scans chronological `master_messages` from the end for the most recent `📦 ` compaction
/// divider, returning the uncompacted tail (capped at `max_count`) and any previous summary body.
pub(crate) fn slice_uncompacted_messages(
    messages: &[MasterMessage],
    max_count: usize,
) -> (&[MasterMessage], Option<String>) {
    let divider_idx = messages.iter().rposition(|m| {
        m.role == "system_event" && m.content.trim_start().starts_with(COMPACTION_DIVIDER_PREFIX)
    });
    let (tail, prior_divider_summary) = match divider_idx {
        Some(idx) => {
            let body = messages[idx]
                .content
                .lines()
                .skip(1)
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string();
            let prior = (!body.is_empty()).then_some(body);
            (&messages[idx + 1..], prior)
        }
        None => (messages, None),
    };
    let start = tail.len().saturating_sub(max_count);
    (&tail[start..], prior_divider_summary)
}

/// Sanitizes a raw LLM compaction response: strips forbidden UI/protocol tags & code fences,
/// keeps crisp bullet lines, and caps at `max_chars` (UTF-8 char-safe).
pub(crate) fn sanitize_compacted_summary(raw: &str, max_chars: usize) -> String {
    let extracted = crate::directives::extract_master_directives(raw);
    let cleaned = strip_compacted_summary_tag(&extracted.clean_text);
    let lines: Vec<String> = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .map(|l| l.to_string())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    truncate_chars(&lines.join("\n"), max_chars)
}

/// Deterministic zero-LLM structured digest of recent messages (<= 1200 chars)
/// used as a guaranteed fallback whenever the fast LLM summarization turn is unavailable or times out.
pub(crate) fn build_deterministic_compaction_digest(
    messages: &[MasterMessage],
    prior_summary: Option<&str>,
    locale: i18n::Locale,
) -> String {
    let mut sections: Vec<String> = Vec::new();

    // 1. Prior preferences / constraints carried forward (preserve multiple lines up to 360 chars)
    if let Some(prev) = prior_summary.map(str::trim).filter(|s| !s.is_empty()) {
        let kept_lines: Vec<String> = prev
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("###"))
            .take(4)
            .map(|l| {
                let stripped = l
                    .trim_start_matches(['-', '*', '•', ' '])
                    .trim();
                format!("- {}", truncate_chars(stripped, 110))
            })
            .filter(|l| l.len() > 2)
            .collect();
        if !kept_lines.is_empty() {
            let heading = match locale {
                i18n::Locale::ZhCn => "### 前期偏好与既定共识",
                i18n::Locale::EnUs => "### Prior Preferences & Decisions",
            };
            sections.push(format!("{}\n{}", heading, kept_lines.join("\n")));
        }
    }

    // 2. Recent user directives & constraints
    let user_snippets: Vec<String> = messages
        .iter()
        .filter(|m| m.role == "user")
        .map(|m| clean_message_for_digest(&m.content))
        .filter(|s| !s.is_empty())
        .collect();
    if !user_snippets.is_empty() {
        let user_start = user_snippets.len().saturating_sub(4);
        let prefix = match locale {
            i18n::Locale::ZhCn => "用户需求：",
            i18n::Locale::EnUs => "User request: ",
        };
        let heading = match locale {
            i18n::Locale::ZhCn => "### 用户诉求与决策",
            i18n::Locale::EnUs => "### User Requests & Decisions",
        };
        let lines: Vec<String> = user_snippets[user_start..]
            .iter()
            .map(|snippet| format!("- {}{}", prefix, truncate_chars(snippet, 120)))
            .collect();
        sections.push(format!("{}\n{}", heading, lines.join("\n")));
    }

    // 3. Ongoing outcomes & key deliverables
    let outcome_snippets: Vec<String> = messages
        .iter()
        .filter(|m| m.role == "assistant" || m.role == "system_event")
        .map(|m| clean_message_for_digest(&m.content))
        .filter(|s| !s.is_empty())
        .collect();
    if !outcome_snippets.is_empty() {
        let out_start = outcome_snippets.len().saturating_sub(3);
        let prefix = match locale {
            i18n::Locale::ZhCn => "最新进展：",
            i18n::Locale::EnUs => "Latest outcome: ",
        };
        let heading = match locale {
            i18n::Locale::ZhCn => "### 进行中事项与最新进展",
            i18n::Locale::EnUs => "### Ongoing Work & Latest Outcomes",
        };
        let lines: Vec<String> = outcome_snippets[out_start..]
            .iter()
            .map(|snippet| format!("- {}{}", prefix, truncate_chars(snippet, 130)))
            .collect();
        sections.push(format!("{}\n{}", heading, lines.join("\n")));
    }

    if sections.is_empty() {
        return match locale {
            i18n::Locale::ZhCn => "- 已整理近期总控对话上下文。".to_string(),
            i18n::Locale::EnUs => "- Compacted recent Master conversation context.".to_string(),
        };
    }

    truncate_chars(&sections.join("\n"), COMPACTED_SUMMARY_MAX_CHARS)
}

/// Extracts the most recent 2–3 user/assistant exchanges (up to `COMPACTION_HOT_TAIL_MAX_MESSAGES`)
/// immediately preceding the latest `📦` compaction divider (stopping at any earlier divider),
/// so the fresh post-compaction session never suffers amnesia on what was just discussed.
pub(crate) fn slice_hot_tail_before_latest_divider(messages: &[MasterMessage]) -> Vec<String> {
    let Some(latest_div_idx) = messages.iter().rposition(|m| {
        m.role == "system_event" && m.content.trim_start().starts_with(COMPACTION_DIVIDER_PREFIX)
    }) else {
        return vec![];
    };
    let segment_start = messages[..latest_div_idx]
        .iter()
        .rposition(|m| {
            m.role == "system_event"
                && m.content.trim_start().starts_with(COMPACTION_DIVIDER_PREFIX)
        })
        .map(|idx| idx + 1)
        .unwrap_or(0);

    let segment = &messages[segment_start..latest_div_idx];
    let mut picked: Vec<String> = Vec::new();
    let mut total_chars = 0usize;

    for m in segment.iter().rev() {
        if m.role != "user" && m.role != "assistant" {
            continue;
        }
        let cleaned = clean_message_for_digest(&m.content);
        if cleaned.is_empty() {
            continue;
        }
        let role_label = if m.role == "user" { "User" } else { "Master" };
        let entry = format!(
            "[{}] {}",
            role_label,
            truncate_chars(&cleaned, COMPACTION_HOT_TAIL_PER_MSG_CHARS)
        );
        let entry_chars = entry.chars().count();
        if !picked.is_empty() && total_chars + entry_chars > COMPACTION_HOT_TAIL_TOTAL_CHARS {
            break;
        }
        total_chars += entry_chars;
        picked.push(entry);
        if picked.len() >= COMPACTION_HOT_TAIL_MAX_MESSAGES {
            break;
        }
    }

    picked.reverse();
    picked
}

pub(crate) fn format_hot_tail_block(lines: &[String]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "<RECENT_CONVERSATION_TAIL>\n{}\n</RECENT_CONVERSATION_TAIL>\n\n",
        lines.join("\n")
    )
}

pub(crate) fn format_compacted_summary_block(summary: &str) -> String {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    format!(
        "<COMPACTED_SESSION_SUMMARY>\n{}\n</COMPACTED_SESSION_SUMMARY>\n\n",
        trimmed
    )
}

pub(crate) fn assemble_master_turn_prompt(
    live_state: &str,
    playbook: &str,
    att_manifest: &str,
    compacted_summary: Option<&str>,
    hot_tail: Option<&str>,
    prompt: &str,
) -> String {
    let compacted_prefix = compacted_summary
        .map(format_compacted_summary_block)
        .unwrap_or_default();
    let tail_prefix = hot_tail.unwrap_or_default();
    format!(
        "{}{}{}{}{}{}",
        live_state, playbook, att_manifest, compacted_prefix, tail_prefix, prompt
    )
}

pub(crate) fn finalize_compacted_summary_after_turn(
    db: &crate::db::Database,
    had_compacted: bool,
    turn_succeeded: bool,
) {
    if had_compacted && turn_succeeded {
        let _ = db.set_setting(MASTER_COMPACTED_SUMMARY_KEY, "");
    }
}

fn build_compaction_llm_prompt(
    messages: &[MasterMessage],
    prior_summary: Option<&str>,
    locale: i18n::Locale,
) -> String {
    let mut transcript = String::new();
    if let Some(prev) = prior_summary.map(str::trim).filter(|s| !s.is_empty()) {
        transcript.push_str("[Prior Compacted Summary]\n");
        transcript.push_str(&truncate_chars(prev, 900));
        transcript.push_str("\n\n");
    }
    for m in messages {
        let role = match m.role.as_str() {
            "user" => "User",
            "system_event" => "System",
            _ => "Master",
        };
        let snippet = truncate_chars(&clean_message_for_digest(&m.content), 320);
        if !snippet.is_empty() {
            transcript.push_str(&format!("[{}] {}\n", role, snippet));
        }
    }

    match locale {
        i18n::Locale::ZhCn => format!(
            "请将以下总控会话蒸馏为结构化中文摘要（总长度严格 <= 1100 字），按以下三个固定小节输出：\n\
             ### 用户偏好与硬约束\n\
             - ...\n\
             ### 已敲定决策与方案\n\
             - ...\n\
             ### 进行中事项与关键标识\n\
             - （保留关键分支名、任务名、文件路径、核心参数）\n\n\
             硬性约束：\n\
             1. 禁止调用任何工具。\n\
             2. 禁止输出 <ui_cards> 或 <next_actions> 标签。\n\
             3. 省略寒暄与大段原文，只保留可复用结论；若某小节无内容可省略该小节，不要额外开场白或结束语。\n\n\
             <CONVERSATION_TO_COMPACT>\n{}\n</CONVERSATION_TO_COMPACT>",
            transcript
        ),
        i18n::Locale::EnUs => format!(
            "Distill the following Master conversation into a structured English summary (strictly <= 1100 chars total) using these three sections:\n\
             ### User Preferences & Constraints\n\
             - ...\n\
             ### Confirmed Decisions\n\
             - ...\n\
             ### Ongoing Work & Key Identifiers\n\
             - (preserve key branch names, task titles, file paths, core parameters)\n\n\
             Hard rules:\n\
             1. Do NOT call any tools.\n\
             2. Do NOT output <ui_cards> or <next_actions> tags.\n\
             3. Omit filler and raw dumps; skip any empty section, with no preamble or closing remark.\n\n\
             <CONVERSATION_TO_COMPACT>\n{}\n</CONVERSATION_TO_COMPACT>",
            transcript
        ),
    }
}

async fn try_llm_compaction_summary(
    orch: &Orchestrator,
    compaction_prompt: &str,
    timeout: Duration,
) -> Option<String> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return None;
    }
    let settings = orch.db.load_settings().unwrap_or_default();
    let master_provider_id = normalize_provider_id(&settings.master_provider);
    let ws = prepare_master_workspace(&mcp_url, &master_provider_id).ok()?;

    let res = tokio::time::timeout(timeout, async {
        if master_provider_id != "agy" {
            return run_provider_master_turn(
                orch,
                &settings,
                &master_provider_id,
                &mcp_url,
                &ws,
                compaction_prompt,
                &[],
                "",
                true,
            )
            .await
            .map(|o| o.text);
        }

        let mut guard = orch.master_acp.lock().await;
        if guard.is_none() {
            let saved_sid = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);
            let agy_bin = orch.resolve_agy_binary_path(&settings);
            let client = PersistentMasterAcp::spawn(
                &agy_bin,
                ws.clone(),
                mcp_url.clone(),
                &settings.master_model,
                saved_sid.as_deref(),
            )
            .await?;
            orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
            *guard = Some(client);
        }
        if let Some(ref mut client) = *guard {
            let _ = client.ensure_model(&settings.master_model).await;
            match client.prompt(orch, compaction_prompt, &[], "").await {
                Ok(outcome) => return Ok(outcome.text),
                Err(pe) => {
                    client.kill();
                    orch.master_acp_pid.store(0, Ordering::SeqCst);
                    *guard = None;
                    return Err(pe.err);
                }
            }
        }
        Err(anyhow!("compaction client unavailable"))
    })
    .await;

    match res {
        Ok(Ok(raw)) => {
            let cleaned = sanitize_compacted_summary(&raw, COMPACTED_SUMMARY_MAX_CHARS);
            if cleaned.chars().count() >= 10 {
                Some(cleaned)
            } else {
                None
            }
        }
        Ok(Err(e)) => {
            logging::warn(
                "master-compact",
                &format!("总控摘要 LLM 压缩失败，自动回退为确定性滚动摘要: {}", e),
            );
            None
        }
        Err(_) => {
            logging::warn(
                "master-compact",
                &format!(
                    "总控摘要 LLM 压缩超时（{}s），自动回退为确定性滚动摘要",
                    timeout.as_secs()
                ),
            );
            // Kill any hung compaction subprocess cleanly before resetting the session
            let pid = orch.master_acp_pid.swap(0, Ordering::SeqCst);
            if pid > 0 {
                kill_process_group(pid);
            }
            if let Ok(mut guard) = orch.master_acp.try_lock() {
                if let Some(ref mut client) = *guard {
                    client.kill();
                }
                *guard = None;
            }
            None
        }
    }
}

/// Produces a structured distilled summary (<= 1200 chars) for Master session compaction:
/// tries 1 fast LLM summarization turn (18s auto / 25s manual, no tools/tags), gracefully
/// falling back to a deterministic structured digest so compaction never fails.
pub async fn distill_master_session_summary(
    orch: &Orchestrator,
    messages: &[MasterMessage],
    prior_summary: Option<&str>,
    locale: i18n::Locale,
    is_auto: bool,
) -> String {
    let prompt = build_compaction_llm_prompt(messages, prior_summary, locale);
    let timeout = if is_auto {
        AUTO_COMPACTION_LLM_TIMEOUT
    } else {
        COMPACTION_LLM_TIMEOUT
    };
    if let Some(llm_summary) = try_llm_compaction_summary(orch, &prompt, timeout).await {
        return llm_summary;
    }
    build_deterministic_compaction_digest(messages, prior_summary, locale)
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

    let settings = orch.db.load_settings().unwrap_or_default();
    let master_provider_id = normalize_provider_id(&settings.master_provider);
    let ws = prepare_master_workspace(&mcp_url, &master_provider_id)?;
    // Ensure any stale CLI session bound to an older MCP port/token/workspace is rotated
    // BEFORE reading `MASTER_COMPACTED_SUMMARY_KEY` so the seeded digest is injected cleanly.
    let _ = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);

    let att_manifest = if att_list.is_empty() {
        String::new()
    } else {
        let mut sections: Vec<String> = Vec::new();
        let mut image_lines: Vec<String> = Vec::new();
        let mut file_entries: Vec<String> = Vec::new();
        let mut remaining_preview_budget: usize = 10_000;

        for att in att_list {
            if attachments::is_image_mime(&att.mime_type) {
                image_lines.push(format!(
                    "- attachment_id: `{}` | 图片: {} ({})",
                    att.id, att.file_name, att.mime_type
                ));
            } else {
                let staged_hint = match attachments::stage_file_into_workspace(att, &ws) {
                    Ok(staged) => format!(" | 工作区可读路径: `{}`", staged.to_string_lossy()),
                    Err(_) => format!(" | 路径: `{}`", att.storage_path),
                };
                let mut entry = format!(
                    "- attachment_id: `{}` | 文件: {} ({}, {} bytes){}",
                    att.id, att.file_name, att.mime_type, att.byte_size, staged_hint
                );
                if remaining_preview_budget >= 400 {
                    let cap = remaining_preview_budget.min(4_000);
                    if let Some(preview) = attachments::extract_text_preview(att, cap) {
                        remaining_preview_budget =
                            remaining_preview_budget.saturating_sub(preview.chars().count());
                        entry.push_str(&format!(
                            "\n<FILE_PREVIEW name=\"{}\">\n{}\n</FILE_PREVIEW>",
                            att.file_name, preview
                        ));
                    }
                }
                file_entries.push(entry);
            }
        }

        if !image_lines.is_empty() {
            sections.push(format!(
                "[用户本次消息附带了以下图片，你已可直接看到图像内容；若需转交给子 Agent，请在 dispatch_task / send_to_task 的 attachment_ids 中传入对应 ID]\n{}",
                image_lines.join("\n")
            ));
        }
        if !file_entries.is_empty() {
            sections.push(format!(
                "[用户本次消息附带了以下文件，文本类已附预览，PDF/大文件可直接读取工作区路径；若需转交给子 Agent，请在 dispatch_task / send_to_task 的 attachment_ids 中传入对应 ID]\n{}",
                file_entries.join("\n")
            ));
        }
        if sections.is_empty() {
            String::new()
        } else {
            format!("\n{}\n", sections.join("\n\n"))
        }
    };

    let playbook_prefix = skill_playbook
        .map(crate::skills::format_playbook_block)
        .unwrap_or_default();

    let compacted_summary = orch
        .db
        .get_setting(MASTER_COMPACTED_SUMMARY_KEY)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let had_compacted = compacted_summary.is_some();

    // Events != Prompts: dynamically attach verbatim recent 2-3 turns ONLY on the first
    // post-compaction turn so the fresh session never forgets what was just discussed.
    let hot_tail_block = if had_compacted {
        orch.db
            .list_master_messages(80)
            .ok()
            .map(|msgs| format_hot_tail_block(&slice_hot_tail_before_latest_divider(&msgs)))
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let full_prompt = assemble_master_turn_prompt(
        &build_live_state_prefix(orch),
        &playbook_prefix,
        &att_manifest,
        compacted_summary.as_deref(),
        hot_tail_block.as_deref(),
        prompt,
    );
    let stream_role = if is_system_callback {
        "system_event"
    } else {
        "assistant"
    };

    if master_provider_id != "agy" {
        let res = run_provider_master_turn(
            orch,
            &settings,
            &master_provider_id,
            &mcp_url,
            &ws,
            &full_prompt,
            att_list,
            stream_role,
            had_compacted,
        )
        .await;
        let succeeded =
            res.is_ok() && !orch.master_cancel_requested.load(Ordering::SeqCst);
        finalize_compacted_summary_after_turn(&orch.db, had_compacted, succeeded);
        return res.map(|outcome| {
            if succeeded {
                orch.record_master_turn_usage(outcome.used_tokens, outcome.context_window);
            }
            outcome.text
        });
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
            let saved_sid = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);
            let agy_bin = orch.resolve_agy_binary_path(&fresh_settings);
            let client = PersistentMasterAcp::spawn(
                &agy_bin,
                ws.clone(),
                mcp_url.clone(),
                &fresh_settings.master_model,
                saved_sid.as_deref(),
            )
            .await?;
            orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
            let fp = crate::mcp::compute_mcp_binding_fingerprint(&mcp_url, &ws);
            let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &fp);
            *guard = Some(client);
        }

        if let Some(ref mut client) = *guard {
            let _ = client.ensure_model(&settings.master_model).await;
            match client.prompt(orch, &full_prompt, att_list, stream_role).await {
                Ok(outcome) => {
                    finalize_compacted_summary_after_turn(&orch.db, had_compacted, true);
                    orch.record_master_turn_usage(outcome.used_tokens, outcome.context_window);
                    return Ok(outcome.text);
                }
                Err(pe) => {
                    client.kill();
                    orch.master_acp_pid.store(0, Ordering::SeqCst);
                    *guard = None;
                    if orch.shutting_down.load(Ordering::SeqCst) {
                        return Err(anyhow!("应用正在关闭，已中止本轮总控请求"));
                    }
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

#[cfg(test)]
mod tests {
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
    fn test_resolve_agy_master_model_preserves_explicit_user_config() {
        let avail = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-hydrogen-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("gemini-4-neon-high", &avail),
            "gemini-4-neon-high"
        );
        assert_eq!(
            resolve_agy_master_model("@high", &avail),
            "gemini-4-hydrogen-high"
        );
        assert_eq!(
            resolve_agy_master_model("@max", &avail),
            "gemini-4-hydrogen-xhigh"
        );
        assert_eq!(
            resolve_agy_master_model("gemini-pro-orchestrator@high", &avail),
            "gemini-pro-orchestrator"
        );
    }

    #[test]
    fn test_resolve_agy_master_model_fast_priority_when_empty() {
        // Priority 1: gemini-4-hydrogen-low
        let all = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-carbon-low".to_string(),
            "gemini-4-neon-low".to_string(),
            "gemini-4-hydrogen-low".to_string(),
        ];
        assert_eq!(resolve_agy_master_model("", &all), "gemini-4-hydrogen-low");

        // Priority 2: gemini-4-neon-low
        let no_hydrogen = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-carbon-low".to_string(),
            "gemini-4-neon-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("   ", &no_hydrogen),
            "gemini-4-neon-low"
        );

        // Priority 3: gemini-4-carbon-low
        let only_carbon = vec![
            "gemini-4-neon-high".to_string(),
            "gemini-4-carbon-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("", &only_carbon),
            "gemini-4-carbon-low"
        );

        // Priority 4: any *-low containing hydrogen / neon / flash
        let future_flash = vec![
            "claude-opus-5-5-high".to_string(),
            "gemini-5-flash-low".to_string(),
        ];
        assert_eq!(
            resolve_agy_master_model("", &future_flash),
            "gemini-5-flash-low"
        );

        // Empty available_models -> default fallback to gemini-4-hydrogen-low
        assert_eq!(resolve_agy_master_model("", &[]), "gemini-4-hydrogen-low");

        // Non-empty available_models with no fast low match -> empty string
        let heavy_only = vec!["claude-opus-5-5-high".to_string()];
        assert_eq!(resolve_agy_master_model("", &heavy_only), "");
    }

    #[test]
    fn test_extract_acp_available_models() {
        let res = json!({
            "sessionId": "sid-1",
            "models": {
                "currentModelId": "gemini-4-neon-high",
                "availableModels": [
                    { "modelId": "gemini-4-neon-high", "name": "Neon High" },
                    { "modelId": "gemini-4-hydrogen-low", "name": "Hydrogen Low" }
                ]
            }
        });
        let models = extract_acp_available_models(&res);
        assert_eq!(
            models,
            vec!["gemini-4-neon-high", "gemini-4-hydrogen-low"]
        );
        assert_eq!(
            extract_acp_current_model(&res).as_deref(),
            Some("gemini-4-neon-high")
        );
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
            tasks.push(make_task(&format!("term-{}", i), "done", None, 500 + i as i64));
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
            tasks.push(make_task(&format!("done-{}", i), "done", None, 100 + i as i64));
        }
        let (task_json, _) = build_live_tasks_and_teams_json(&tasks, &[]);
        // 1 non-terminal + 6 terminal = 7
        assert_eq!(task_json.len(), 7);
    }

    #[test]
    fn test_extract_master_thought_hint() {
        assert_eq!(
            extract_master_thought_hint(
                "**Planning dispatch**\nLooking at projects...",
                i18n::Locale::EnUs
            ),
            "Planning dispatch"
        );
        assert_eq!(
            extract_master_thought_hint(
                "**第一步**\n细节\n**核对活跃任务与小队状态**",
                i18n::Locale::ZhCn
            ),
            "核对活跃任务与小队状态"
        );
        let long = extract_master_thought_hint(
            "**这是一个非常长非常长非常长非常长非常长非常长的思考标题用于测试截断**",
            i18n::Locale::ZhCn,
        );
        assert!(long.chars().count() <= 32);
        assert!(long.ends_with('…'));

        assert_eq!(
            extract_master_thought_hint("   \n{\"id\":\"123\"}\n", i18n::Locale::ZhCn),
            "总控正在思考调度方案..."
        );
        assert_eq!(
            extract_master_thought_hint("", i18n::Locale::EnUs),
            "Master is thinking..."
        );
    }

    fn make_master_msg(role: &str, content: &str, created_at: i64) -> MasterMessage {
        MasterMessage {
            id: uuid::Uuid::new_v4().to_string(),
            role: role.to_string(),
            content: content.to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at,
        }
    }

    #[test]
    fn test_deterministic_compaction_digest_strips_tags_caps_length_and_respects_divider() {
        let msgs = vec![
            make_master_msg("user", "很早以前的任务", 1),
            make_master_msg(
                "system_event",
                "📦 已压缩会话上下文（底层会话已重建，后续对话更轻快）\n\n- 前期偏好：默认使用 codex 写单测",
                2,
            ),
            make_master_msg("user", "帮我重构支付模块并补齐边界测试", 3),
            make_master_msg(
                "assistant",
                "已派发支付重构任务。\n<ui_cards>[{\"type\":\"tasks\"}]</ui_cards>\n<next_actions>[{\"label\":\"看进度\"}]</next_actions>",
                4,
            ),
            make_master_msg("user", "再把超时配置调成 15 分钟", 5),
            make_master_msg("assistant", "已将静默超时调整为 15 分钟。", 6),
        ];

        let (tail, prior) = slice_uncompacted_messages(&msgs, 36);
        assert_eq!(tail.len(), 4);
        assert!(prior
            .as_deref()
            .unwrap_or("")
            .contains("默认使用 codex 写单测"));

        let zh_digest =
            build_deterministic_compaction_digest(tail, prior.as_deref(), i18n::Locale::ZhCn);
        assert!(zh_digest.chars().count() <= COMPACTED_SUMMARY_MAX_CHARS);
        assert!(zh_digest.contains("默认使用 codex 写单测"));
        assert!(zh_digest.contains("重构支付模块"));
        assert!(zh_digest.contains("15 分钟"));
        assert!(!zh_digest.contains("<ui_cards>"));
        assert!(!zh_digest.contains("<next_actions>"));
        assert!(!zh_digest.contains("很早以前的任务"));

        let en_digest =
            build_deterministic_compaction_digest(tail, prior.as_deref(), i18n::Locale::EnUs);
        assert!(en_digest.chars().count() <= COMPACTED_SUMMARY_MAX_CHARS);
        assert!(en_digest.contains("User request:"));
        assert!(en_digest.contains("Latest outcome:"));
    }

    #[test]
    fn test_compacted_summary_transient_injection_and_clear_on_success() {
        let db_path = std::env::temp_dir().join(format!(
            "agent-teams-compact-summary-test-{}.db",
            uuid::Uuid::new_v4()
        ));
        let db = crate::db::Database::open(db_path.clone()).expect("open temp db");
        db.set_setting(MASTER_COMPACTED_SUMMARY_KEY, "- 用户偏好：优先走只读方案")
            .unwrap();

        let stored = db.get_setting(MASTER_COMPACTED_SUMMARY_KEY).unwrap();
        let assembled = assemble_master_turn_prompt(
            "<LIVE_WORKSPACE_STATE>{}</LIVE_WORKSPACE_STATE>\n\n",
            "",
            "",
            stored.as_deref(),
            Some("<RECENT_CONVERSATION_TAIL>\n[User] 上一轮讨论\n</RECENT_CONVERSATION_TAIL>\n\n"),
            "继续优化性能",
        );
        assert!(assembled.contains(
            "<COMPACTED_SESSION_SUMMARY>\n- 用户偏好：优先走只读方案\n</COMPACTED_SESSION_SUMMARY>\n\n<RECENT_CONVERSATION_TAIL>\n[User] 上一轮讨论\n</RECENT_CONVERSATION_TAIL>\n\n继续优化性能"
        ));

        // Failed / cancelled turn must NOT clear the pending compacted summary
        finalize_compacted_summary_after_turn(&db, true, false);
        assert_eq!(
            db.get_setting(MASTER_COMPACTED_SUMMARY_KEY)
                .unwrap()
                .as_deref(),
            Some("- 用户偏好：优先走只读方案")
        );

        // Successful turn clears the pending compacted summary so it is injected once
        finalize_compacted_summary_after_turn(&db, true, true);
        assert_eq!(
            db.get_setting(MASTER_COMPACTED_SUMMARY_KEY)
                .unwrap()
                .as_deref(),
            Some("")
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_clean_message_for_digest_preserves_inline_code_and_prose_mentions() {
        let raw = "禁止在 `<next_actions>` 中引导新建 worktree。\n<next_actions>[{\"label\":\"继续\",\"prompt\":\"续跑\"}]</next_actions>";
        let cleaned = clean_message_for_digest(raw);
        assert_eq!(cleaned, "禁止在 `<next_actions>` 中引导新建 worktree。");

        let prose_only = "禁止在 <next_actions> 中引导新建 worktree。";
        assert_eq!(clean_message_for_digest(prose_only), prose_only);
    }

    #[tokio::test]
    async fn test_reconcile_master_session_mcp_binding_rotates_stale_session_and_preserves_digest() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let db_path = std::env::temp_dir().join(format!(
            "baton-mcp-binding-test-{}.db",
            uuid::Uuid::new_v4()
        ));
        let ws = std::env::temp_dir().join(format!("baton-ws-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&ws).unwrap();

        let db = Arc::new(Database::open(db_path.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let old_url = "http://127.0.0.1:51525/mcp/oldsecret";
        let new_url = "http://127.0.0.1:55504/mcp/newsecret";

        // 1. Seed a saved session bound to old_url + recent user/assistant messages
        db.set_setting("master_conversation_id", "conv-old-51525")
            .unwrap();
        db.set_setting(
            MASTER_SESSION_BINDING_KEY,
            &crate::mcp::compute_mcp_binding_fingerprint(old_url, &ws),
        )
        .unwrap();
        db.append_master_message(&MasterMessage {
            id: "m-bind-1".to_string(),
            role: "user".to_string(),
            content: "合入压缩会话优化到 main".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 1,
        })
        .unwrap();
        db.append_master_message(&MasterMessage {
            id: "m-bind-2".to_string(),
            role: "assistant".to_string(),
            content: "准备合入压缩会话优化分支。".to_string(),
            related_task_ids: vec![],
            attachments: vec![],
            ui_cards: vec![],
            next_actions: vec![],
            quoted_message_id: None,
            created_at: 2,
        })
        .unwrap();

        // 2. Same URL keeps the conversation intact
        assert_eq!(
            reconcile_master_session_mcp_binding(&orch, &ws, old_url).as_deref(),
            Some("conv-old-51525")
        );

        // 3. Port/token change rotates conversation ID and seeds deterministic digest without deleting messages
        assert!(reconcile_master_session_mcp_binding(&orch, &ws, new_url).is_none());
        let settings_after = db.load_settings().unwrap();
        assert!(settings_after.master_conversation_id.is_none());
        let seeded_digest = db
            .get_setting(MASTER_COMPACTED_SUMMARY_KEY)
            .unwrap()
            .unwrap_or_default();
        assert!(seeded_digest.contains("合入压缩会话优化到 main"));
        assert_eq!(db.list_master_messages(10).unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_extract_provider_line_usage_matches_live_claude_and_codex_protocols() {
        // 1. Claude Code stream-json: latest assistant occupancy + modelUsage.contextWindow
        let mut used = None;
        let mut window = None;
        extract_provider_line_usage(
            "claude",
            r#"{"type":"assistant","message":{"usage":{"input_tokens":10000,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"output_tokens":100}}}"#,
            &mut used,
            &mut window,
        );
        assert_eq!(used, Some(10_800));
        // Second assistant turn in multi-step tool loop overwrites (does NOT sum!)
        extract_provider_line_usage(
            "claude",
            r#"{"type":"assistant","message":{"usage":{"input_tokens":21253,"cache_read_input_tokens":512,"cache_creation_input_tokens":0,"output_tokens":63}}}"#,
            &mut used,
            &mut window,
        );
        assert_eq!(used, Some(21_828));
        extract_provider_line_usage(
            "claude",
            r#"{"type":"result","usage":{"input_tokens":50000,"output_tokens":500},"modelUsage":{"deepseek-flash[1m]":{"contextWindow":1000000}}}"#,
            &mut used,
            &mut window,
        );
        // Keeps latest assistant occupancy (21828) and captures exact 1M window
        assert_eq!(used, Some(21_828));
        assert_eq!(window, Some(1_000_000));

        // 2. Codex exec --json: cached_input_tokens is a subset of input_tokens
        let mut codex_used = None;
        let mut codex_window = None;
        extract_provider_line_usage(
            "codex",
            r#"{"type":"turn.completed","usage":{"input_tokens":18517,"cached_input_tokens":10368,"output_tokens":5}}"#,
            &mut codex_used,
            &mut codex_window,
        );
        assert_eq!(codex_used, Some(18_522));
        assert_eq!(codex_window, None);
    }

    #[test]
    fn test_evaluate_master_context_usage_ratio_and_cap_without_latency_noise() {
        let msgs: Vec<MasterMessage> = (0..6)
            .map(|i| make_master_msg(if i % 2 == 0 { "user" } else { "assistant" }, "短对话", i))
            .collect();

        // 16k / 1M = 1.56% -> no auto-compact
        let low = evaluate_master_context_usage(Some(16_390), Some(1_048_576), "agy", "", &msgs);
        assert!(low.is_exact);
        assert!(!low.should_auto_compact);
        assert!(low.usage_ratio.unwrap() < 0.02);

        // 115k / 1M = 11% -> triggers via absolute 110k cap so 1M window doesn't bloat
        let cap_hit =
            evaluate_master_context_usage(Some(115_000), Some(1_048_576), "agy", "", &msgs);
        assert!(cap_hit.should_auto_compact);

        // 135k / 200k = 67.5% -> triggers via 65% ratio threshold
        let ratio_hit =
            evaluate_master_context_usage(Some(135_000), Some(200_000), "claude", "", &msgs);
        assert!(ratio_hit.should_auto_compact);

        // Too few active messages (< 6) doesn't compact at 65%, unless emergency >= 85%
        let two_msgs = &msgs[..2];
        let small_count =
            evaluate_master_context_usage(Some(135_000), Some(200_000), "claude", "", two_msgs);
        assert!(!small_count.should_auto_compact);
        let emergency =
            evaluate_master_context_usage(Some(175_000), Some(200_000), "claude", "", two_msgs);
        assert!(emergency.should_auto_compact);
    }

    #[test]
    fn test_slice_hot_tail_before_latest_divider_keeps_recent_turns_and_stops_at_prior_divider() {
        let msgs = vec![
            make_master_msg("user", "非常老的需求", 1),
            make_master_msg("system_event", "📦 已压缩会话上下文\n\n- 旧摘要", 2),
            make_master_msg("user", "第一轮问题", 3),
            make_master_msg("assistant", "第一轮回答", 4),
            make_master_msg("user", "第二轮关键追问", 5),
            make_master_msg(
                "assistant",
                "第二轮详细方案\n<next_actions>[{\"label\":\"继续\"}]</next_actions>",
                6,
            ),
            make_master_msg("system_event", "📦 已自动压缩会话上下文\n\n### 已敲定决策", 7),
        ];

        let tail = slice_hot_tail_before_latest_divider(&msgs);
        assert_eq!(tail.len(), 4);
        assert!(tail[0].contains("[User] 第一轮问题"));
        assert!(tail[3].contains("[Master] 第二轮详细方案"));
        assert!(!tail[3].contains("<next_actions>"));
        assert!(!tail.iter().any(|l| l.contains("非常老的需求")));
    }
}
