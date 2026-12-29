//! Master conversation compaction: LLM distillation, deterministic fallback digest,
//! hot-tail slicing, and transient prompt assembly.

use super::acp::PersistentMasterAcp;
use super::context_usage::reconcile_master_session_mcp_binding;
use super::provider_runner::run_provider_master_turn;
use super::workspace::prepare_master_workspace;
use super::{
    truncate_chars, AUTO_COMPACTION_LLM_TIMEOUT, COMPACTED_SUMMARY_MAX_CHARS,
    COMPACTION_DIVIDER_PREFIX, COMPACTION_HOT_TAIL_MAX_MESSAGES,
    COMPACTION_HOT_TAIL_PER_MSG_CHARS, COMPACTION_HOT_TAIL_TOTAL_CHARS, COMPACTION_LLM_TIMEOUT,
    MASTER_COMPACTED_SUMMARY_KEY,
};
use crate::i18n;
use crate::logging;
use crate::models::{normalize_provider_id, MasterMessage};
use crate::orchestrator::Orchestrator;
use crate::worker::kill_process_group;
use anyhow::anyhow;
use std::sync::atomic::Ordering;
use std::time::Duration;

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
                let stripped = l.trim_start_matches(['-', '*', '•', ' ']).trim();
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

#[cfg(test)]
mod tests {
    use super::*;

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
