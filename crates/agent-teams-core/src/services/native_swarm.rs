//! Unified read-only inspector for CLI-native multi-agent / Swarm executions.
//!
//! Normalizes native orchestration state across all 3 engines into a single
//! domain model (`NativeMultiAgentSnapshot`) so UI components stay 100% engine-agnostic:
//! - `agy /swarm`: reads live `members.json` + `board.jsonl` from `~/.gemini/antigravity-cli/brain/<conv_id>/.system_generated/swarm/`
//! - `codex multi_agent_v2`: aggregates `[subagent:...]` / `[tool:collab/...]` lifecycle steps
//! - `claude` native subagents: aggregates `[tool:Agent ...]` / `[tool:Task ...]` subagent delegations

use crate::db::Database;
use crate::models::{Task, TaskEvent, TaskStatus};
use crate::worker::provider::truncate_hint;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_SUBAGENT_STEPS: usize = 60;
const MAX_TRANSCRIPT_TAIL_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeSubAgentStep {
    pub label: String,
    pub detail: String,
    /// `"running" | "done" | "error"`
    pub status: String,
}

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
    pub steps: Vec<NativeSubAgentStep>,
    pub output: String,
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
    TaskStatus::parse(status).is_some_and(TaskStatus::is_terminal)
}

/// Sanitizes a conversation ID so it can never escape its brain directory.
fn sanitize_conversation_id(conversation_id: &str) -> Option<&str> {
    let trimmed = conversation_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return None;
    }
    Some(trimmed)
}

/// Locates an `agy` native Swarm directory for the given conversation ID.
fn find_agy_swarm_dir(conversation_id: &str) -> Option<PathBuf> {
    let trimmed = sanitize_conversation_id(conversation_id)?;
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

/// Locates an `agy` member's `transcript.jsonl` by checking sibling brain directories
/// first (relative to `swarm_dir`) and then `~/.gemini/{antigravity-cli,antigravity}/brain`.
fn find_agy_member_transcript(swarm_dir: &Path, member_conv_id: &str) -> Option<PathBuf> {
    let trimmed = sanitize_conversation_id(member_conv_id)?;
    let rel_tail = Path::new(trimmed)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");

    // 1. Sibling under the same brain root (`<brain>/<coord_conv>/.system_generated/swarm`)
    if let Some(brain_root) = swarm_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    {
        let sibling = brain_root.join(&rel_tail);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    // 2. Standard ~/.gemini brain roots
    if let Some(home) = dirs::home_dir() {
        for root in [
            home.join(".gemini").join("antigravity-cli").join("brain"),
            home.join(".gemini").join("antigravity").join("brain"),
        ] {
            let candidate = root.join(&rel_tail);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn read_tail_utf8_lossy(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let seeked = len > max_bytes;
    if seeked {
        file.seek(SeekFrom::Start(len - max_bytes)).ok()?;
    }
    let mut buf = Vec::with_capacity(len.min(max_bytes) as usize);
    file.read_to_end(&mut buf).ok()?;
    let mut slice = buf.as_slice();
    if seeked {
        // Discard the potentially truncated leading line
        if let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            slice = &slice[nl + 1..];
        } else {
            return Some(String::new());
        }
    }
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn normalize_step_status(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "ERROR" | "FAILED" | "DECLINED" => "error".to_string(),
        "ACTIVE" | "RUNNING" | "INPROGRESS" | "IN_PROGRESS" | "PENDING" => "running".to_string(),
        _ => "done".to_string(),
    }
}

fn unquote_agy_arg_value(val: &Value) -> String {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            // AGY transcript.jsonl often stores tool arg values as JSON-encoded strings (e.g. "\"/path\"")
            let unquoted = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2
            {
                serde_json::from_str::<String>(trimmed).unwrap_or_else(|_| trimmed.to_string())
            } else {
                trimmed.to_string()
            };
            unquoted
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        }
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn extract_agy_tool_call_detail(args: Option<&Value>) -> String {
    let Some(obj) = args.and_then(|v| v.as_object()) else {
        return String::new();
    };
    const PRIORITY_KEYS: &[&str] = &[
        "CommandLine",
        "command",
        "Path",
        "file_path",
        "path",
        "TargetFile",
        "Query",
        "query",
        "pattern",
        "SearchPath",
        "DirectoryPath",
        "url",
        "toolSummary",
        "text",
        "brief",
        "focus",
        "Action",
        "name",
    ];
    for key in PRIORITY_KEYS {
        if let Some(v) = obj.get(*key) {
            let text = unquote_agy_arg_value(v);
            if !text.is_empty() {
                return truncate_hint(&text, 140);
            }
        }
    }
    String::new()
}

fn push_capped_step(steps: &mut Vec<NativeSubAgentStep>, step: NativeSubAgentStep) {
    if let Some(last) = steps.last_mut() {
        if last.label == step.label && last.detail == step.detail && last.status == "running" {
            if step.status != "running" {
                last.status = step.status;
                return;
            }
            return;
        }
    }
    steps.push(step);
    if steps.len() > MAX_SUBAGENT_STEPS {
        let excess = steps.len() - MAX_SUBAGENT_STEPS;
        steps.drain(0..excess);
    }
}

fn finalize_steps_for_completed(steps: &mut [NativeSubAgentStep], agent_status: &str) {
    if agent_status == "completed" {
        for step in steps.iter_mut() {
            if step.status == "running" {
                step.status = "done".to_string();
            }
        }
    }
}

/// Parses recent tool-call steps (bounded tail read, up to `MAX_SUBAGENT_STEPS`)
/// from an AGY member's `transcript.jsonl`.
pub(crate) fn parse_agy_transcript_steps(transcript_path: &Path) -> Vec<NativeSubAgentStep> {
    let Some(raw) = read_tail_utf8_lossy(transcript_path, MAX_TRANSCRIPT_TAIL_BYTES) else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let line_status = normalize_step_status(
            v.get("status").and_then(|s| s.as_str()).unwrap_or("DONE"),
        );

        if let Some(tool_calls) = v.get("tool_calls").and_then(|x| x.as_array()) {
            for tc in tool_calls {
                let Some(name) = tc
                    .get("name")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let tc_status = tc
                    .get("status")
                    .and_then(|s| s.as_str())
                    .map(normalize_step_status)
                    .unwrap_or_else(|| line_status.clone());
                let detail = extract_agy_tool_call_detail(tc.get("args"));
                push_capped_step(
                    &mut steps,
                    NativeSubAgentStep {
                        label: name.to_string(),
                        detail,
                        status: tc_status,
                    },
                );
            }
        } else if let Some(name) = v
            .get("tool_name")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let detail = extract_agy_tool_call_detail(
                v.get("args").or_else(|| v.get("tool_info")),
            );
            push_capped_step(
                &mut steps,
                NativeSubAgentStep {
                    label: name.to_string(),
                    detail,
                    status: line_status,
                },
            );
        }
    }
    steps
}

/// Parses an attributed tool event line formatted as
/// `[@<agent_name>] [tool:<tool_name> <state>] <detail>`.
pub(crate) fn parse_attributed_tool_step(content: &str) -> Option<(String, NativeSubAgentStep)> {
    let trimmed = content.trim();
    let after_at = trimmed.strip_prefix("[@")?;
    let (agent_raw, rest) = after_at.split_once(']')?;
    let agent_name = agent_raw.trim();
    if agent_name.is_empty() {
        return None;
    }
    let tool_rest = rest.trim_start().strip_prefix("[tool:")?;
    let (header, detail_raw) = tool_rest.split_once(']')?;
    let mut parts = header.split_whitespace();
    let tool_name = parts.next()?.trim();
    if tool_name.is_empty() {
        return None;
    }
    let state_raw = parts.next().unwrap_or("DONE");
    let status = normalize_step_status(state_raw);
    let detail = truncate_hint(detail_raw.trim(), 180);
    Some((
        agent_name.to_string(),
        NativeSubAgentStep {
            label: tool_name.to_string(),
            detail,
            status,
        },
    ))
}

/// Parses a subagent report event line formatted as
/// `[subagent_report:<agent_name>] <text>`.
pub(crate) fn parse_subagent_report(content: &str) -> Option<(String, String)> {
    let trimmed = content.trim();
    let after_prefix = trimmed.strip_prefix("[subagent_report:")?;
    let (agent_raw, rest) = after_prefix.split_once(']')?;
    let agent_name = agent_raw.trim();
    let text = rest.trim();
    if agent_name.is_empty() || text.is_empty() {
        return None;
    }
    Some((agent_name.to_string(), text.to_string()))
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
    let task_status_enum = TaskStatus::parse(task_status);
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
                        if task_status_enum.is_some_and(TaskStatus::is_completed_or_archived) {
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

                    let mut steps = info
                        .get("conversation_id")
                        .and_then(|v| v.as_str())
                        .and_then(|cid| find_agy_member_transcript(swarm_dir, cid))
                        .map(|p| parse_agy_transcript_steps(&p))
                        .unwrap_or_default();
                    finalize_steps_for_completed(&mut steps, &status);

                    agents.push(NativeSubAgentInfo {
                        name: name.clone(),
                        role,
                        model,
                        status,
                        detail,
                        steps,
                        output: String::new(),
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

    // Populate each member's output from its latest non-brief message in board.jsonl
    let mut latest_output: HashMap<String, String> = HashMap::new();
    for msg in &board_messages {
        if !msg.kind.eq_ignore_ascii_case("brief") && !msg.text.is_empty() {
            latest_output.insert(msg.agent.clone(), msg.text.clone());
        }
    }
    for agent in &mut agents {
        if let Some(out) = latest_output.get(&agent.name) {
            agent.output = out.clone();
        }
    }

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
    let mut steps_by_agent: HashMap<String, Vec<NativeSubAgentStep>> = HashMap::new();
    let mut output_by_agent: HashMap<String, String> = HashMap::new();

    for ev in events {
        let content = ev.content.trim();
        if let Some((agent_name, step)) = parse_attributed_tool_step(content) {
            push_capped_step(steps_by_agent.entry(agent_name.clone()).or_default(), step);
            if agent_name != "root" && !states.contains_key(&agent_name) {
                order.push(agent_name.clone());
                states.insert(agent_name.clone(), "running".to_string());
                details
                    .entry(agent_name.clone())
                    .or_insert_with(|| format!("/root/{}", agent_name));
            }
            continue;
        }
        if let Some((agent_name, report)) = parse_subagent_report(content) {
            output_by_agent.insert(agent_name.clone(), report);
            if agent_name != "root" {
                if !states.contains_key(&agent_name) {
                    order.push(agent_name.clone());
                    states.insert(agent_name.clone(), "completed".to_string());
                    details
                        .entry(agent_name.clone())
                        .or_insert_with(|| format!("/root/{}", agent_name));
                } else if states.get(&agent_name).map(String::as_str) == Some("running") {
                    states.insert(agent_name, "completed".to_string());
                }
            }
            continue;
        }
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
            continue;
        }
        // Root coordinator's own `[tool:collab/...]` delegation/wait steps
        if let Some(tool_rest) = content.strip_prefix("[tool:collab/") {
            if let Some((header, detail_raw)) = tool_rest.split_once(']') {
                let mut parts = header.split_whitespace();
                if let Some(tool_name) = parts.next() {
                    let state_raw = parts.next().unwrap_or("completed");
                    push_capped_step(
                        steps_by_agent.entry("root".to_string()).or_default(),
                        NativeSubAgentStep {
                            label: format!("collab/{}", tool_name),
                            detail: truncate_hint(detail_raw.trim(), 180),
                            status: normalize_step_status(state_raw),
                        },
                    );
                }
            }
        }
    }

    if order.is_empty() {
        return None;
    }

    let task_terminal = task.is_terminal();
    let root_status = if task.is_completed_or_archived() {
        "completed"
    } else if task.is_running_or_queued() {
        "running"
    } else {
        "stopped"
    };

    let mut agents = Vec::with_capacity(order.len() + 1);
    let mut root_steps = steps_by_agent.remove("root").unwrap_or_default();
    finalize_steps_for_completed(&mut root_steps, root_status);
    agents.push(NativeSubAgentInfo {
        name: "root".to_string(),
        role: "coordinator".to_string(),
        model: task.model.clone(),
        status: root_status.to_string(),
        detail: String::new(),
        steps: root_steps,
        output: output_by_agent
            .remove("root")
            .or_else(|| task.final_summary.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_default(),
    });

    for name in order {
        let raw_st = states.get(&name).map(String::as_str).unwrap_or("running");
        let final_st = if task_terminal && raw_st == "running" {
            if task.is_completed_or_archived() {
                "completed"
            } else {
                "stopped"
            }
        } else {
            raw_st
        };
        let mut steps = steps_by_agent.remove(&name).unwrap_or_default();
        finalize_steps_for_completed(&mut steps, final_st);
        agents.push(NativeSubAgentInfo {
            name: name.clone(),
            role: "subagent".to_string(),
            model: task.model.clone(),
            status: final_st.to_string(),
            detail: details.remove(&name).unwrap_or_default(),
            steps,
            output: output_by_agent.remove(&name).unwrap_or_default(),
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
    let mut steps_by_agent: HashMap<String, Vec<NativeSubAgentStep>> = HashMap::new();
    let mut output_by_agent: HashMap<String, String> = HashMap::new();
    let mut reported_agents: HashSet<String> = HashSet::new();

    for ev in events {
        let content = ev.content.trim();
        if let Some((agent_name, step)) = parse_attributed_tool_step(content) {
            push_capped_step(steps_by_agent.entry(agent_name).or_default(), step);
            continue;
        }
        if let Some((agent_name, report)) = parse_subagent_report(content) {
            reported_agents.insert(agent_name.clone());
            output_by_agent.insert(agent_name, report);
            continue;
        }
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

    if order.is_empty() && steps_by_agent.is_empty() && output_by_agent.is_empty() {
        return None;
    }

    let task_terminal = task.is_terminal();
    let mut agents = Vec::with_capacity(order.len());
    for (idx, desc) in order.into_iter().enumerate() {
        let name = format!("subagent-{}", idx + 1);
        let mut raw_st = statuses.get(&desc).map(String::as_str).unwrap_or("running");
        if raw_st == "running" && reported_agents.contains(&name) {
            raw_st = "completed";
        }
        let final_st = if task_terminal && raw_st == "running" {
            if task.is_completed_or_archived() {
                "completed"
            } else {
                "stopped"
            }
        } else {
            raw_st
        };
        let mut steps = steps_by_agent.remove(&name).unwrap_or_default();
        finalize_steps_for_completed(&mut steps, final_st);
        agents.push(NativeSubAgentInfo {
            name: name.clone(),
            role: "subagent".to_string(),
            model: task.model.clone(),
            status: final_st.to_string(),
            detail: desc,
            steps,
            output: output_by_agent.remove(&name).unwrap_or_default(),
        });
    }

    // Fallback: include any attributed subagents whose initial spawn event aged out of the window
    let mut orphan_names: Vec<String> = steps_by_agent
        .keys()
        .chain(output_by_agent.keys())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    orphan_names.sort();
    for name in orphan_names {
        let raw_st = if reported_agents.contains(&name) {
            "completed"
        } else {
            "running"
        };
        let final_st = if task_terminal && raw_st == "running" {
            if task.is_completed_or_archived() {
                "completed"
            } else {
                "stopped"
            }
        } else {
            raw_st
        };
        let mut steps = steps_by_agent.remove(&name).unwrap_or_default();
        finalize_steps_for_completed(&mut steps, final_st);
        agents.push(NativeSubAgentInfo {
            name: name.clone(),
            role: "subagent".to_string(),
            model: task.model.clone(),
            status: final_st.to_string(),
            detail: String::new(),
            steps,
            output: output_by_agent.remove(&name).unwrap_or_default(),
        });
    }

    Some(NativeMultiAgentSnapshot {
        engine: "claude_subagents".to_string(),
        title: task.title.clone(),
        agents,
        board_messages: Vec::new(),
    })
}

pub struct NativeSwarmService {
    db: Arc<Database>,
}

impl NativeSwarmService {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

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
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: Some("conv-1".into()),
            latest_step_text: String::new(),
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

    #[test]
    fn test_agy_swarm_member_transcript_steps_and_board_output() {
        let brain_root = std::env::temp_dir().join(format!("agy-brain-test-{}", Uuid::new_v4()));
        let coord_swarm_dir = brain_root
            .join("coord-conv")
            .join(".system_generated")
            .join("swarm");
        let worker_logs_dir = brain_root
            .join("worker-conv-1")
            .join(".system_generated")
            .join("logs");
        std::fs::create_dir_all(&coord_swarm_dir).unwrap();
        std::fs::create_dir_all(&worker_logs_dir).unwrap();

        std::fs::write(
            coord_swarm_dir.join("members.json"),
            r#"{
                "title": "Drilldown Test",
                "members": {
                    "coordinator": { "conversation_id": "coord-conv", "role": "coordinator", "model": "neon", "phase": "RUNNING", "wake_mode": "mentions", "killed": false },
                    "backend-dev": { "conversation_id": "worker-conv-1", "role": "worker", "model": "neon", "phase": "RUNNING", "wake_mode": "working", "killed": false }
                }
            }"#,
        )
        .unwrap();

        // Coordinator only posted a brief; backend-dev posted an interim message and a final [done] message
        std::fs::write(
            coord_swarm_dir.join("board.jsonl"),
            "{\"seq\":1,\"agent\":\"coordinator\",\"text\":\"@backend-dev own module A\",\"time\":\"10:00:00\",\"kind\":\"brief\"}\n\
             {\"seq\":2,\"agent\":\"backend-dev\",\"text\":\"interim update\",\"time\":\"10:01:00\",\"kind\":\"message\"}\n\
             {\"seq\":3,\"agent\":\"backend-dev\",\"text\":\"@coordinator [done] all tests pass\",\"time\":\"10:02:00\",\"kind\":\"message\"}\n",
        )
        .unwrap();

        // Write 65 tool calls into worker transcript.jsonl to verify 60-step cap and arg unquoting
        let mut transcript_lines = String::new();
        for i in 1..=65 {
            transcript_lines.push_str(&format!(
                "{{\"step_index\":{},\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"\\\"/repo/src/file_{}.rs\\\"\"}}}}]}}\n",
                i, i
            ));
        }
        transcript_lines.push_str(
            "{\"step_index\":66,\"type\":\"PLANNER_RESPONSE\",\"status\":\"ERROR\",\"tool_calls\":[{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"\\\"cargo test\\\"\"}}]}\n",
        );
        std::fs::write(worker_logs_dir.join("transcript.jsonl"), transcript_lines).unwrap();

        let snap = parse_agy_swarm_dir(&coord_swarm_dir, "running", "fallback").unwrap();
        let coord = snap.agents.iter().find(|a| a.name == "coordinator").unwrap();
        assert!(coord.output.is_empty(), "brief messages must not populate output");
        assert!(coord.steps.is_empty());

        let worker = snap.agents.iter().find(|a| a.name == "backend-dev").unwrap();
        assert_eq!(worker.output, "@coordinator [done] all tests pass");
        assert_eq!(worker.steps.len(), MAX_SUBAGENT_STEPS);
        assert_eq!(worker.steps[0].label, "read_file");
        assert_eq!(worker.steps[0].detail, "/repo/src/file_7.rs");
        assert_eq!(worker.steps[0].status, "done");
        let last_step = worker.steps.last().unwrap();
        assert_eq!(last_step.label, "run_command");
        assert_eq!(last_step.detail, "cargo test");
        assert_eq!(last_step.status, "error");

        let _ = std::fs::remove_dir_all(&brain_root);
    }

    #[test]
    fn test_codex_and_claude_attributed_steps_and_reports() {
        let codex_task = make_task("codex", "running");
        let codex_events = vec![
            make_event(1, "[subagent:/root/db_audit started]"),
            make_event(2, "[@db_audit] [tool:command_execution running] git status"),
            make_event(3, "[@db_audit] [tool:command_execution completed] git status"),
            make_event(4, "[@db_audit] [tool:file_change completed]"),
            make_event(5, "[subagent_report:db_audit] ## Findings\n- All migrations idempotent"),
            make_event(6, "[subagent:/root/db_audit completed]"),
        ];
        let codex_snap = parse_codex_subagents_from_events(&codex_task, &codex_events).unwrap();
        let db_audit = codex_snap.agents.iter().find(|a| a.name == "db_audit").unwrap();
        assert_eq!(db_audit.status, "completed");
        assert_eq!(db_audit.steps.len(), 2, "running->completed pair should collapse cleanly");
        assert_eq!(db_audit.steps[0].label, "command_execution");
        assert_eq!(db_audit.steps[0].detail, "git status");
        assert_eq!(db_audit.steps[0].status, "done");
        assert_eq!(db_audit.steps[1].label, "file_change");
        assert_eq!(db_audit.steps[1].detail, "");
        assert_eq!(db_audit.output, "## Findings\n- All migrations idempotent");

        let claude_task = make_task("claude", "running");
        let claude_events = vec![
            make_event(1, "[tool:Agent ACTIVE] Inspect frontend bridge"),
            make_event(2, "[tool:Agent ACTIVE] Inspect backend lock"),
            make_event(3, "[@subagent-1] [tool:Read ACTIVE] src/hooks/useBackendBridge.ts"),
            make_event(4, "[@subagent-1] [tool:Bash ACTIVE] pnpm test"),
            make_event(5, "[@subagent-2] [tool:Grep ACTIVE] lock_conn"),
            make_event(6, "[subagent_report:subagent-1] Frontend bridge verified cleanly."),
        ];
        let claude_snap = parse_claude_subagents_from_events(&claude_task, &claude_events).unwrap();
        assert_eq!(claude_snap.agents.len(), 2);
        let s1 = &claude_snap.agents[0];
        assert_eq!(s1.name, "subagent-1");
        assert_eq!(s1.status, "completed");
        assert_eq!(s1.steps.len(), 2);
        assert_eq!(s1.steps[0].label, "Read");
        assert_eq!(s1.steps[0].status, "done");
        assert_eq!(s1.output, "Frontend bridge verified cleanly.");

        let s2 = &claude_snap.agents[1];
        assert_eq!(s2.name, "subagent-2");
        assert_eq!(s2.status, "running");
        assert_eq!(s2.steps.len(), 1);
        assert_eq!(s2.steps[0].label, "Grep");
        assert_eq!(s2.steps[0].status, "running");
        assert!(s2.output.is_empty());
    }
}
