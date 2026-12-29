//! Conventional feature branch naming, workspace directory naming, and slug helpers.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

fn match_explicit_conventional_prefix(text: &str) -> Option<&'static str> {
    let lower = text.trim_start().to_ascii_lowercase();
    for (prefix, canonical) in [
        ("feat", "feat"),
        ("fix", "fix"),
        ("docs", "docs"),
        ("doc", "docs"),
        ("refactor", "refactor"),
        ("test", "test"),
        ("chore", "chore"),
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.starts_with(':') || rest.starts_with('(') || rest.starts_with('/') {
                return Some(canonical);
            }
        }
    }
    None
}

fn strip_explicit_conventional_prefix(text: &str) -> &str {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["feat", "fix", "docs", "doc", "refactor", "test", "chore"] {
        if let Some(rest_lower) = lower.strip_prefix(prefix) {
            let prefix_len = prefix.len();
            if rest_lower.starts_with(':') {
                return trimmed[prefix_len + 1..].trim();
            }
            if rest_lower.starts_with('(') {
                if let Some(close_idx) = rest_lower.find("):") {
                    return trimmed[prefix_len + close_idx + 2..].trim();
                }
            }
            if rest_lower.starts_with('/') {
                return trimmed[prefix_len + 1..].trim();
            }
        }
    }
    trimmed
}

fn infer_prefix_from_text(text: &str) -> Option<&'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(explicit) = match_explicit_conventional_prefix(trimmed) {
        return Some(explicit);
    }

    let lower = trimmed.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let has_token = |candidates: &[&str]| tokens.iter().any(|t| candidates.contains(t));
    let has_cjk = |candidates: &[&str]| candidates.iter().any(|c| trimmed.contains(c));

    if has_token(&[
        "fix", "fixes", "fixed", "fixing", "hotfix", "bug", "bugs", "bugfix", "error", "errors",
        "crash", "crashes", "broken",
    ]) || has_cjk(&["修复", "报错", "崩溃", "缺陷", "故障", "修补"])
    {
        return Some("fix");
    }
    if has_token(&["readme", "doc", "docs", "documentation", "changelog"])
        || has_cjk(&["文档", "说明文档"])
    {
        return Some("docs");
    }
    if has_token(&[
        "refactor",
        "refactoring",
        "slim",
        "clean",
        "cleanup",
        "simplify",
        "optimize",
        "optimization",
    ]) || has_cjk(&["重构", "瘦身", "优化", "精简", "清理"])
    {
        return Some("refactor");
    }
    if has_token(&["test", "tests", "testing", "spec", "specs", "unittest", "e2e"])
        || has_cjk(&["单测", "测试"])
    {
        return Some("test");
    }
    if has_token(&[
        "ci",
        "cd",
        "build",
        "config",
        "configs",
        "configuration",
        "deps",
        "dep",
        "dependency",
        "dependencies",
        "chore",
        "bump",
        "upgrade",
        "lint",
    ]) || has_cjk(&["配置", "依赖", "构建", "脚手架"])
    {
        return Some("chore");
    }
    None
}

/// Infers a standard engineering conventional branch prefix (`fix` / `docs` / `refactor` /
/// `test` / `chore` / default `feat`) from the task title and optional prompt intent.
pub fn infer_branch_prefix(title: &str, prompt: Option<&str>) -> &'static str {
    if let Some(p) = infer_prefix_from_text(title) {
        return p;
    }
    if let Some(prompt_text) = prompt {
        let excerpt: String = prompt_text.chars().take(240).collect();
        if let Some(p) = infer_prefix_from_text(&excerpt) {
            return p;
        }
    }
    "feat"
}

/// Builds a clean conventional feature branch name without any `agent/` prefix, e.g.
/// `docs/update-readme-127d` or `feat/oauth-login-a3b2` (with a 4-char short ID suffix).
pub fn build_feature_branch_name(
    task_title: &str,
    task_prompt: Option<&str>,
    task_id: &str,
) -> String {
    let prefix = infer_branch_prefix(task_title, task_prompt);
    let stripped_title = strip_explicit_conventional_prefix(task_title);
    let slug_source = if stripped_title.is_empty() {
        task_title
    } else {
        stripped_title
    };
    let task_slug = slugify(slug_source, 24);
    let short_branch_id: String = task_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect::<String>()
        .to_ascii_lowercase();
    let suffix = if short_branch_id.is_empty() {
        "0000"
    } else {
        short_branch_id.as_str()
    };
    format!("{}/{}-{}", prefix, task_slug, suffix)
}

/// Builds a clean, collision-resistant per-task subfolder name inside the built-in
/// general workspace (`~/.agent-teams/workspace/<slug>-<short_id>`).
pub fn build_workspace_subdir_name(task_id: &str, task_title: &str) -> String {
    let task_slug = slugify(task_title, 28);
    let short_id: String = task_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    let suffix = if short_id.is_empty() {
        "00000000"
    } else {
        short_id.as_str()
    };
    format!("{}-{}", task_slug, suffix)
}

pub(super) fn is_auto_feature_branch(branch: &str) -> bool {
    let b = branch.trim();
    const ALLOWED_PREFIXES: &[&str] = &[
        "agent/",
        "feat/",
        "fix/",
        "docs/",
        "refactor/",
        "test/",
        "chore/",
    ];
    ALLOWED_PREFIXES
        .iter()
        .any(|p| b.starts_with(p) && b.len() > p.len())
}

pub(super) fn slugify(input: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        let mut hasher = DefaultHasher::new();
        input.hash(&mut hasher);
        let h = hasher.finish();
        format!("item-{:06x}", h & 0xFFFFFF)
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slugify_distinct_non_ascii_names() {
        let a = slugify("前端项目", 24);
        let b = slugify("后端项目", 24);
        assert_ne!(a, b);
        assert!(a.starts_with("item-"));
        assert!(b.starts_with("item-"));
    }

    #[test]
    fn test_conventional_branch_naming_prefixes_and_short_id() {
        assert_eq!(
            build_feature_branch_name("OAuth login", None, "a3b29999-1111"),
            "feat/oauth-login-a3b2"
        );
        assert_eq!(
            build_feature_branch_name("Update README", None, "127d8888-2222"),
            "docs/update-readme-127d"
        );
        assert_eq!(
            build_feature_branch_name("Fix auth crash on startup", None, "deadbeef-3333"),
            "fix/fix-auth-crash-on-startu-dead"
        );
        assert_eq!(
            build_feature_branch_name("Slim down App.tsx", None, "cafe0001-4444"),
            "refactor/slim-down-app-tsx-cafe"
        );
        assert_eq!(
            build_feature_branch_name("Add unit tests for git", None, "9876abcd-5555"),
            "test/add-unit-tests-for-git-9876"
        );
        assert_eq!(
            build_feature_branch_name("Bump CI build deps", None, "f00d1234-6666"),
            "chore/bump-ci-build-deps-f00d"
        );
        // Explicit conventional prefix does not duplicate itself
        assert_eq!(
            build_feature_branch_name("fix(auth): token expiry", None, "abcd9999"),
            "fix/token-expiry-abcd"
        );
        // Chinese intent detection + prompt fallback
        assert!(build_feature_branch_name("修复登录报错", None, "11223344").starts_with("fix/"));
        assert!(build_feature_branch_name("重构状态管理", None, "11223344").starts_with("refactor/"));
        assert!(build_feature_branch_name("更新项目文档", None, "11223344").starts_with("docs/"));
        assert!(
            build_feature_branch_name("登录流程", Some("请修复 OAuth 回调报错"), "11223344")
                .starts_with("fix/")
        );
        // Ensure substring traps do not misclassify ("prefix" != "fix", "decision" != "ci")
        assert!(
            build_feature_branch_name("Branch prefix decision", None, "aaaa1111")
                .starts_with("feat/")
        );
        assert!(!build_feature_branch_name("OAuth login", None, "a3b29999").contains("agent/"));
    }
}
