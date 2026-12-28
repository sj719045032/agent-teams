//! First-class Skills Registry & Playbook Injector.
//!
//! Single source of truth for Agent Teams slash skills across both the pure-Rust core
//! and any GUI shell. Merges built-in flagship skills with user (`~/.agent-teams/skills/`)
//! `SKILL.md` definitions (`User > Builtin`), keeps persisted chat messages clean, and
//! dynamically injects structured `<SKILL_PLAYBOOK>` blocks only when dispatching to the
//! Master CLI.

pub mod builtin;
pub mod loader;

pub use loader::{
    ensure_user_skills_dir_with_readme, scaffold_builtin_override, user_skills_dir,
    ScaffoldSkillResult,
};

use crate::i18n::Locale;
use crate::models::Project;
use serde::{Deserialize, Serialize};
use std::path::Path;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillTarget {
    #[default]
    Master,
    Worker,
    Both,
}

impl SkillTarget {
    pub fn as_str(&self) -> &'static str {
        match self {
            SkillTarget::Master => "master",
            SkillTarget::Worker => "worker",
            SkillTarget::Both => "both",
        }
    }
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
    pub target: SkillTarget,
    pub project_name: Option<String>,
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
    pub target: SkillTarget,
    pub playbook: String,
}

/// Lists all available merged skills (Builtin + User + Workspace) localized for `locale`.
pub fn list_skills(
    locale: Locale,
    _installed_providers: &[String],
    projects: &[Project],
) -> Vec<SkillDef> {
    let user_dir = loader::user_skills_dir();
    list_skills_with_user_dir(locale, Some(&user_dir), projects)
}

/// Lists merged skills using an explicit user skills directory (useful for isolated tests).
pub fn list_skills_with_user_dir(
    locale: Locale,
    user_dir: Option<&Path>,
    projects: &[Project],
) -> Vec<SkillDef> {
    loader::load_merged_skills(locale, user_dir, projects)
        .into_iter()
        .map(|s| s.def)
        .collect()
}

/// Returns a clean natural-language display fallback when a skill is triggered with empty text.
pub fn default_display_text(
    skill_id: &str,
    locale: Locale,
    projects: &[Project],
) -> Option<String> {
    let user_dir = loader::user_skills_dir();
    default_display_text_with_user_dir(skill_id, locale, Some(&user_dir), projects)
}

pub(crate) fn default_display_text_with_user_dir(
    skill_id: &str,
    locale: Locale,
    user_dir: Option<&Path>,
    projects: &[Project],
) -> Option<String> {
    let trimmed = skill_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let merged = loader::load_merged_skills(locale, user_dir, projects);
    let skill = merged
        .iter()
        .find(|s| s.def.id.eq_ignore_ascii_case(trimmed))?;
    let seed = skill
        .def
        .prompt_seed
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&skill.def.label);
    Some(format!("[{}] {}", skill.def.cmd, seed))
}

/// Formats a user message with a clean leading skill tag when sent via Skill Pill,
/// avoiding double-tagging if the user already wrote `/cmd` or `[/cmd]`.
pub fn format_user_display_text(
    skill_id: Option<&str>,
    raw_content: &str,
    locale: Locale,
    projects: &[Project],
) -> Option<String> {
    let user_dir = loader::user_skills_dir();
    format_user_display_text_with_user_dir(skill_id, raw_content, locale, Some(&user_dir), projects)
}

pub(crate) fn format_user_display_text_with_user_dir(
    skill_id: Option<&str>,
    raw_content: &str,
    locale: Locale,
    user_dir: Option<&Path>,
    projects: &[Project],
) -> Option<String> {
    let trimmed = raw_content.trim();
    let Some(id) = skill_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    };
    let merged = loader::load_merged_skills(locale, user_dir, projects);
    let Some(skill) = merged.iter().find(|s| s.def.id.eq_ignore_ascii_case(id)) else {
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    };
    if trimmed.is_empty() {
        let seed = skill
            .def
            .prompt_seed
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&skill.def.label);
        return Some(format!("[{}] {}", skill.def.cmd, seed));
    }
    let bracket_tag = format!("[{}]", skill.def.cmd);
    if trimmed.starts_with(&bracket_tag) || matches_leading_cmd(trimmed, &skill.def.cmd) {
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

/// Resolves an execution playbook (built-in or custom user/workspace `SKILL.md`)
/// from an explicit `skill_id` or a leading `/cmd` / `[/cmd]` token.
pub fn resolve_playbook(
    skill_id: Option<&str>,
    user_text: &str,
    locale: Locale,
    projects: &[Project],
) -> Option<ResolvedSkillPlaybook> {
    let user_dir = loader::user_skills_dir();
    resolve_playbook_with_user_dir(skill_id, user_text, locale, Some(&user_dir), projects)
}

pub(crate) fn resolve_playbook_with_user_dir(
    skill_id: Option<&str>,
    user_text: &str,
    locale: Locale,
    user_dir: Option<&Path>,
    projects: &[Project],
) -> Option<ResolvedSkillPlaybook> {
    let merged = loader::load_merged_skills(locale, user_dir, projects);
    let skill = if let Some(id) = skill_id.map(str::trim).filter(|s| !s.is_empty()) {
        merged.iter().find(|s| s.def.id.eq_ignore_ascii_case(id))
    } else if let Some(cmd) = extract_leading_cmd(user_text) {
        merged.iter().find(|s| s.def.cmd.eq_ignore_ascii_case(cmd))
    } else {
        None
    }?;

    let playbook = skill.playbook.as_deref()?.trim();
    if playbook.is_empty() {
        return None;
    }
    Some(ResolvedSkillPlaybook {
        id: skill.def.id.clone(),
        cmd: skill.def.cmd.clone(),
        label: skill.def.label.clone(),
        target: skill.def.target,
        playbook: playbook.to_string(),
    })
}

fn escape_xml_attr(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Builds the transient `<SKILL_PLAYBOOK>` block injected only when sending to the Master CLI.
pub fn format_playbook_block(resolved: &ResolvedSkillPlaybook) -> String {
    let id = escape_xml_attr(&resolved.id);
    let cmd = escape_xml_attr(&resolved.cmd);
    let label = escape_xml_attr(&resolved.label);
    let target = resolved.target.as_str();

    let directive = match resolved.target {
        SkillTarget::Master => String::new(),
        SkillTarget::Worker => {
            "[Worker Skill Forwarding Requirement (target=worker)]\n\
             以下工程规范/技能指引面向实际执行代码的子 Agent（Worker）。\n\
             你在调用 `dispatch_task`、`create_team` 或 `send_to_task` 派发任务时，**必须将下方规范原文完整透传到子 Agent 的 `prompt` 中**，确保 `agy` / `claude` / `codex` 等跨引擎子 Agent 100% 一致遵守；不得省略核心约束，也不得修改用户当前权限模式。\n\n"
                .to_string()
        }
        SkillTarget::Both => {
            "[Master + Worker Skill Requirement (target=both)]\n\
             本技能同时包含「总控编排流程」与「子 Agent 落地规范」：\n\
             1. 你作为总控必须按下方编排步骤拆解任务、组建小队或设立把关点；\n\
             2. 你在调用 `dispatch_task`、`create_team` 或 `send_to_task` 派发任务时，**必须将下方与代码实现/测试/验证相关的工程规范原文完整透传到每个子 Agent 的 `prompt` 中**，确保 `agy` / `claude` / `codex` 跨引擎一致遵守。\n\n"
                .to_string()
        }
    };

    format!(
        "<SKILL_PLAYBOOK id=\"{}\" cmd=\"{}\" name=\"{}\" target=\"{}\">\n{}{}\n</SKILL_PLAYBOOK>\n\n",
        id, cmd, label, target, directive, resolved.playbook
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use uuid::Uuid;

    fn make_project(name: &str, path: &Path) -> Project {
        Project {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            path: path.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 0,
        }
    }

    #[test]
    fn builtin_skills_are_six_flagships_unique_and_fully_localized() {
        let mut ids = HashSet::new();
        let mut cmds = HashSet::new();
        let zh = list_skills_with_user_dir(Locale::ZhCn, None, &[]);
        let en = list_skills_with_user_dir(Locale::EnUs, None, &[]);
        assert_eq!(zh.len(), 6);
        assert_eq!(en.len(), 6);

        let expected_ids = ["team", "swarm", "audit", "status", "ship", "clean"];
        let expected_cmds = ["/team", "/swarm", "/audit", "/status", "/ship", "/clean"];
        let actual_ids: Vec<&str> = zh.iter().map(|s| s.id.as_str()).collect();
        let actual_cmds: Vec<&str> = zh.iter().map(|s| s.cmd.as_str()).collect();
        assert_eq!(actual_ids, expected_ids);
        assert_eq!(actual_cmds, expected_cmds);

        for (z, e) in zh.iter().zip(en.iter()) {
            assert!(ids.insert(z.id.clone()), "duplicate skill id: {}", z.id);
            assert!(cmds.insert(z.cmd.clone()), "duplicate skill cmd: {}", z.cmd);
            assert!(z.cmd.starts_with('/'), "cmd must start with '/': {}", z.cmd);
            assert_eq!(z.target, SkillTarget::Master, "builtin {} must target master", z.id);
            assert_eq!(z.project_name, None, "builtin {} project_name must be None", z.id);
            assert_eq!(z.source, SkillSource::Builtin);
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
                        resolve_playbook_with_user_dir(Some(&z.id), "", Locale::ZhCn, None, &[])
                            .is_some(),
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
                    assert!(
                        resolve_playbook_with_user_dir(Some(&z.id), "", Locale::ZhCn, None, &[])
                            .is_some()
                    );
                }
                SkillExecutionMode::PromptSeed => {
                    assert!(z.prompt_seed.is_some());
                    assert!(e.prompt_seed.is_some());
                }
            }
        }
    }

    #[test]
    fn team_playbook_includes_three_golden_recipes_and_strict_reviewer_gate() {
        let resolved = resolve_playbook_with_user_dir(Some("team"), "", Locale::ZhCn, None, &[])
            .expect("/team playbook should resolve");
        assert_eq!(resolved.target, SkillTarget::Master);
        let pb = &resolved.playbook;

        // Recipe A: build-review loop + strict Reviewer rework pass gate
        assert!(pb.contains("配方 A"), "must include Recipe A");
        assert!(pb.contains("写-审闭环"), "must name build-review loop");
        assert!(pb.contains("P0/P1"), "must specify P0/P1 blocking gate");
        assert!(pb.contains("@coder"), "reviewer must @coder for rework");
        assert!(pb.contains("@user"), "reviewer may only @user once zero blocking issues remain");

        // Recipe B: plan-then-build with 1 human gate
        assert!(pb.contains("配方 B"), "must include Recipe B");
        assert!(pb.contains("先方案、再写审"), "must name plan-then-build recipe");
        assert!(pb.contains("阶段 1") && pb.contains("阶段 2"), "must split Phase 1 and Phase 2");
        assert!(pb.contains("1 页合并方案"), "Phase 1 must produce 1-page merged brief");

        // Recipe C: cross-repo sync
        assert!(pb.contains("配方 C"), "must include Recipe C");
        assert!(pb.contains("跨仓联动"), "must name cross-repo sync recipe");
    }

    #[test]
    fn ship_playbook_covers_end_to_end_pipeline_and_natural_language_user_copy() {
        let zh = list_skills_with_user_dir(Locale::ZhCn, None, &[]);
        let en = list_skills_with_user_dir(Locale::EnUs, None, &[]);
        let ship_zh = zh.iter().find(|s| s.id == "ship").expect("/ship zh skill");
        let ship_en = en.iter().find(|s| s.id == "ship").expect("/ship en skill");
        assert_eq!(ship_zh.cmd, "/ship");
        assert_eq!(ship_zh.category, SkillCategory::Ship);
        assert!(ship_zh.requires_target);
        assert!(!ship_zh.auto_send);
        // User-facing copy MUST NOT leak internal MCP tool names or JSON fields
        for text in [
            &ship_zh.label,
            &ship_zh.desc,
            &ship_zh.placeholder,
            &ship_en.label,
            &ship_en.desc,
            &ship_en.placeholder,
        ] {
            let lower = text.to_ascii_lowercase();
            assert!(!lower.contains("start_workflow"));
            assert!(!lower.contains("create_team"));
            assert!(!lower.contains("verify_command"));
            assert!(!lower.contains("delivery_policy"));
        }

        let resolved = resolve_playbook_with_user_dir(
            None,
            "/ship @baton add caching",
            Locale::ZhCn,
            None,
            &[],
        )
        .expect("/ship playbook should resolve via slash command");
        assert_eq!(resolved.id, "ship");
        assert!(resolved.playbook.contains("写-审小队"));
        assert!(resolved.playbook.contains("确定性验证门禁"));
        assert!(resolved.playbook.contains("\"type\":\"workflows\""));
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
                    !lower.contains("ide_command") && !lower.contains("terminal_command"),
                    "skill {} playbook must not reference ide_command or terminal_command",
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
    fn resolve_playbook_supports_explicit_id_leading_commands_and_custom_skills() {
        let by_id = resolve_playbook_with_user_dir(
            Some("audit"),
            "check @agent-teams",
            Locale::ZhCn,
            None,
            &[],
        )
        .expect("explicit id should resolve");
        assert_eq!(by_id.id, "audit");
        assert_eq!(by_id.cmd, "/audit");

        let by_slash = resolve_playbook_with_user_dir(
            None,
            "/team @agent-teams refactor auth",
            Locale::EnUs,
            None,
            &[],
        )
        .expect("leading /team should resolve");
        assert_eq!(by_slash.id, "team");
        assert_eq!(by_slash.label, "Cross-CLI Agent Team");

        let by_bracket = resolve_playbook_with_user_dir(
            None,
            "[/swarm] @agent-teams big migration",
            Locale::ZhCn,
            None,
            &[],
        )
        .expect("bracket tag should resolve");
        assert_eq!(by_bracket.id, "swarm");

        assert!(resolve_playbook_with_user_dir(
            None,
            "/audit-custom something",
            Locale::ZhCn,
            None,
            &[]
        )
        .is_none());
        assert!(
            resolve_playbook_with_user_dir(None, "normal user message", Locale::ZhCn, None, &[])
                .is_none()
        );

        // Custom user + workspace skill resolution
        let root = std::env::temp_dir().join(format!("agent-teams-mod-test-{}", Uuid::new_v4()));
        let user_dir = root.join("user-skills");
        let repo_dir = root.join("repo-a");
        fs::create_dir_all(user_dir.join("backend-module")).unwrap();
        fs::write(
            user_dir.join("backend-module").join("SKILL.md"),
            "---\nid: backend-module\ncmd: /backend-module\nname: Backend Module\ntarget: worker\n---\nUse layered handler/service/repo.\n",
        )
        .unwrap();
        fs::create_dir_all(repo_dir.join(".agents").join("skills").join("release")).unwrap();
        fs::write(
            repo_dir
                .join(".agents")
                .join("skills")
                .join("release")
                .join("SKILL.md"),
            "---\nid: release\ncmd: /release\nname: Release Check\ntarget: both\n---\nRun full release checklist.\n",
        )
        .unwrap();

        let projects = vec![make_project("repo-a", &repo_dir)];
        let custom_user = resolve_playbook_with_user_dir(
            None,
            "/backend-module @repo-a add billing",
            Locale::ZhCn,
            Some(&user_dir),
            &projects,
        )
        .expect("user custom skill should resolve by leading cmd");
        assert_eq!(custom_user.id, "backend-module");
        assert_eq!(custom_user.target, SkillTarget::Worker);
        assert!(custom_user.playbook.contains("handler/service/repo"));

        // Repo-level `.agents/skills/` is intentionally not loaded into global Agent Teams skills
        assert!(
            resolve_playbook_with_user_dir(
                Some("release"),
                "ship v2",
                Locale::EnUs,
                Some(&user_dir),
                &projects,
            )
            .is_none(),
            "repo-level .agents/skills/ should not resolve as a global Master skill"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn format_playbook_block_formats_master_worker_and_both_targets() {
        let master_pb = ResolvedSkillPlaybook {
            id: "team".to_string(),
            cmd: "/team".to_string(),
            label: "Cross-CLI Team".to_string(),
            target: SkillTarget::Master,
            playbook: "Master instructions only.".to_string(),
        };
        let master_block = format_playbook_block(&master_pb);
        assert!(master_block.starts_with(
            "<SKILL_PLAYBOOK id=\"team\" cmd=\"/team\" name=\"Cross-CLI Team\" target=\"master\">\n"
        ));
        assert!(!master_block.contains("Worker Skill Forwarding Requirement"));
        assert!(!master_block.contains("Master + Worker Skill Requirement"));
        assert!(master_block.contains("Master instructions only."));

        let worker_pb = ResolvedSkillPlaybook {
            id: "rust-style".to_string(),
            cmd: "/rust-style".to_string(),
            label: "Rust \"Strict\" Style".to_string(),
            target: SkillTarget::Worker,
            playbook: "Always return Result.".to_string(),
        };
        let worker_block = format_playbook_block(&worker_pb);
        assert!(worker_block.contains("target=\"worker\""));
        assert!(worker_block.contains("name=\"Rust &quot;Strict&quot; Style\""));
        assert!(worker_block.contains("Worker Skill Forwarding Requirement"));
        assert!(worker_block.contains("agy") && worker_block.contains("claude") && worker_block.contains("codex"));
        assert!(worker_block.contains("Always return Result."));

        let both_pb = ResolvedSkillPlaybook {
            id: "backend-module".to_string(),
            cmd: "/backend-module".to_string(),
            label: "Backend Module".to_string(),
            target: SkillTarget::Both,
            playbook: "Step 1: team; Step 2: layered dirs.".to_string(),
        };
        let both_block = format_playbook_block(&both_pb);
        assert!(both_block.contains("target=\"both\""));
        assert!(both_block.contains("Master + Worker Skill Requirement"));
        assert!(both_block.contains("agy") && both_block.contains("claude") && both_block.contains("codex"));
        assert!(both_block.contains("Step 1: team; Step 2: layered dirs."));
    }

    #[test]
    fn format_user_display_text_keeps_messages_clean_without_playbook_leak() {
        let formatted = format_user_display_text_with_user_dir(
            Some("audit"),
            "@agent-teams 检查安全",
            Locale::ZhCn,
            None,
            &[],
        )
        .expect("should format");
        assert_eq!(formatted, "[/audit] @agent-teams 检查安全");
        assert!(!formatted.contains("SKILL_PLAYBOOK"));

        // Avoid double tagging when user already wrote [/audit] or /audit
        assert_eq!(
            format_user_display_text_with_user_dir(
                Some("audit"),
                "[/audit] @agent-teams",
                Locale::ZhCn,
                None,
                &[]
            )
            .as_deref(),
            Some("[/audit] @agent-teams")
        );
        assert_eq!(
            format_user_display_text_with_user_dir(
                Some("audit"),
                "/audit @agent-teams",
                Locale::ZhCn,
                None,
                &[]
            )
            .as_deref(),
            Some("/audit @agent-teams")
        );

        // Empty content with valid skill falls back to clean default text
        let fallback = format_user_display_text_with_user_dir(
            Some("status"),
            "   ",
            Locale::ZhCn,
            None,
            &[],
        )
        .expect("status fallback");
        assert!(fallback.starts_with("[/status] "));
        assert!(!fallback.contains("SKILL_PLAYBOOK"));
    }

    #[test]
    fn skill_def_serializes_target_and_project_name_for_ipc_contract() {
        let def = SkillDef {
            id: "backend-module".to_string(),
            cmd: "/backend-module".to_string(),
            category: SkillCategory::Orchestrate,
            category_label: "Orchestrate".to_string(),
            label: "Backend Module".to_string(),
            desc: "Scaffold backend module".to_string(),
            placeholder: "Describe module".to_string(),
            icon: "sparkles".to_string(),
            execution_mode: SkillExecutionMode::Playbook,
            source: SkillSource::Workspace,
            target: SkillTarget::Both,
            project_name: Some("payments-api".to_string()),
            requires_target: true,
            auto_send: false,
            direct_action: None,
            prompt_seed: None,
            aliases: vec!["backend-module".to_string()],
        };
        let val = serde_json::to_value(&def).expect("serialize SkillDef");
        assert_eq!(val["target"], "both");
        assert_eq!(val["projectName"], "payments-api");
        assert_eq!(val["source"], "workspace");
    }
}
