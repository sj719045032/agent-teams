//! First-class Skills Registry & Playbook Injector.
//!
//! Single source of truth for Agent Teams slash skills across both the pure-Rust core
//! and any GUI shell. Keeps persisted chat messages clean while dynamically injecting
//! structured `<SKILL_PLAYBOOK>` execution constraints only when dispatching to the Master CLI.

pub mod builtin;

use crate::i18n::Locale;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillCategory {
    Orchestrate,
    Inspect,
    Ship,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillExecutionMode {
    Playbook,
    DirectAction,
    DirectOrPlaybook,
    PromptSeed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    Builtin,
    User,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectActionKind {
    OpenOnboarding,
    OpenSettings,
}

/// Public skill descriptor exposed to GUI shells (never leaks internal playbook text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDef {
    pub id: String,
    pub cmd: String,
    pub category: SkillCategory,
    pub category_label: String,
    pub label: String,
    pub desc: String,
    pub placeholder: String,
    pub icon: String,
    pub execution_mode: SkillExecutionMode,
    pub source: SkillSource,
    pub requires_target: bool,
    pub auto_send: bool,
    pub direct_action: Option<DirectActionKind>,
    pub prompt_seed: Option<String>,
    pub aliases: Vec<String>,
}

/// Internal resolved playbook injected transiently when sending a turn to the Master CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSkillPlaybook {
    pub id: String,
    pub cmd: String,
    pub label: String,
    pub playbook: String,
}

/// Lists all available skills localized for `locale`.
/// `_installed_providers` is reserved for provider-scoped/custom skills in Phase 2.
pub fn list_skills(locale: Locale, _installed_providers: &[String]) -> Vec<SkillDef> {
    builtin::BUILTIN_SKILLS
        .iter()
        .map(|spec| spec.to_def(locale))
        .collect()
}

/// Returns a clean natural-language display fallback when a skill is triggered with empty text.
pub fn default_display_text(skill_id: &str, locale: Locale) -> Option<String> {
    let trimmed = skill_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let spec = builtin::BUILTIN_SKILLS.iter().find(|s| s.id == trimmed)?;
    let seed = match locale {
        Locale::EnUs => spec.prompt_seed_en.unwrap_or(spec.label_en),
        Locale::ZhCn => spec.prompt_seed_zh.unwrap_or(spec.label_zh),
    };
    Some(format!("[{}] {}", spec.cmd, seed))
}

/// Formats a user message with a clean leading skill tag when sent via Skill Pill,
/// avoiding double-tagging if the user already wrote `/cmd` or `[/cmd]`.
pub fn format_user_display_text(
    skill_id: Option<&str>,
    raw_content: &str,
    locale: Locale,
) -> Option<String> {
    let trimmed = raw_content.trim();
    let Some(id) = skill_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    };
    let Some(spec) = builtin::BUILTIN_SKILLS.iter().find(|s| s.id == id) else {
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    };
    if trimmed.is_empty() {
        return default_display_text(id, locale);
    }
    let bracket_tag = format!("[{}]", spec.cmd);
    if trimmed.starts_with(&bracket_tag) || matches_leading_cmd(trimmed, spec.cmd) {
        return Some(trimmed.to_string());
    }
    Some(format!("{} {}", bracket_tag, trimmed))
}

fn matches_leading_cmd(text: &str, cmd: &str) -> bool {
    let Some(rest) = text.strip_prefix(cmd) else {
        return false;
    };
    rest.is_empty() || rest.chars().next().is_some_and(|c| c.is_whitespace())
}

fn extract_leading_cmd(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if let Some(after_open) = trimmed.strip_prefix("[/") {
        let end = after_open.find(']')?;
        let token = &trimmed[1..=end + 1]; // "/cmd"
        if token.len() > 1
            && token[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Some(token);
        }
        return None;
    }
    if trimmed.starts_with('/') {
        let token = trimmed.split_whitespace().next()?;
        if token.len() > 1
            && token[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Some(token);
        }
    }
    None
}

/// Resolves an execution playbook from an explicit `skill_id` or a leading `/cmd` / `[/cmd]` token.
pub fn resolve_playbook(
    skill_id: Option<&str>,
    user_text: &str,
    locale: Locale,
) -> Option<ResolvedSkillPlaybook> {
    let spec = if let Some(id) = skill_id.map(str::trim).filter(|s| !s.is_empty()) {
        builtin::BUILTIN_SKILLS.iter().find(|s| s.id == id)
    } else if let Some(cmd) = extract_leading_cmd(user_text) {
        builtin::BUILTIN_SKILLS
            .iter()
            .find(|s| s.cmd.eq_ignore_ascii_case(cmd))
    } else {
        None
    }?;

    let playbook = spec.playbook?.trim();
    if playbook.is_empty() {
        return None;
    }
    let label = match locale {
        Locale::EnUs => spec.label_en,
        Locale::ZhCn => spec.label_zh,
    };
    Some(ResolvedSkillPlaybook {
        id: spec.id.to_string(),
        cmd: spec.cmd.to_string(),
        label: label.to_string(),
        playbook: playbook.to_string(),
    })
}

/// Builds the transient `<SKILL_PLAYBOOK>` block injected only when sending to the Master CLI.
pub fn format_playbook_block(resolved: &ResolvedSkillPlaybook) -> String {
    format!(
        "<SKILL_PLAYBOOK id=\"{}\" cmd=\"{}\" name=\"{}\">\n{}\n</SKILL_PLAYBOOK>\n\n",
        resolved.id, resolved.cmd, resolved.label, resolved.playbook
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn builtin_skills_are_five_flagships_unique_and_fully_localized() {
        let mut ids = HashSet::new();
        let mut cmds = HashSet::new();
        let zh = list_skills(Locale::ZhCn, &[]);
        let en = list_skills(Locale::EnUs, &[]);
        assert_eq!(zh.len(), 5);
        assert_eq!(en.len(), 5);

        let expected_ids = ["team", "swarm", "audit", "status", "clean"];
        let expected_cmds = ["/team", "/swarm", "/audit", "/status", "/clean"];
        let actual_ids: Vec<&str> = zh.iter().map(|s| s.id.as_str()).collect();
        let actual_cmds: Vec<&str> = zh.iter().map(|s| s.cmd.as_str()).collect();
        assert_eq!(actual_ids, expected_ids);
        assert_eq!(actual_cmds, expected_cmds);

        for (z, e) in zh.iter().zip(en.iter()) {
            assert!(ids.insert(z.id.clone()), "duplicate skill id: {}", z.id);
            assert!(cmds.insert(z.cmd.clone()), "duplicate skill cmd: {}", z.cmd);
            assert!(z.cmd.starts_with('/'), "cmd must start with '/': {}", z.cmd);
            assert!(!z.label.trim().is_empty(), "empty zh label for {}", z.id);
            assert!(!e.label.trim().is_empty(), "empty en label for {}", e.id);
            assert!(!z.desc.trim().is_empty(), "empty zh desc for {}", z.id);
            assert!(!e.desc.trim().is_empty(), "empty en desc for {}", e.id);
            assert!(!z.placeholder.trim().is_empty(), "empty zh placeholder for {}", z.id);
            assert!(!e.placeholder.trim().is_empty(), "empty en placeholder for {}", e.id);
            assert!(!z.category_label.trim().is_empty());
            assert!(!e.category_label.trim().is_empty());
            assert!(!z.icon.trim().is_empty());
            assert!(!z.aliases.is_empty(), "aliases missing for {}", z.id);

            match z.execution_mode {
                SkillExecutionMode::Playbook => {
                    assert!(
                        resolve_playbook(Some(&z.id), "", Locale::ZhCn).is_some(),
                        "playbook skill {} must define playbook text",
                        z.id
                    );
                }
                SkillExecutionMode::DirectAction => {
                    assert!(
                        z.direct_action.is_some(),
                        "direct_action skill {} must set direct_action",
                        z.id
                    );
                }
                SkillExecutionMode::DirectOrPlaybook => {
                    assert!(z.direct_action.is_some());
                    assert!(resolve_playbook(Some(&z.id), "", Locale::ZhCn).is_some());
                }
                SkillExecutionMode::PromptSeed => {
                    assert!(z.prompt_seed.is_some());
                    assert!(e.prompt_seed.is_some());
                }
            }
        }
    }

    #[test]
    fn playbooks_respect_control_plane_security_boundaries() {
        for spec in builtin::BUILTIN_SKILLS {
            if let Some(pb) = spec.playbook {
                let lower = pb.to_lowercase();
                assert!(
                    !lower.contains("mode: turbo") && !lower.contains("\"mode\""),
                    "skill {} playbook must not instruct Master to pass mode",
                    spec.id
                );
                assert!(
                    !lower.contains("ide_command"),
                    "skill {} playbook must not reference ide_command",
                    spec.id
                );
            }
            assert!(
                !spec.label_zh.to_lowercase().contains("turbo")
                    && !spec.label_en.to_lowercase().contains("turbo"),
                "skill {} label must not hardcode outdated turbo permission mode",
                spec.id
            );
        }
    }

    #[test]
    fn resolve_playbook_supports_explicit_id_and_leading_commands() {
        let by_id = resolve_playbook(Some("audit"), "check @agent-teams", Locale::ZhCn)
            .expect("explicit id should resolve");
        assert_eq!(by_id.id, "audit");
        assert_eq!(by_id.cmd, "/audit");

        let by_slash = resolve_playbook(None, "/team @agent-teams refactor auth", Locale::EnUs)
            .expect("leading /team should resolve");
        assert_eq!(by_slash.id, "team");
        assert_eq!(by_slash.label, "Cross-CLI Agent Team");

        let by_bracket =
            resolve_playbook(None, "[/swarm] @agent-teams big migration", Locale::ZhCn)
                .expect("bracket tag should resolve");
        assert_eq!(by_bracket.id, "swarm");

        assert!(resolve_playbook(None, "/audit-custom something", Locale::ZhCn).is_none());
        assert!(resolve_playbook(None, "normal user message", Locale::ZhCn).is_none());
        assert!(resolve_playbook(Some("config"), "", Locale::ZhCn).is_none());
        assert!(resolve_playbook(None, "/diff @agent-teams", Locale::ZhCn).is_none());
        assert!(resolve_playbook(None, "/log @agent-teams", Locale::ZhCn).is_none());
    }

    #[test]
    fn format_user_display_text_keeps_messages_clean_without_playbook_leak() {
        let formatted =
            format_user_display_text(Some("audit"), "@agent-teams 检查安全", Locale::ZhCn)
                .expect("should format");
        assert_eq!(formatted, "[/audit] @agent-teams 检查安全");
        assert!(!formatted.contains("SKILL_PLAYBOOK"));

        // Avoid double tagging when user already wrote [/audit] or /audit
        assert_eq!(
            format_user_display_text(Some("audit"), "[/audit] @agent-teams", Locale::ZhCn)
                .as_deref(),
            Some("[/audit] @agent-teams")
        );
        assert_eq!(
            format_user_display_text(Some("audit"), "/audit @agent-teams", Locale::ZhCn)
                .as_deref(),
            Some("/audit @agent-teams")
        );

        // Empty content with valid skill falls back to clean default text
        let fallback = format_user_display_text(Some("status"), "   ", Locale::ZhCn)
            .expect("status fallback");
        assert!(fallback.starts_with("[/status] "));
        assert!(!fallback.contains("SKILL_PLAYBOOK"));
    }
}
