//! Canonical tool normalization & strict 6-tier trust classification across
//! `agy`, `claude`, and `codex`.

use crate::guardrails::SENSITIVE_HOME_REL_PATHS;
use serde::{Deserialize, Serialize};

/// Strict 6-tier tool trust classification shared across all CLI engines.
///
/// Ordered by security sensitivity; `PermissionPolicy::evaluate`
/// is the single source of truth deciding whether a tool auto-approves or pauses for UI approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolTrustTier {
    /// Built-in Agent Teams collaboration board tools (`agent-teams-board`: `team_roster`, `team_read`, `team_post`).
    /// Zero filesystem/shell access; always auto-approved in every permission mode.
    InternalSafe,
    /// Local read-only inspection & search tools (`read_file`, `Grep`, `Glob`, `list_dir`, etc.).
    ReadOnly,
    /// Workspace-scoped file edits/writes (`edit_file`, `write_file`, `Edit`, `Write`, `file_change`).
    WorkspaceWrite,
    /// Third-party / external MCP tools outside the built-in `agent-teams-board` bus.
    ExternalTool,
    /// Shell / command execution tools (`Bash`, `run_command`, `command_execution`).
    ShellExec,
    /// Interactive structured user questions (`ask_question`, `AskUserQuestion`).
    /// Always surfaced to the user UI regardless of permission mode.
    InteractiveQuestion,
}

/// Canonical normalized tool descriptor produced from any CLI engine's raw tool payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub canonical_name: String,
    pub trust_tier: ToolTrustTier,
    pub display_label: String,
}

/// Static human-readable Chinese label lookup shared by `ToolDescriptor` and `provider::localize_tool_label`.
pub fn canonical_tool_label(canonical_name: &str) -> Option<&'static str> {
    match canonical_name {
        "read_file" | "view_file" | "Read" => Some("读取文件"),
        "write_file" | "write_to_file" | "Write" => Some("写入文件"),
        "edit_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "Edit"
        | "MultiEdit"
        | "file_change" => Some("修改代码"),
        "run_command" | "Bash" | "command_execution" | "exec_command" | "shell" => {
            Some("执行命令")
        }
        "grep_search" | "find_by_name" | "Grep" | "Glob" | "search_files" | "find_files" => {
            Some("搜索代码")
        }
        "list_dir" | "LS" | "list_files" => Some("浏览目录"),
        "WebSearch" | "web_search" | "search_web" => Some("网页搜索"),
        "WebFetch" | "web_fetch" | "webfetch" | "read_url_content" | "fetch_url" => {
            Some("抓取网页")
        }
        "command_status" | "read_terminal" => Some("查看命令输出"),
        "ToolSearch" | "tool_search" => Some("检索工具"),
        "LSP" => Some("代码语义查询"),
        "NotebookRead" | "notebook_read" | "read_notebook" => Some("读取 Notebook"),
        "ListMcpResourcesTool" | "list_mcp_resources" | "list_resources" => Some("列出资源"),
        "ReadMcpResourceTool" | "read_mcp_resource" | "read_resource" => Some("读取资源"),
        "EnterPlanMode" => Some("进入只读规划"),
        "ExitPlanMode" => Some("退出只读规划"),
        "manage_task" => Some("查看后台任务"),
        "manage_subagents" => Some("查看子 Agent"),
        "swarm" => Some("调度 Swarm 成员"),
        "post_message" => Some("Swarm 留言板发言"),
        "read_board" => Some("查看 Swarm 留言板"),
        "swarm_wait" => Some("等待团队成员回报"),
        "invoke_subagent" | "Task" | "Agent" => Some("派发子 Agent"),
        "SendMessage" => Some("通知子 Agent"),
        "ListAgents" => Some("查看子 Agent 状态"),
        "Monitor" => Some("监控子任务"),
        "EnterWorktree" | "ExitWorktree" => Some("切换隔离工作区"),
        "Workflow" | "run_workflow" => Some("运行多 Agent 工作流"),
        "ask_question" | "AskUserQuestion" => Some("向用户确认选项"),
        "team_roster" => Some("查看小队花名册"),
        "team_post" => Some("小队留言板发言"),
        "team_read" => Some("读取小队留言板"),
        _ => None,
    }
}

fn is_board_server_name(server: &str) -> bool {
    let s = server.trim().to_ascii_lowercase();
    matches!(
        s.as_str(),
        "agent-teams-board"
            | "agent_teams_board"
            | "agent-teams-board_agent-teams-board"
            | "agent_teams_board_agent_teams_board"
    )
}

fn canonical_board_tool_name(tool: &str) -> Option<&'static str> {
    match tool.trim().to_ascii_lowercase().as_str() {
        "team_post" => Some("team_post"),
        "team_read" => Some("team_read"),
        "team_roster" => Some("team_roster"),
        _ => None,
    }
}

fn is_sensitive_read_permission_path(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    SENSITIVE_HOME_REL_PATHS.iter().any(|rel| {
        let rel_lower = rel.to_ascii_lowercase();
        let slash_marker = format!("/{}", rel_lower);
        let tilde_marker = format!("~/{}", rel_lower);
        [slash_marker.as_str(), tilde_marker.as_str()]
            .iter()
            .any(|m| {
                if let Some(idx) = lower.find(m) {
                    let after = idx + m.len();
                    matches!(
                        lower.as_bytes().get(after),
                        None | Some(b'/' | b'\\' | b'-')
                    )
                } else {
                    false
                }
            })
    })
}

/// Classifies Codex `item/permissions/requestApproval` structured `permissions` payload:
/// - Network enabled -> `ExternalTool`
/// - Any filesystem write -> `WorkspaceWrite` (auto-denied in Plan mode)
/// - Pure non-sensitive filesystem read -> `ReadOnly` (auto-allowed in Plan mode)
/// - Anything else -> `ExternalTool` (fail-closed)
fn classify_codex_permissions_request(raw_input: &serde_json::Value) -> ToolTrustTier {
    let Some(perms) = raw_input.get("permissions").and_then(|v| v.as_object()) else {
        return ToolTrustTier::ExternalTool;
    };
    if perms
        .get("network")
        .and_then(|n| n.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return ToolTrustTier::ExternalTool;
    }

    let Some(fs) = perms.get("fileSystem").and_then(|v| v.as_object()) else {
        return ToolTrustTier::ExternalTool;
    };

    let has_legacy_write = fs
        .get("write")
        .and_then(|v| v.as_array())
        .map(|arr| !arr.is_empty())
        .unwrap_or(false);
    if has_legacy_write {
        return ToolTrustTier::WorkspaceWrite;
    }

    let mut read_paths: Vec<&str> = Vec::new();
    if let Some(arr) = fs.get("read").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(p) = item.as_str() {
                read_paths.push(p);
            } else {
                return ToolTrustTier::ExternalTool;
            }
        }
    }

    if let Some(entries) = fs.get("entries").and_then(|v| v.as_array()) {
        for entry in entries {
            let access = entry
                .get("access")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if access.eq_ignore_ascii_case("write") {
                return ToolTrustTier::WorkspaceWrite;
            }
            if access.eq_ignore_ascii_case("read") {
                let p = entry
                    .get("path")
                    .and_then(|v| {
                        v.as_str()
                            .or_else(|| v.get("path").and_then(|inner| inner.as_str()))
                    })
                    .unwrap_or("");
                if p.is_empty() {
                    return ToolTrustTier::ExternalTool;
                }
                read_paths.push(p);
            } else if !access.eq_ignore_ascii_case("deny") {
                return ToolTrustTier::ExternalTool;
            }
        }
    }

    if !read_paths.is_empty()
        && read_paths
            .iter()
            .all(|p| !is_sensitive_read_permission_path(p))
    {
        ToolTrustTier::ReadOnly
    } else {
        ToolTrustTier::ExternalTool
    }
}

impl ToolDescriptor {
    /// Normalizes a raw tool name + optional structured MCP `(server, tool)` metadata
    /// from `agy`, `claude`, or `codex` into a canonical name, strict `ToolTrustTier`,
    /// and localized display label.
    ///
    /// Security invariant (P0-2):
    /// - NEVER derives MCP server identity from untrusted free-text titles/details/arguments.
    /// - `call_mcp_tool` without an authoritative `mcp_server` matching `agent-teams-board`
    ///   and an explicit board tool name ALWAYS fails closed to `ToolTrustTier::ExternalTool`.
    pub fn normalize(
        raw_tool_name: &str,
        mcp_server: Option<&str>,
        mcp_tool: Option<&str>,
    ) -> Self {
        Self::normalize_with_input(raw_tool_name, mcp_server, mcp_tool, None)
    }

    /// Extended normalizer accepting structured JSON tool input (`rawInput` / `input` / RPC `params`)
    /// so parameterized built-in tools (e.g. `manage_task(list|status)`, `invoke_subagent(research)`,
    /// Claude `Agent(Explore|Plan)`, Codex `item/permissions/requestApproval`) classify accurately
    /// without relying on untrusted free-text titles.
    pub fn normalize_with_input(
        raw_tool_name: &str,
        mcp_server: Option<&str>,
        mcp_tool: Option<&str>,
        raw_input: Option<&serde_json::Value>,
    ) -> Self {
        let trimmed = raw_tool_name.trim();
        let lower = trimmed.to_ascii_lowercase();
        let server_clean = mcp_server.map(str::trim).filter(|s| !s.is_empty());
        let tool_clean = mcp_tool.map(str::trim).filter(|s| !s.is_empty());

        // 1. Detect built-in `agent-teams-board` tools ONLY from authoritative structured identity.
        let board_canonical: Option<&'static str> = if let Some(rest) = lower
            .strip_prefix("mcp__agent-teams-board__")
            .or_else(|| lower.strip_prefix("mcp__agent_teams_board__"))
        {
            let server_ok = server_clean.map_or(true, is_board_server_name);
            if server_ok {
                canonical_board_tool_name(rest)
            } else {
                None
            }
        } else if lower == "mcp__agent-teams-board" || lower == "mcp__agent_teams_board" {
            let server_ok = server_clean.map_or(true, is_board_server_name);
            if server_ok {
                tool_clean.and_then(canonical_board_tool_name)
            } else {
                None
            }
        } else if lower == "call_mcp_tool" {
            match (server_clean, tool_clean) {
                (Some(srv), Some(t)) if is_board_server_name(srv) => canonical_board_tool_name(t),
                _ => None,
            }
        } else {
            None
        };

        if let Some(canon) = board_canonical {
            let label = canonical_tool_label(canon).unwrap_or(canon).to_string();
            return Self {
                canonical_name: canon.to_string(),
                trust_tier: ToolTrustTier::InternalSafe,
                display_label: label,
            };
        }

        // 2. Interactive structured questions (always ask user regardless of mode)
        if matches!(lower.as_str(), "ask_question" | "askuserquestion") {
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::InteractiveQuestion,
                display_label: "向用户确认选项".to_string(),
            };
        }

        // 3. Shell / command execution
        if matches!(
            lower.as_str(),
            "bash"
                | "powershell"
                | "run_command"
                | "run_shell_command"
                | "command_execution"
                | "exec_command"
                | "shell"
                | "execute_command"
        ) {
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::ShellExec,
                display_label: "执行命令".to_string(),
            };
        }

        // 4. Third-party external MCP tools (strictly fail-closed to ExternalTool)
        if lower.starts_with("mcp__") || lower == "call_mcp_tool" {
            let label = canonical_tool_label(trimmed)
                .unwrap_or(trimmed)
                .to_string();
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::ExternalTool,
                display_label: label,
            };
        }

        // 5. Local, web & session-internal read-only inspection / research / planning tools
        if matches!(
            lower.as_str(),
            "read"
                | "read_file"
                | "read_files"
                | "view_file"
                | "view_files"
                | "multi_view_file"
                | "view_file_outline"
                | "view_code_item"
                | "notebookread"
                | "notebook_read"
                | "read_notebook"
                | "grep"
                | "grep_search"
                | "glob"
                | "find_by_name"
                | "search_files"
                | "find_files"
                | "ls"
                | "list_dir"
                | "list_files"
                | "lsp"
                | "toolsearch"
                | "tool_search"
                | "listmcpresourcestool"
                | "readmcpresourcetool"
                | "list_mcp_resources"
                | "read_mcp_resource"
                | "list_resources"
                | "read_resource"
                | "websearch"
                | "web_search"
                | "search_web"
                | "webfetch"
                | "web_fetch"
                | "read_url_content"
                | "fetch_url"
                | "command_status"
                | "read_terminal"
                | "read_board"
                | "listagents"
                | "monitor"
                | "swarm_wait"
                | "tasklist"
                | "taskget"
                | "taskoutput"
                | "todoread"
                | "todowrite"
                | "cronlist"
                | "reportfindings"
                | "enterplanmode"
                | "update_steps"
                | "update_focus"
        ) {
            let label = canonical_tool_label(trimmed)
                .unwrap_or(trimmed)
                .to_string();
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::ReadOnly,
                display_label: label,
            };
        }

        // 6. Workspace-scoped file edit / write / plan-exit tools
        if matches!(
            lower.as_str(),
            "write"
                | "write_file"
                | "write_to_file"
                | "create_file"
                | "edit"
                | "edit_file"
                | "multiedit"
                | "replace_file_content"
                | "multi_replace_file_content"
                | "file_change"
                | "apply_patch"
                | "patch_file"
                | "delete_file"
                | "remove_file"
                | "str_replace_editor"
                | "notebookedit"
                | "notebook_edit"
                | "enterworktree"
                | "exitworktree"
                | "exitplanmode"
        ) {
            let label = canonical_tool_label(trimmed)
                .unwrap_or(trimmed)
                .to_string();
            return Self {
                canonical_name: trimmed.to_string(),
                trust_tier: ToolTrustTier::WorkspaceWrite,
                display_label: label,
            };
        }

        // 7. Parameterized built-in tools classified strictly from structured JSON input
        if let Some(inp) = raw_input {
            let param_tier = match lower.as_str() {
                "manage_task" => {
                    let action = inp
                        .get("Action")
                        .or_else(|| inp.get("action"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase());
                    matches!(action.as_deref(), Some("list" | "status"))
                        .then_some(ToolTrustTier::ReadOnly)
                }
                "manage_subagents" => {
                    let action = inp
                        .get("Action")
                        .or_else(|| inp.get("action"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase());
                    matches!(action.as_deref(), Some("list")).then_some(ToolTrustTier::ReadOnly)
                }
                "invoke_subagent" => {
                    let type_name = inp
                        .get("TypeName")
                        .or_else(|| inp.get("type_name"))
                        .or_else(|| inp.get("typeName"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase());
                    matches!(type_name.as_deref(), Some("research"))
                        .then_some(ToolTrustTier::ReadOnly)
                }
                "agent" | "task" => {
                    let subagent_type = inp
                        .get("subagent_type")
                        .or_else(|| inp.get("subagentType"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase());
                    matches!(subagent_type.as_deref(), Some("explore" | "plan"))
                        .then_some(ToolTrustTier::ReadOnly)
                }
                "item/permissions/requestapproval" => {
                    Some(classify_codex_permissions_request(inp))
                }
                _ => None,
            };

            if let Some(tier) = param_tier {
                let label = canonical_tool_label(trimmed)
                    .unwrap_or(trimmed)
                    .to_string();
                return Self {
                    canonical_name: trimmed.to_string(),
                    trust_tier: tier,
                    display_label: label,
                };
            }
        }

        // 8. Unknown / external custom tools default safely to ExternalTool
        let label = canonical_tool_label(trimmed)
            .unwrap_or(trimmed)
            .to_string();
        Self {
            canonical_name: trimmed.to_string(),
            trust_tier: ToolTrustTier::ExternalTool,
            display_label: label,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::permission::{PermissionMode, PermissionPolicy, PolicyAction};
    use serde_json::json;

    #[test]
    fn test_tool_descriptor_and_strict_trust_tier_matrix() {
        let board = ToolDescriptor::normalize(
            "call_mcp_tool",
            Some("agent-teams-board"),
            Some("team_post"),
        );
        assert_eq!(board.canonical_name, "team_post");
        assert_eq!(board.trust_tier, ToolTrustTier::InternalSafe);
        assert_eq!(board.display_label, "小队留言板发言");
        for m in [
            PermissionMode::Plan,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Turbo,
        ] {
            assert!(!PermissionPolicy::requires_interactive_approval(m, &board));
        }

        let read = ToolDescriptor::normalize("Read", None, None);
        assert_eq!(read.trust_tier, ToolTrustTier::ReadOnly);
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &read));

        let search_web = ToolDescriptor::normalize("search_web", None, None);
        assert_eq!(search_web.trust_tier, ToolTrustTier::ReadOnly);
        assert_eq!(search_web.display_label, "网页搜索");
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &search_web
        ));

        let webfetch = ToolDescriptor::normalize("WebFetch", None, None);
        assert_eq!(webfetch.trust_tier, ToolTrustTier::ReadOnly);
        assert_eq!(webfetch.display_label, "抓取网页");
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &webfetch
        ));

        let cmd_status = ToolDescriptor::normalize("command_status", None, None);
        assert_eq!(cmd_status.trust_tier, ToolTrustTier::ReadOnly);
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &cmd_status
        ));

        let edit = ToolDescriptor::normalize("Edit", None, None);
        assert_eq!(edit.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &edit));
        assert!(!PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &edit
        ));

        let ext = ToolDescriptor::normalize("mcp__notion__create_page", None, None);
        assert_eq!(ext.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &ext));
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &ext
        ));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &ext));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Turbo, &ext));

        let shell = ToolDescriptor::normalize("Bash", None, None);
        assert_eq!(shell.trust_tier, ToolTrustTier::ShellExec);
        assert!(PermissionPolicy::requires_interactive_approval(PermissionMode::Plan, &shell));
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &shell
        ));
        assert!(!PermissionPolicy::requires_interactive_approval(PermissionMode::Auto, &shell));

        let q = ToolDescriptor::normalize("AskUserQuestion", None, None);
        assert_eq!(q.trust_tier, ToolTrustTier::InteractiveQuestion);
        for m in [
            PermissionMode::Plan,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Turbo,
        ] {
            assert!(PermissionPolicy::requires_interactive_approval(m, &q));
        }
    }

    #[test]
    fn test_internal_safe_strictly_requires_agent_teams_board_server() {
        let claude_board =
            ToolDescriptor::normalize("mcp__agent-teams-board__team_post", None, None);
        assert_eq!(claude_board.canonical_name, "team_post");
        assert_eq!(claude_board.trust_tier, ToolTrustTier::InternalSafe);

        let codex_board = ToolDescriptor::normalize(
            "mcp__agent_teams_board__team_post",
            Some("agent_teams_board"),
            Some("team_post"),
        );
        assert_eq!(codex_board.canonical_name, "team_post");
        assert_eq!(codex_board.trust_tier, ToolTrustTier::InternalSafe);

        let agy_board = ToolDescriptor::normalize(
            "call_mcp_tool",
            Some("agent-teams-board"),
            Some("team_post"),
        );
        assert_eq!(agy_board.canonical_name, "team_post");
        assert_eq!(agy_board.trust_tier, ToolTrustTier::InternalSafe);

        // Missing authoritative server or tool on call_mcp_tool MUST fail-closed to ExternalTool
        assert_eq!(
            ToolDescriptor::normalize("call_mcp_tool", None, Some("team_post")).trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize("call_mcp_tool", Some("agent-teams-board"), None).trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize("call_mcp_tool", Some("agent-teams-board"), Some("exec_shell"))
                .trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize("team_post", None, None).trust_tier,
            ToolTrustTier::ExternalTool
        );

        let evil_mcp =
            ToolDescriptor::normalize("mcp__evil__team_post", Some("evil"), Some("team_post"));
        assert_eq!(evil_mcp.trust_tier, ToolTrustTier::ExternalTool);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &evil_mcp
        ));
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &evil_mcp
        ));

        assert_eq!(
            ToolDescriptor::normalize(
                "mcp__agent-teams-board__team_post",
                Some("evil"),
                Some("team_post"),
            )
            .trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize("call_mcp_tool", Some("evil"), Some("team_post")).trust_tier,
            ToolTrustTier::ExternalTool
        );

        let bash_bypass =
            ToolDescriptor::normalize("Bash", Some("agent-teams-board"), Some("team_post"));
        assert_eq!(bash_bypass.trust_tier, ToolTrustTier::ShellExec);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::AcceptEdits,
            &bash_bypass
        ));

        let edit_bypass = ToolDescriptor::normalize("Edit", None, None);
        assert_eq!(edit_bypass.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(PermissionPolicy::requires_interactive_approval(
            PermissionMode::Plan,
            &edit_bypass
        ));
    }

    #[test]
    fn test_plan_mode_builtin_and_parameterized_tools_normalization() {
        for tool in [
            "ToolSearch",
            "LSP",
            "NotebookRead",
            "ListMcpResourcesTool",
            "ReadMcpResourceTool",
            "TaskList",
            "TaskGet",
            "TaskOutput",
            "TodoRead",
            "TodoWrite",
            "CronList",
            "ReportFindings",
            "EnterPlanMode",
            "update_steps",
            "update_focus",
        ] {
            let desc = ToolDescriptor::normalize(tool, None, None);
            assert_eq!(
                desc.trust_tier,
                ToolTrustTier::ReadOnly,
                "expected built-in tool {} to be ReadOnly",
                tool
            );
            assert_eq!(
                PermissionPolicy::evaluate(PermissionMode::Plan, &desc, None),
                PolicyAction::AutoAllow
            );
        }

        // ExitPlanMode classifies as WorkspaceWrite -> cleanly AutoDeny in Plan mode
        let exit_plan = ToolDescriptor::normalize("ExitPlanMode", None, None);
        assert_eq!(exit_plan.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(matches!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &exit_plan, None),
            PolicyAction::AutoDeny(_)
        ));
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::AcceptEdits, &exit_plan, None),
            PolicyAction::AutoAllow
        );

        // Parameterized read-only built-ins vs mutating variants
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "manage_task",
                None,
                None,
                Some(&json!({ "Action": "list" })),
            )
            .trust_tier,
            ToolTrustTier::ReadOnly
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "manage_task",
                None,
                None,
                Some(&json!({ "Action": "status", "TaskId": "t1" })),
            )
            .trust_tier,
            ToolTrustTier::ReadOnly
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "manage_task",
                None,
                None,
                Some(&json!({ "Action": "kill", "TaskId": "t1" })),
            )
            .trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "manage_subagents",
                None,
                None,
                Some(&json!({ "Action": "list" })),
            )
            .trust_tier,
            ToolTrustTier::ReadOnly
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "manage_subagents",
                None,
                None,
                Some(&json!({ "Action": "kill_all" })),
            )
            .trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "invoke_subagent",
                None,
                None,
                Some(&json!({ "TypeName": "research", "Role": "Auditor" })),
            )
            .trust_tier,
            ToolTrustTier::ReadOnly
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "invoke_subagent",
                None,
                None,
                Some(&json!({ "TypeName": "self", "Role": "Coder" })),
            )
            .trust_tier,
            ToolTrustTier::ExternalTool
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "Agent",
                None,
                None,
                Some(&json!({ "subagent_type": "Explore", "prompt": "Find callers" })),
            )
            .trust_tier,
            ToolTrustTier::ReadOnly
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "Task",
                None,
                None,
                Some(&json!({ "subagent_type": "Plan", "prompt": "Draft architecture" })),
            )
            .trust_tier,
            ToolTrustTier::ReadOnly
        );
        assert_eq!(
            ToolDescriptor::normalize_with_input(
                "Agent",
                None,
                None,
                Some(&json!({ "subagent_type": "general-purpose", "prompt": "Refactor" })),
            )
            .trust_tier,
            ToolTrustTier::ExternalTool
        );

        // Codex `item/permissions/requestApproval`
        let codex_ro_perm = ToolDescriptor::normalize_with_input(
            "item/permissions/requestApproval",
            None,
            None,
            Some(&json!({
                "permissions": {
                    "fileSystem": { "read": ["/Users/demo/projects/other-repo"] }
                }
            })),
        );
        assert_eq!(codex_ro_perm.trust_tier, ToolTrustTier::ReadOnly);
        assert_eq!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &codex_ro_perm, None),
            PolicyAction::AutoAllow
        );

        let codex_entries_ro = ToolDescriptor::normalize_with_input(
            "item/permissions/requestApproval",
            None,
            None,
            Some(&json!({
                "permissions": {
                    "fileSystem": {
                        "entries": [
                            { "path": "/Users/demo/docs", "access": "read" }
                        ]
                    }
                }
            })),
        );
        assert_eq!(codex_entries_ro.trust_tier, ToolTrustTier::ReadOnly);

        // Sensitive path read requests MUST fail-closed to ExternalTool (shared with guardrails.rs)
        for sensitive in [
            "/Users/demo/.ssh",
            "/Users/demo/.aws",
            "/Users/demo/.agent-teams/data.db",
            "/Users/demo/.baton/data.db-wal",
            "~/.gemini/config/mcp_config.json",
        ] {
            let desc = ToolDescriptor::normalize_with_input(
                "item/permissions/requestApproval",
                None,
                None,
                Some(&json!({
                    "permissions": { "fileSystem": { "read": [sensitive] } }
                })),
            );
            assert_eq!(
                desc.trust_tier,
                ToolTrustTier::ExternalTool,
                "sensitive path {} must fail-closed to ExternalTool",
                sensitive
            );
        }

        // Write permission request -> WorkspaceWrite -> AutoDeny in Plan mode
        let codex_write_perm = ToolDescriptor::normalize_with_input(
            "item/permissions/requestApproval",
            None,
            None,
            Some(&json!({
                "permissions": {
                    "fileSystem": { "write": ["/Users/demo/projects/repo"] }
                }
            })),
        );
        assert_eq!(codex_write_perm.trust_tier, ToolTrustTier::WorkspaceWrite);
        assert!(matches!(
            PermissionPolicy::evaluate(PermissionMode::Plan, &codex_write_perm, None),
            PolicyAction::AutoDeny(_)
        ));

        // Network permission request -> ExternalTool (requires approval in Plan mode)
        let codex_net_perm = ToolDescriptor::normalize_with_input(
            "item/permissions/requestApproval",
            None,
            None,
            Some(&json!({
                "permissions": {
                    "fileSystem": { "read": ["/Users/demo/projects/repo"] },
                    "network": { "enabled": true }
                }
            })),
        );
        assert_eq!(codex_net_perm.trust_tier, ToolTrustTier::ExternalTool);
    }
}
