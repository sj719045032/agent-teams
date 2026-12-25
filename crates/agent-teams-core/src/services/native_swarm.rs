//! Unified read-only inspector for CLI-native multi-agent / Swarm executions.
//!
//! Normalizes native orchestration state across all 3 engines into a single
//! domain model (`NativeMultiAgentSnapshot`) so UI components stay 100% engine-agnostic:
//! - `agy /swarm`: reads live `members.json` + `board.jsonl` from `~/.gemini/antigravity-cli/brain/<conv_id>/.system_generated/swarm/`
//! - `codex multi_agent_v2`: aggregates `[subagent:...]` / `[tool:collab/...]` lifecycle steps
//! - `claude` native subagents: aggregates `[tool:Agent ...]` / `[tool:Task ...]` subagent delegations

use crate::models::{Task, TaskEvent};
use crate::orchestrator::Orchestrator;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeSubAgentInfo {
    pub name: String,
    /// `"coordinator" | "worker" | "subagent"`
    pub role: String,
    pub model: String,
    /// `"running" | "waiting" | "completed" | "stopped"`
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeBoardMessage {
    pub seq: i64,
    pub agent: String,
    pub text: String,
    pub time: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeMultiAgentSnapshot {
    /// `"agy_swarm" | "codex_multi_agent" | "claude_subagents"`
    pub engine: String,
    pub title: String,
    pub agents: Vec<NativeSubAgentInfo>,
    pub board_messages: Vec<NativeBoardMessage>,
}

fn is_terminal_task_status(status: &str) -> bool {
    matches!(status, "done" | "error" | "stopped" | "archived")
}

/// Locates an `agy` native Swarm directory for the given conversation ID.
fn find_agy_swarm_dir(conversation_id: &str) -> Option<PathBuf> {
    let trimmed = conversation_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return None;
    }
    let home = dirs::home_dir()?;
    let candidates = [
        home.join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join(trimmed)
            .join(".system_generated")
            .join("swarm"),
        home.join(".gemini")
            .join("antigravity")
            .join("brain")
            .join(trimmed)
            .join(".system_generated")
            .join("swarm"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

/// Parses an `agy` native Swarm directory (`members.json` + `board.jsonl`) into
/// the unified `NativeMultiAgentSnapshot`.
pub(crate) fn parse_agy_swarm_dir(
    swarm_dir: &Path,
    task_status: &str,
    fallback_title: &str,
) -> Option<NativeMultiAgentSnapshot> {
    let members_path = swarm_dir.join("members.json");
    let board_path = swarm_dir.join("board.jsonl");
    if !members_path.exists() && !board_path.exists() {
        return None;
    }

    let mut title = fallback_title.to_string();
    let mut agents: Vec<NativeSubAgentInfo> = Vec::new();
    let task_terminal = is_terminal_task_status(task_status);

    if let Ok(raw) = std::fs::read_to_string(&members_path) {
        if let Ok(json) = serde_json::from_str::<Value>(&raw) {
            if let Some(t) = json
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                title = t.to_string();
            }
            if let Some(map) = json.get("members").and_then(|v| v.as_object()) {
                for (name, info) in map {
                    let role = info
                        .get("role")
                        .and_then(|v| v.as_str())
                        .unwrap_or("worker")
                        .to_string();
                    let model = info
                        .get("applied_model")
                        .or_else(|| info.get("model"))
                        .or_else(|| info.get("desired_model"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let killed = info
                        .get("killed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let phase = info
                        .get("phase")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_uppercase();
                    let wake_mode = info
                        .get("wake_mode")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();

                    let status = if killed {
                        "stopped"
                    } else if task_terminal {
                        if task_status == "done" || task_status == "archived" {
                            "completed"
                        } else {
                            "stopped"
                        }
                    } else if wake_mode == "working" {
                        "running"
                    } else if wake_mode == "mentions" || phase == "WAITING" {
                        "waiting"
                    } else if phase == "RUNNING" {
                        "running"
                    } else if phase == "STOPPED" {
                        "stopped"
                    } else {
                        "waiting"
                    }
                    .to_string();

                    let detail = info
                        .get("workspace_mode")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty() && *s != "inherit")
                        .map(|s| format!("workspace: {}", s))
                        .unwrap_or_default();

                    agents.push(NativeSubAgentInfo {
                        name: name.clone(),
                        role,
                        model,
                        status,
                        detail,
                    });
                }
            }
        }
    }

    // Deterministic ordering: coordinator first, workers alphabetically, monitor last
    agents.sort_by(|a, b| {
        let rank = |ag: &NativeSubAgentInfo| -> u8 {
            if ag.role == "coordinator" || ag.name == "coordinator" {
                0
            } else if ag.name == "monitor" {
                2
            } else {
                1
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });

    let mut board_messages: Vec<NativeBoardMessage> = Vec::new();
    if let Ok(raw) = std::fs::read_to_string(&board_path) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                let seq = v.get("seq").and_then(|x| x.as_i64()).unwrap_or(0);
                let agent = v
                    .get("agent")
                    .and_then(|x| x.as_str())
                    .unwrap_or("agent")
                    .to_string();
                let text = v
                    .get("text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let time = v
                    .get("time")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let kind = v
                    .get("kind")
                    .and_then(|x| x.as_str())
                    .unwrap_or("message")
                    .to_string();
                if !text.is_empty() {
                    board_messages.push(NativeBoardMessage {
                        seq,
                        agent,
                        text,
                        time,
                        kind,
                    });
                }
            }
        }
    }
    board_messages.sort_by_key(|m| m.seq);

    if agents.is_empty() && board_messages.is_empty() {
        return None;
    }

    Some(NativeMultiAgentSnapshot {
        engine: "agy_swarm".to_string(),
        title,
        agents,
        board_messages,
    })
}

/// Aggregates Codex `multi_agent_v2` child subagents from structured task events.
pub(crate) fn parse_codex_subagents_from_events(
    task: &Task,
    events: &[TaskEvent],
) -> Option<NativeMultiAgentSnapshot> {
    let mut order: Vec<String> = Vec::new();
    let mut states: HashMap<String, String> = HashMap::new();
    let mut details: HashMap<String, String> = HashMap::new();

    for ev in events {
        let content = ev.content.trim();
        if let Some(rest) = content
            .strip_prefix("[subagent:")
            .and_then(|s| s.strip_suffix(']'))
        {
            let mut parts = rest.split_whitespace();
            let Some(path) = parts.next() else {
                continue;
            };
            let kind = parts.next().unwrap_or("activity").to_ascii_lowercase();
            // Skip bare `/root` interaction notifications; root is added as coordinator below
            if path == "/root" || path == "root" {
                continue;
            }
            let display_name = path.strip_prefix("/root/").unwrap_or(path).to_string();
            if !states.contains_key(&display_name) {
                order.push(display_name.clone());
            }
            let mapped = match kind.as_str() {
                "completed" | "done" | "finished" => "completed",
                "failed" | "stopped" | "cancelled" => "stopped",
                _ => "running",
            };
            states.insert(display_name.clone(), mapped.to_string());
            details.insert(display_name, path.to_string());
        }
    }

    if order.is_empty() {
        return None;
    }

    let task_terminal = is_terminal_task_status(&task.status);
    let root_status = if task.status == "done" || task.status == "archived" {
        "completed"
    } else if task.status == "running" || task.status == "queued" {
        "running"
    } else {
        "stopped"
    };

    let mut agents = Vec::with_capacity(order.len() + 1);
    agents.push(NativeSubAgentInfo {
        name: "root".to_string(),
        role: "coordinator".to_string(),
        model: task.model.clone(),
        status: root_status.to_string(),
        detail: String::new(),
    });

    for name in order {
        let raw_st = states.get(&name).map(String::as_str).unwrap_or("running");
        let final_st = if task_terminal && raw_st == "running" {
            if task.status == "done" || task.status == "archived" {
                "completed"
            } else {
                "stopped"
            }
        } else {
            raw_st
        };
        agents.push(NativeSubAgentInfo {
            name: name.clone(),
            role: "subagent".to_string(),
            model: task.model.clone(),
            status: final_st.to_string(),
            detail: details.remove(&name).unwrap_or_default(),
        });
    }

    Some(NativeMultiAgentSnapshot {
        engine: "codex_multi_agent".to_string(),
        title: task.title.clone(),
        agents,
        board_messages: Vec::new(),
    })
}

/// Aggregates Claude Code native `Agent` / `Task` subagent delegations from task events.
pub(crate) fn parse_claude_subagents_from_events(
    task: &Task,
    events: &[TaskEvent],
) -> Option<NativeMultiAgentSnapshot> {
    let mut order: Vec<String> = Vec::new();
    let mut statuses: HashMap<String, String> = HashMap::new();

    for ev in events {
        let content = ev.content.trim();
        let rest = content
            .strip_prefix("[tool:Agent ")
            .or_else(|| content.strip_prefix("[tool:Task "));
        let Some(rest) = rest else {
            continue;
        };
        let Some((state_raw, desc_raw)) = rest.split_once(']') else {
            continue;
        };
        let desc = desc_raw.trim();
        if desc.is_empty() {
            continue;
        }
        let key = desc.to_string();
        if !statuses.contains_key(&key) {
            order.push(key.clone());
        }
        let mapped = match state_raw.trim().to_ascii_uppercase().as_str() {
            "DONE" | "COMPLETED" => "completed",
            "ERROR" | "FAILED" => "stopped",
            _ => "running",
        };
        statuses.insert(key, mapped.to_string());
    }

    if order.is_empty() {
        return None;
    }

    let task_terminal = is_terminal_task_status(&task.status);
    let mut agents = Vec::with_capacity(order.len());
    for (idx, desc) in order.into_iter().enumerate() {
        let raw_st = statuses.get(&desc).map(String::as_str).unwrap_or("running");
        let final_st = if task_terminal && raw_st == "running" {
            if task.status == "done" || task.status == "archived" {
                "completed"
            } else {
                "stopped"
            }
        } else {
            raw_st
        };
        agents.push(NativeSubAgentInfo {
            name: format!("subagent-{}", idx + 1),
            role: "subagent".to_string(),
            model: task.model.clone(),
            status: final_st.to_string(),
            detail: desc,
        });
    }

    Some(NativeMultiAgentSnapshot {
        engine: "claude_subagents".to_string(),
        title: task.title.clone(),
        agents,
        board_messages: Vec::new(),
    })
}

impl Orchestrator {
    /// Returns a unified read-only snapshot of any CLI-native Swarm / multi-agent
    /// activity associated with `task_id`, or `None` for ordinary single-agent tasks.
    pub fn get_task_native_swarm(&self, task_id: &str) -> Result<Option<NativeMultiAgentSnapshot>> {
        let Some(task) = self.db.get_task(task_id)? else {
            return Ok(None);
        };

        // 1. AGY native `/swarm`: live structured state on disk
        if task.provider == "agy" {
            if let Some(conv_id) = task.agy_conversation_id.as_deref() {
                if let Some(swarm_dir) = find_agy_swarm_dir(conv_id) {
                    if let Some(snap) = parse_agy_swarm_dir(&swarm_dir, &task.status, &task.title) {
                        return Ok(Some(snap));
                    }
                }
            }
        }

        // 2. Codex `multi_agent_v2` & Claude native `Agent`/`Task` subagents from events
        let events = self.db.list_task_events(task_id, 500)?;
        if task.provider == "codex" {
            if let Some(snap) = parse_codex_subagents_from_events(&task, &events) {
                return Ok(Some(snap));
            }
        }
        if task.provider == "claude" {
            if let Some(snap) = parse_claude_subagents_from_events(&task, &events) {
                return Ok(Some(snap));
            }
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn make_task(provider: &str, status: &str) -> Task {
        Task {
            id: "t1".into(),
            project_id: "p1".into(),
            project_name: "agent-teams".into(),
            title: "并行调研".into(),
            prompt: "audit".into(),
            status: status.into(),
            mode: "plan".into(),
            model: "gemini-4-neon-high".into(),
            provider: provider.into(),
            isolation_type: "worktree".into(),
            workdir: "/tmp".into(),
            branch_name: None,
            base_branch: None,
            agy_conversation_id: Some("conv-1".into()),
            latest_step_text: String::new(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn make_event(id: i64, content: &str) -> TaskEvent {
        TaskEvent {
            id,
            task_id: "t1".into(),
            event_type: "step".into(),
            step_index: None,
            step_type: Some("tool".into()),
            content: content.into(),
            attachments: vec![],
            created_at: id,
        }
    }

    #[test]
    fn test_parse_agy_swarm_dir_reads_members_and_board() {
        let dir = std::env::temp_dir().join(format!("agy-swarm-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("members.json"),
            r#"{
                "title": "架构只读调研",
                "members": {
                    "monitor": { "role": "worker", "model": "neon", "phase": "RUNNING", "wake_mode": "mentions", "killed": false },
                    "backend-mcp": { "role": "worker", "model": "neon", "phase": "RUNNING", "wake_mode": "working", "killed": false },
                    "coordinator": { "role": "coordinator", "model": "neon", "phase": "RUNNING", "wake_mode": "mentions", "killed": false }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("board.jsonl"),
            "{\"seq\":2,\"agent\":\"backend-mcp\",\"text\":\"@coordinator [done] 完成\",\"time\":\"16:25:00\",\"kind\":\"message\"}\n\
             {\"seq\":1,\"agent\":\"coordinator\",\"text\":\"@backend-mcp 开始调研\",\"time\":\"16:24:00\",\"kind\":\"brief\"}\n",
        )
        .unwrap();

        let snap = parse_agy_swarm_dir(&dir, "running", "fallback").unwrap();
        assert_eq!(snap.engine, "agy_swarm");
        assert_eq!(snap.title, "架构只读调研");
        assert_eq!(
            snap.agents.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            vec!["coordinator", "backend-mcp", "monitor"]
        );
        assert_eq!(snap.agents[0].status, "waiting");
        assert_eq!(snap.agents[1].status, "running");
        assert_eq!(snap.board_messages.len(), 2);
        assert_eq!(snap.board_messages[0].seq, 1);
        assert_eq!(snap.board_messages[1].seq, 2);

        // Terminal parent task marks non-killed members completed
        let done_snap = parse_agy_swarm_dir(&dir, "done", "fallback").unwrap();
        assert!(done_snap.agents.iter().all(|a| a.status == "completed"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_codex_and_claude_subagents_from_events() {
        let codex_task = make_task("codex", "running");
        let codex_events = vec![
            make_event(1, "[subagent:/root/db_audit started]"),
            make_event(2, "[subagent:/root/worktree_audit started]"),
            make_event(3, "[subagent:/root interacted]"),
            make_event(4, "[subagent:/root/db_audit completed]"),
        ];
        let codex_snap = parse_codex_subagents_from_events(&codex_task, &codex_events).unwrap();
        assert_eq!(codex_snap.engine, "codex_multi_agent");
        assert_eq!(codex_snap.agents.len(), 3);
        assert_eq!(codex_snap.agents[0].name, "root");
        assert_eq!(codex_snap.agents[1].name, "db_audit");
        assert_eq!(codex_snap.agents[1].status, "completed");
        assert_eq!(codex_snap.agents[2].name, "worktree_audit");
        assert_eq!(codex_snap.agents[2].status, "running");

        let claude_task = make_task("claude", "done");
        let claude_events = vec![
            make_event(1, "[tool:Agent ACTIVE] 前端事件桥接并发排查"),
            make_event(2, "[tool:Agent ACTIVE] 后端并发锁与异步调度排查"),
        ];
        let claude_snap = parse_claude_subagents_from_events(&claude_task, &claude_events).unwrap();
        assert_eq!(claude_snap.engine, "claude_subagents");
        assert_eq!(claude_snap.agents.len(), 2);
        assert_eq!(claude_snap.agents[0].status, "completed");
        assert_eq!(claude_snap.agents[0].detail, "前端事件桥接并发排查");

        // Single-agent task with no subagent events returns None
        assert!(parse_codex_subagents_from_events(&codex_task, &[]).is_none());
        assert!(parse_claude_subagents_from_events(&claude_task, &[]).is_none());
    }
}
