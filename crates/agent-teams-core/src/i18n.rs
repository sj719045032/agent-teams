use crate::models::TaskStatus;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

impl Locale {
    pub const fn as_code(self) -> &'static str {
        match self {
            Locale::ZhCn => "zh-CN",
            Locale::EnUs => "en-US",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Locale::ZhCn => "简体中文",
            Locale::EnUs => "English",
        }
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_code())
    }
}

/// Normalizes any raw locale string (e.g. `"en"`, `"en_GB"`, `"zh-Hans"`) to a supported `Locale`.
/// Defaults to `Locale::ZhCn` for empty or unrecognized inputs.
pub fn normalize_locale(raw: &str) -> Locale {
    let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
    if normalized.is_empty() {
        return Locale::ZhCn;
    }
    if normalized == "en" || normalized.starts_with("en-") || normalized == "english" {
        Locale::EnUs
    } else {
        Locale::ZhCn
    }
}

/// Dynamic language directive injected into Master system rules / live workspace prompt prefix
/// so the Master Orchestrator always responds and generates `<next_actions>` in the active UI locale.
pub fn master_language_instruction(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => {
            "## 输出语言要求（zh-CN）\n\
             - 始终使用简洁、自然的简体中文回复用户（技术标识符、路径、命令与代码除外）。\n\
             - 结尾附带的 `<next_actions>[...]</next_actions>` 中每个动作的 `label`（4~12字）和 `prompt` 必须使用自然简体中文（用任务/小队标题指代目标，严禁暴露原始 UUID）。\n\
             - 汇总子 Agent 自动回调事件、状态巡检与配置说明时，统一使用简体中文输出。"
        }
        Locale::EnUs => {
            "## Output Language Requirement (en-US)\n\
             - Always reply concisely in natural English, even if earlier system rules or tool outputs contain Chinese.\n\
             - Every action's `label` (2–5 words) and `prompt` inside trailing `<next_actions>[...]</next_actions>` MUST be written in English.\n\
             - Summarize background worker callbacks, status reports, and configuration explanations in English."
        }
    }
}

/// Returns the localized human-readable label for a task status string.
pub fn status_label(status: &str, locale: Locale) -> &'static str {
    if let Some(parsed) = TaskStatus::parse(status) {
        return match (parsed, locale) {
            (TaskStatus::Queued, Locale::ZhCn) => "排队中",
            (TaskStatus::Queued, Locale::EnUs) => "Queued",
            (TaskStatus::Standby, Locale::ZhCn) => "待命中",
            (TaskStatus::Standby, Locale::EnUs) => "Standby",
            (TaskStatus::Running, Locale::ZhCn) => "运行中",
            (TaskStatus::Running, Locale::EnUs) => "Running",
            (TaskStatus::WaitingInput, Locale::ZhCn) => "待处理",
            (TaskStatus::WaitingInput, Locale::EnUs) => "Needs Attention",
            (TaskStatus::Done, Locale::ZhCn) => "已完成",
            (TaskStatus::Done, Locale::EnUs) => "Done",
            (TaskStatus::Error, Locale::ZhCn) => "报错",
            (TaskStatus::Error, Locale::EnUs) => "Error",
            (TaskStatus::Stopped, Locale::ZhCn) => "已停止",
            (TaskStatus::Stopped, Locale::EnUs) => "Stopped",
            (TaskStatus::Archived, Locale::ZhCn) => "已归档",
            (TaskStatus::Archived, Locale::EnUs) => "Archived",
        };
    }
    match (status.trim().to_ascii_lowercase().as_str(), locale) {
        ("stalled", Locale::ZhCn) => "疑似卡住",
        ("stalled", Locale::EnUs) => "Stalled",
        (_, Locale::ZhCn) => "未知状态",
        (_, Locale::EnUs) => "Unknown",
    }
}

/// Localized desktop notification title & body pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationText {
    pub title: String,
    pub body: String,
}

/// Builds a localized desktop notification for background task events.
pub fn notification_text(
    kind: &str,
    project: &str,
    title: &str,
    locale: Locale,
) -> NotificationText {
    notification_text_with_detail(kind, project, title, None, locale)
}

/// Builds a localized desktop notification with an optional detail suffix (e.g. diff stats, error message, or stall duration).
pub fn notification_text_with_detail(
    kind: &str,
    project: &str,
    title: &str,
    detail: Option<&str>,
    locale: Locale,
) -> NotificationText {
    let clean_detail = detail.map(str::trim).filter(|s| !s.is_empty());

    let notif_title = if let Some(parsed) = TaskStatus::parse(kind) {
        match (parsed, locale) {
            (TaskStatus::Done, Locale::ZhCn) => format!("✓ [{}] 任务已完成", project),
            (TaskStatus::Done, Locale::EnUs) => format!("✓ [{}] Task Completed", project),
            (TaskStatus::WaitingInput, Locale::ZhCn) => format!("⚠ [{}] 需要你确认", project),
            (TaskStatus::WaitingInput, Locale::EnUs) => {
                format!("⚠ [{}] Needs Your Attention", project)
            }
            (TaskStatus::Error, Locale::ZhCn) => format!("✕ [{}] 任务出错", project),
            (TaskStatus::Error, Locale::EnUs) => format!("✕ [{}] Task Failed", project),
            (TaskStatus::Stopped, Locale::ZhCn) => format!("■ [{}] 任务已停止", project),
            (TaskStatus::Stopped, Locale::EnUs) => format!("■ [{}] Task Stopped", project),
            (_, Locale::ZhCn) => format!("• [{}] 任务状态更新", project),
            (_, Locale::EnUs) => format!("• [{}] Task Update", project),
        }
    } else {
        match (kind.trim().to_ascii_lowercase().as_str(), locale) {
            ("stalled", Locale::ZhCn) => format!("⏱ [{}] 任务疑似卡住", project),
            ("stalled", Locale::EnUs) => format!("⏱ [{}] Task Appears Stalled", project),
            ("pr_merged", Locale::ZhCn) => format!("✓ [{}] PR 已合入并自动清理 Worktree", project),
            ("pr_merged", Locale::EnUs) => {
                format!("✓ [{}] PR Merged & Worktree Cleaned", project)
            }
            (_, Locale::ZhCn) => format!("• [{}] 任务状态更新", project),
            (_, Locale::EnUs) => format!("• [{}] Task Update", project),
        }
    };

    let notif_body = match (clean_detail, locale) {
        (Some(d), Locale::ZhCn) => format!("「{}」：{}", title, d),
        (Some(d), Locale::EnUs) => format!("\"{}\": {}", title, d),
        (None, Locale::ZhCn) => format!("「{}」", title),
        (None, Locale::EnUs) => format!("\"{}\"", title),
    };

    NotificationText {
        title: notif_title,
        body: notif_body,
    }
}

/// Localized friendly label for Master MCP tool calls shown in the live trace strip.
pub fn master_tool_title(raw: &str, locale: Locale) -> String {
    let lower = raw.to_ascii_lowercase();
    let known = if lower.contains("dispatch_task") {
        Some(("派发子 Agent 任务", "Dispatch worker task"))
    } else if lower.contains("get_task_detail") {
        Some(("读取任务执行详情", "Read task details"))
    } else if lower.contains("get_task_diff") {
        Some(("检查代码变更", "Inspect code changes"))
    } else if lower.contains("send_to_task") {
        Some(("向子 Agent 发送指令", "Send instruction to worker"))
    } else if lower.contains("merge_task_worktree") {
        Some(("合并 Worktree 分支", "Merge worktree branch"))
    } else if lower.contains("cleanup_merged_tasks") {
        Some(("清理已合入的 Worktree 与任务", "Clean up merged worktrees & tasks"))
    } else if lower.contains("cleanup_task_worktree") {
        Some(("清理 Worktree", "Clean up worktree"))
    } else if lower.contains("stop_task") {
        Some(("停止子 Agent 任务", "Stop worker task"))
    } else if lower.contains("delete_task") {
        Some(("删除任务记录", "Delete task record"))
    } else if lower.contains("archive_completed_tasks") {
        Some(("批量归档已完成任务", "Archive completed tasks"))
    } else if lower.contains("unarchive_task") {
        Some(("取消归档任务", "Unarchive task"))
    } else if lower.contains("archive_task") {
        Some(("归档任务", "Archive task"))
    } else if lower.contains("list_tasks") {
        Some(("读取任务列表", "List tasks"))
    } else if lower.contains("scan_local_repos") {
        Some(("扫描本地代码仓库", "Scan local repositories"))
    } else if lower.contains("list_projects") {
        Some(("读取项目列表", "List projects"))
    } else if lower.contains("register_project") {
        Some(("接入本地项目", "Connect local project"))
    } else if lower.contains("update_project") {
        Some(("更新项目配置", "Update project"))
    } else if lower.contains("delete_project") {
        Some(("移除项目", "Remove project"))
    } else if lower.contains("get_settings") {
        Some(("读取全局配置与健康状态", "Read settings & health"))
    } else if lower.contains("update_settings") {
        Some(("更新全局偏好配置", "Update settings"))
    } else if lower.contains("list_available_models") {
        Some(("获取可用模型列表", "List available models"))
    } else if lower.contains("set_default_worker_mode") {
        Some(("更新默认权限模式", "Update default worker mode"))
    } else if lower.contains("recall_past_sessions") {
        Some(("回忆历史归档会话", "Recall archived sessions"))
    } else if lower.contains("restore_past_session") {
        Some(("恢复历史归档会话", "Restore archived session"))
    } else if lower.contains("list_backlog_items") {
        Some(("读取项目待办账本", "List project backlog"))
    } else if lower.contains("create_backlog_item") {
        Some(("写入已拍板待办项", "Add committed backlog item"))
    } else if lower.contains("update_backlog_item") {
        Some(("更新待办项状态", "Update backlog item"))
    } else if lower.contains("delete_backlog_item") {
        Some(("删除待办项", "Delete backlog item"))
    } else if lower.contains("attach_continuation_goal") {
        Some(("动态补挂续推目标", "Attach continuation goal"))
    } else if lower.contains("clear_continuation_goal") {
        Some(("取消待衔接续推目标", "Clear continuation goal"))
    } else if lower.contains("open_in_ide") {
        Some(("在 IDE 中打开目录", "Open in IDE"))
    } else if lower.contains("open_in_terminal") {
        Some(("在终端中打开目录", "Open in Terminal"))
    } else {
        None
    };

    if let Some((zh, en)) = known {
        return match locale {
            Locale::ZhCn => zh.to_string(),
            Locale::EnUs => en.to_string(),
        };
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        match locale {
            Locale::ZhCn => "执行调度工具".to_string(),
            Locale::EnUs => "Run orchestration tool".to_string(),
        }
    } else {
        trimmed.chars().take(48).collect()
    }
}

/// Localized busy status banner while Master is executing a tool.
pub fn master_busy_text(tool_title: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("总控正在{}...", tool_title),
        Locale::EnUs => format!("Master: {}...", tool_title),
    }
}
