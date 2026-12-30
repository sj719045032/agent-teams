//! Centralized Fail-Closed project binding resolver (`AGENTS.md §1.1, §1.5`).
//!
//! Eliminates silent fallback to the built-in `General` workspace (`__workspace__`) whenever
//! a task, team member, or workflow explicitly names a project, inherits a repository-bound
//! context (`team.project`, `share_workdir_with`, `inherit_workdir_from`, `workflow_run_id`,
//! `backlog_item_id`), requests `worktree` isolation, or references a concrete local/registered
//! Git repository in its instructions.

use crate::db::Database;
use crate::git;
use crate::models::{is_builtin_workspace_id, Project, ISOLATION_WORKTREE};
use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Contextual inputs for resolving a task's or team member's target project.
#[derive(Debug, Clone, Default)]
pub struct ProjectBindingRequest<'a> {
    /// Raw project identifier/name/path supplied by the caller.
    pub raw_project: &'a str,
    /// Optional inherited project ID/name/path from a parent/related entity
    /// (`team.project`, `share_workdir_with`, `inherit_workdir_from`, `workflow_run_id`,
    /// or `backlog_item_id`).
    pub inherited_project_id: Option<&'a str>,
    /// Human-readable label for `inherited_project_id` (used in error diagnostics).
    pub inherited_source: Option<&'a str>,
    /// When true, an explicit `raw_project` that resolves to a different project than
    /// `inherited_project_id` is rejected (e.g. `share_workdir_with` / `inherit_workdir_from`).
    pub enforce_inherited_match: bool,
    /// Requested directory isolation mode (`auto` | `direct` | `worktree`), if any.
    pub requested_isolation: Option<&'a str>,
    /// Contextual texts (`title`, `goal`, `prompt`) inspected to detect accidental omission
    /// of `project` when the instructions target a concrete local/registered code repository.
    pub context_texts: Vec<&'a str>,
    /// When true, empty `raw_project` is rejected unconditionally (e.g. `start_workflow_run`).
    pub require_explicit_project: bool,
}

/// Generic short project names that commonly appear in non-repository prose and therefore
/// require explicit `@name`, path-separator (`name/`), or repository-context cues to trigger
/// accidental-omission detection.
const GENERIC_PROJECT_STOPWORDS: &[&str] = &[
    "app", "web", "api", "doc", "docs", "test", "tests", "demo", "code", "repo", "work", "home",
    "main", "dev", "src", "data", "tool", "tools", "plan", "note", "notes", "core", "util",
    "utils", "common", "shared", "general", "workspace",
];

const REPO_CONTEXT_CUES: &[&str] = &[
    "仓库", "项目", "源码", "代码库", "分支", "提交", "合并", "worktree", "git ", "branch",
    "commit", "pull request", " pr ", "crates/", "src/", "cargo ", "pnpm ", "npm ",
];

/// Resolves the target [`Project`] with strict Fail-Closed guarantees:
/// - Explicit non-general project queries MUST match a registered project (never fall back to General).
/// - Requests with `isolation == "worktree"` MUST bind to a concrete user project (never General).
/// - Inherited concrete projects (`team.project`, `share_workdir_with`, `inherit_workdir_from`,
///   `workflow_run_id`, `backlog_item_id`) are inherited when `raw_project` is empty, and
///   explicitly contradicting them with `General` (or mismatched repo when `enforce_inherited_match`)
///   is rejected.
/// - Empty or `General` queries whose `context_texts` reference a registered user repository or an
///   existing local Git repository path are rejected so tasks never silently land in General.
pub fn resolve_project_binding(
    db: &Database,
    req: &ProjectBindingRequest<'_>,
) -> Result<Project> {
    let raw = req.raw_project.trim();
    let explicit_general = !raw.is_empty() && Database::is_explicit_general_workspace_alias(raw);

    let inherited_project = resolve_inherited_project(db, req.inherited_project_id)?;

    // 1. Non-empty non-General query: must resolve to a registered project.
    if !raw.is_empty() && !is_builtin_workspace_id(raw) {
        if let Some(found) = db.find_project_by_name_or_id_or_path(raw)? {
            if !found.is_builtin_workspace() {
                if let Some(ref inh) = inherited_project {
                    if req.enforce_inherited_match && inh.id != found.id {
                        let src = req.inherited_source.unwrap_or("关联上下文");
                        return Err(anyhow!(
                            "项目绑定冲突：显式指定了项目「{}」，但 {} 绑定的是项目「{}」",
                            found.name,
                            src,
                            inh.name
                        ));
                    }
                }
                return Ok(found);
            }
        } else if !explicit_general {
            return Err(anyhow!(
                "找不到项目: {}（禁止静默回退到 General 通用工作区，请确认项目已接入并使用准确名称或 ID）",
                raw
            ));
        }
    }

    // 2. From here, `raw` is either empty OR an explicit General workspace alias.
    if raw.is_empty() && req.require_explicit_project && inherited_project.is_none() {
        return Err(anyhow!(
            "缺少必填项目参数 project，禁止静默回退到 General 通用工作区"
        ));
    }

    // 3. Inherited concrete project binding takes precedence over empty `raw_project`,
    //    and explicitly trying to override a concrete inherited binding with `General` is rejected.
    if let Some(inh) = inherited_project {
        if !inh.is_builtin_workspace() {
            if raw.is_empty() {
                return Ok(inh);
            }
            let src = req.inherited_source.unwrap_or("关联上下文");
            return Err(anyhow!(
                "该任务/成员已关联具体代码仓库项目「{}」（来源：{}），禁止绑定到 General 通用工作区",
                inh.name,
                src
            ));
        }
    }

    // 4. `worktree` isolation inherently requires a concrete Git repository project.
    if req
        .requested_isolation
        .map(str::trim)
        .is_some_and(|iso| iso.eq_ignore_ascii_case(ISOLATION_WORKTREE))
    {
        return Err(anyhow!(
            "worktree 隔离模式必须绑定具体代码仓库项目，禁止回退到 General 通用工作区；请显式指定 project 参数"
        ));
    }

    // 5. Inspect contextual text for references to registered user projects or existing local Git repos.
    let detected = detect_concrete_repo_references(db, &req.context_texts)?;
    if !detected.is_empty() {
        let targets = detected.join("、");
        if explicit_general {
            return Err(anyhow!(
                "检测到指令涉及具体代码仓库（{}），禁止绑定到 General 通用工作区；请显式指定对应 project 参数",
                targets
            ));
        }
        return Err(anyhow!(
            "检测到指令涉及具体代码仓库（{}），禁止静默回退到 General 通用工作区；请显式指定 project 参数",
            targets
        ));
    }

    db.ensure_builtin_workspace()
}

fn resolve_inherited_project(
    db: &Database,
    inherited: Option<&str>,
) -> Result<Option<Project>> {
    let Some(raw_inh) = inherited.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if is_builtin_workspace_id(raw_inh) {
        return Ok(Some(db.ensure_builtin_workspace()?));
    }
    if let Some(proj) = db.get_project(raw_inh)? {
        return Ok(Some(proj));
    }
    if let Some(proj) = db.find_project_by_name_or_id_or_path(raw_inh)? {
        return Ok(Some(proj));
    }
    if Database::is_explicit_general_workspace_alias(raw_inh) {
        return Ok(Some(db.ensure_builtin_workspace()?));
    }
    Err(anyhow!(
        "继承的目标项目不存在: {}（禁止静默回退到 General 通用工作区）",
        raw_inh
    ))
}

/// Detects references to registered user projects (by path or boundary-matched name)
/// or existing local Git repository paths inside `texts`.
pub fn detect_concrete_repo_references(db: &Database, texts: &[&str]) -> Result<Vec<String>> {
    let combined = texts
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if combined.is_empty() {
        return Ok(Vec::new());
    }

    let combined_lower = combined.to_ascii_lowercase();
    let has_repo_cue = REPO_CONTEXT_CUES
        .iter()
        .any(|cue| combined_lower.contains(cue));

    let mut matched_labels: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let projects = db.list_projects()?;
    let home_str = dirs::home_dir().map(|h| h.to_string_lossy().trim_end_matches('/').to_string());

    for proj in &projects {
        if proj.is_builtin_workspace() {
            continue;
        }
        let mut hit = false;

        // A. Exact/canonical/tilde-collapsed project path match.
        let raw_path = proj.path.trim().trim_end_matches('/');
        if !raw_path.is_empty() {
            let mut path_variants = vec![raw_path.to_string()];
            if let Ok(canon) = std::fs::canonicalize(raw_path) {
                let c_str = canon.to_string_lossy().trim_end_matches('/').to_string();
                if !c_str.is_empty() && !path_variants.contains(&c_str) {
                    path_variants.push(c_str);
                }
            }
            if let Some(ref home) = home_str {
                for variant in path_variants.clone() {
                    if let Some(rest) = variant.strip_prefix(home.as_str()) {
                        if rest.starts_with('/') {
                            let tilde = format!("~{}", rest);
                            if !path_variants.contains(&tilde) {
                                path_variants.push(tilde);
                            }
                        }
                    }
                }
            }
            if path_variants
                .iter()
                .any(|v| contains_path_reference(&combined, v))
            {
                hit = true;
            }
        }

        // B. Registered project name match with strict token boundaries and stopword protection.
        if !hit {
            let name = proj.name.trim();
            if name.chars().count() >= 3 {
                let name_lower = name.to_ascii_lowercase();
                let is_generic = GENERIC_PROJECT_STOPWORDS.contains(&name_lower.as_str());
                let has_explicit_mention = contains_at_mention(&combined_lower, &name_lower)
                    || contains_path_prefix_token(&combined_lower, &name_lower);
                if has_explicit_mention {
                    hit = true;
                } else if (!is_generic || has_repo_cue)
                    && contains_token_with_boundaries(&combined_lower, &name_lower)
                {
                    // Short 3-char non-generic ASCII names still require repo context cue to avoid
                    // false positives on acronyms in general research prompts.
                    if name.chars().count() >= 4 || !name.is_ascii() || has_repo_cue {
                        hit = true;
                    }
                }
            }
        }

        if hit && seen.insert(proj.id.clone()) {
            matched_labels.push(format!("项目「{}」", proj.name));
        }
    }

    // C. Detect existing local Git repository paths referenced directly in the prompt
    //    (even if the repo has not yet been registered in Baton).
    let ws_root_norm = normalize_path_best_effort(db.workspace_root());
    for raw_token in extract_candidate_abs_paths(&combined) {
        let expanded = expand_tilde_path(&raw_token);
        let norm = normalize_path_best_effort(&expanded);
        if norm.starts_with(&ws_root_norm)
            || is_ephemeral_scratch_path(&norm)
            || !norm.exists()
        {
            continue;
        }
        // Skip paths already covered by a matched registered project.
        if projects.iter().any(|p| {
            let p_norm = normalize_path_best_effort(Path::new(p.path.trim()));
            (norm == p_norm || norm.starts_with(&p_norm)) && seen.contains(&p.id)
        }) {
            continue;
        }
        let probe_dir = if norm.is_file() {
            norm.parent().unwrap_or(&norm)
        } else {
            norm.as_path()
        };
        if let Some(repo_root) = find_enclosing_git_repo(probe_dir) {
            let key = format!("git:{}", repo_root.to_string_lossy());
            if seen.insert(key) {
                matched_labels.push(format!("本地仓库 {}", repo_root.display()));
            }
        }
    }

    Ok(matched_labels)
}

fn next_utf8_char_boundary(s: &str, idx: usize) -> usize {
    idx + s[idx..].chars().next().map_or(1, char::len_utf8)
}

fn contains_path_reference(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let before_ok = haystack[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !is_path_ident_char(c));
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| c == '/' || c == '\\' || !is_path_ident_char(c));
        if before_ok && after_ok {
            return true;
        }
        start = next_utf8_char_boundary(haystack, idx);
    }
    false
}

fn contains_at_mention(haystack_lower: &str, name_lower: &str) -> bool {
    let target = format!("@{}", name_lower);
    let mut start = 0usize;
    while let Some(rel) = haystack_lower[start..].find(&target) {
        let idx = start + rel;
        let end = idx + target.len();
        let before_ok = haystack_lower[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'));
        let after_ok = haystack_lower[end..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        if before_ok && after_ok {
            return true;
        }
        start = next_utf8_char_boundary(haystack_lower, idx);
    }
    false
}

fn contains_path_prefix_token(haystack_lower: &str, name_lower: &str) -> bool {
    let target = format!("{}/", name_lower);
    let mut start = 0usize;
    while let Some(rel) = haystack_lower[start..].find(&target) {
        let idx = start + rel;
        let before_ok = haystack_lower[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        if before_ok {
            return true;
        }
        start = next_utf8_char_boundary(haystack_lower, idx);
    }
    false
}

fn contains_token_with_boundaries(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel) = haystack_lower[start..].find(needle_lower) {
        let idx = start + rel;
        let end = idx + needle_lower.len();
        let before_ok = haystack_lower[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        let after_ok = haystack_lower[end..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        if before_ok && after_ok {
            return true;
        }
        start = next_utf8_char_boundary(haystack_lower, idx);
    }
    false
}

fn is_path_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn extract_candidate_abs_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let cleaned = raw.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '\'' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '，' | '。'
                    | '：' | '；' | '「' | '」' | '（' | '）' | '<' | '>'
            )
        });
        if (cleaned.starts_with('/') && cleaned.len() > 1 && !cleaned.starts_with("//"))
            || cleaned.starts_with("~/")
        {
            out.push(cleaned.to_string());
        }
    }
    out
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn normalize_path_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_ephemeral_scratch_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s == "/tmp"
        || s.starts_with("/tmp/")
        || s == "/private/tmp"
        || s.starts_with("/private/tmp/")
        || s.starts_with("/dev/")
}

fn find_enclosing_git_repo(start_dir: &Path) -> Option<PathBuf> {
    let mut cur = Some(start_dir);
    let mut depth = 0usize;
    while let Some(dir) = cur {
        if depth > 12 {
            break;
        }
        if dir.join(".git").exists() && git::is_git_repo(&dir.to_string_lossy()) {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
        depth += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, BUILTIN_WORKSPACE_PROJECT_ID};
    use chrono::Utc;
    use std::process::Command;
    use uuid::Uuid;

    fn seed_project(db: &Database, id: &str, name: &str, path: &Path) -> Project {
        let proj = Project {
            id: id.to_string(),
            name: name.to_string(),
            path: path.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.to_string(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: Utc::now().timestamp_millis(),
        };
        db.upsert_project(&proj).unwrap();
        proj
    }

    #[test]
    fn test_resolve_project_binding_blocks_silent_general_fallback_for_repo_references() {
        let root = std::env::temp_dir().join(format!("baton-proj-bind-{}", Uuid::new_v4()));
        let repo_a = root.join("agent-teams");
        let repo_generic = root.join("app");
        let unregistered_git = root.join("unregistered-repo");
        std::fs::create_dir_all(&repo_a).unwrap();
        std::fs::create_dir_all(&repo_generic).unwrap();
        std::fs::create_dir_all(&unregistered_git).unwrap();

        let out = Command::new("git")
            .arg("-C")
            .arg(&unregistered_git)
            .args(["init", "-b", "main"])
            .output()
            .unwrap();
        assert!(out.status.success());

        let db = Database::open(root.join("data.db")).unwrap();
        seed_project(&db, "p-at", "agent-teams", &repo_a);
        seed_project(&db, "p-app", "app", &repo_generic);

        // 1. Omitted project while referencing registered project name -> REJECTED (no General fallback)
        let err = resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                context_texts: vec!["修复 agent-teams 小队派发逻辑"],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("agent-teams"));

        // 2. Explicit "general" while referencing registered project path -> REJECTED
        let repo_a_str = repo_a.to_string_lossy().to_string();
        let prompt_with_path = format!("请检查 {} 下的代码", repo_a_str);
        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "general",
                context_texts: vec![&prompt_with_path],
                ..Default::default()
            },
        )
        .is_err());

        // 3. Omitted project while requesting `worktree` isolation -> REJECTED
        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                requested_isolation: Some("worktree"),
                context_texts: vec!["重构模块"],
                ..Default::default()
            },
        )
        .is_err());

        // 4. Explicit "general" with `worktree` isolation -> REJECTED
        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "通用",
                requested_isolation: Some("worktree"),
                context_texts: vec!["重构模块"],
                ..Default::default()
            },
        )
        .is_err());

        // 5. Omitted project referencing an unregistered local Git repo path (outside /tmp -> copy check)
        // Note: on macOS /var/folders is used for std::env::temp_dir(), not /tmp, so it's detected!
        if !is_ephemeral_scratch_path(&normalize_path_best_effort(&unregistered_git)) {
            let unreg_prompt = format!("修改 {} 中的文件", unregistered_git.display());
            assert!(resolve_project_binding(
                &db,
                &ProjectBindingRequest {
                    raw_project: "",
                    context_texts: vec![&unreg_prompt],
                    ..Default::default()
                },
            )
            .is_err());
        }

        // 6. Generic stopword project name ("app") in unrelated general prose -> General ALLOWED
        let gen = resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                context_texts: vec!["调研移动端 app 生态趋势"],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(gen.id, BUILTIN_WORKSPACE_PROJECT_ID);

        // 7. Generic stopword project name with explicit `@app` or repo context -> REJECTED
        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                context_texts: vec!["重构 @app 登录流程"],
                ..Default::default()
            },
        )
        .is_err());

        // 8. Inherited concrete project resolves cleanly when `raw_project` is empty,
        //    and rejects explicit `general` override or mismatched shared project.
        let inherited = resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                inherited_project_id: Some("p-at"),
                inherited_source: Some("share_workdir_with"),
                enforce_inherited_match: true,
                context_texts: vec!["审查改动"],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(inherited.id, "p-at");

        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "general",
                inherited_project_id: Some("p-at"),
                inherited_source: Some("share_workdir_with"),
                enforce_inherited_match: true,
                context_texts: vec!["审查改动"],
                ..Default::default()
            },
        )
        .is_err());

        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "p-app",
                inherited_project_id: Some("p-at"),
                inherited_source: Some("share_workdir_with"),
                enforce_inherited_match: true,
                context_texts: vec!["审查改动"],
                ..Default::default()
            },
        )
        .is_err());

        // 9. Path with trailing slash or subdirectory resolves to registered project!
        let sub_query = format!("{}/crates/core", repo_a_str);
        let by_sub = resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: &sub_query,
                context_texts: vec!["修复 bug"],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(by_sub.id, "p-at");

        // 10. Unknown explicit project name NEVER falls back to General.
        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "nonexistent-repo",
                context_texts: vec!["调研方案"],
                ..Default::default()
            },
        )
        .is_err());

        // 11. Multi-byte UTF-8 CJK project name with tight boundary mismatch MUST NOT panic,
        //     and a second valid occurrence in the same text must still be detected cleanly.
        let repo_cjk = root.join("核心项目");
        std::fs::create_dir_all(&repo_cjk).unwrap();
        seed_project(&db, "p-cjk", "核心项目", &repo_cjk);
        let gen_non_hit = resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                context_texts: vec!["重构 核心项目v2 架构调研"],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(gen_non_hit.id, BUILTIN_WORKSPACE_PROJECT_ID);

        assert!(resolve_project_binding(
            &db,
            &ProjectBindingRequest {
                raw_project: "",
                context_texts: vec!["对比 核心项目v2 与 核心项目 的差异"],
                ..Default::default()
            },
        )
        .is_err());

        // Path / @mention / path-prefix helpers with CJK non-matching first occurrence must not panic.
        assert!(!contains_path_reference("前缀/核心项目v2 后缀", "/核心项目"));
        assert!(contains_path_reference("前缀/核心项目v2 与 /核心项目/src", "/核心项目"));
        assert!(!contains_at_mention("@核心项目v2", "核心项目"));
        assert!(contains_at_mention("@核心项目v2 和 @核心项目", "核心项目"));
        assert!(!contains_path_prefix_token("a核心项目/src", "核心项目"));
        assert!(contains_path_prefix_token("a核心项目/src 核心项目/src", "核心项目"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
