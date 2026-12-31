//! Pure deterministic PR title and body synthesis from git branch history, diff statistics,
//! verification receipts, and team conclusions.

use crate::git::{
    infer_branch_prefix, truncate_utf8_safely, PrBranchCommit, PrBranchSnapshot, PrChangedFileStat,
};
use crate::models::{TeamConclusionSource, VerificationReceipt};
use std::collections::HashMap;

const MAX_PR_TITLE_CHARS: usize = 96;
const MAX_PR_FILES_SHOWN: usize = 30;
const MAX_PR_COMMITS_SHOWN: usize = 25;
const MAX_COMMIT_BODY_EXCERPT_CHARS: usize = 240;
const MAX_TASK_SUMMARY_BYTES: usize = 4_000;
const MAX_TEAM_CONCLUSION_BYTES: usize = 10_000;
const MAX_PR_BODY_BYTES: usize = 24_000;

const CONVENTIONAL_TYPES: &[&str] = &[
    "feat", "fix", "refactor", "docs", "test", "chore", "perf", "ci", "build", "style", "revert",
];

const TEAM_META_SUFFIXES: &[&str] = &[
    "写审小队",
    "评审小队",
    "审查小队",
    "协作小队",
    "开发小队",
    "研发小队",
    "联调小队",
    "排查小队",
    "修复小队",
    "测试小队",
    "交付小队",
    "小队",
];

const LOW_SIGNAL_TOPICS: &[&str] = &[
    "coder",
    "reviewer",
    "dev",
    "developer",
    "engineer",
    "tester",
    "qa",
    "lead",
    "architect",
    "impl",
    "implement",
    "implementation",
    "review",
    "task",
    "work",
    "update",
    "changes",
    "wip",
    "temp",
    "tmp",
    "misc",
    "bugfix",
    "hotfix",
    "fix",
    "feat",
    "refactor",
    "docs",
    "test",
    "chore",
    "编码",
    "实现",
    "编码实现",
    "代码实现",
    "审查",
    "代码审查",
    "自检",
    "开发",
    "任务",
    "修改",
    "更新",
    "修复",
    "优化",
    "重构",
    "测试",
];

const LOW_SIGNAL_COMMIT_SUBJECTS: &[&str] = &[
    "wip",
    "update",
    "update pr changes",
    "changes",
    "temp",
    "tmp",
    "save",
    "commit",
    "checkpoint",
    "auto commit",
    "initial",
    "init",
    "misc",
    "minor",
    "sync",
    "fixup",
];

/// Summary of the task's latest deterministic verification receipt for PR body rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrVerificationSummary {
    pub passed: bool,
    pub is_fresh: bool,
    pub command: String,
    pub exit_code: i32,
    pub duration_ms: i64,
    pub head_commit_sha: String,
    pub worktree_tree_hash: String,
}

impl PrVerificationSummary {
    pub fn from_receipt(receipt: &VerificationReceipt, is_fresh: bool) -> Self {
        Self {
            passed: receipt.passed,
            is_fresh,
            command: receipt.command.trim().to_string(),
            exit_code: receipt.exit_code,
            duration_ms: receipt.duration_ms,
            head_commit_sha: receipt.head_commit_sha.trim().to_string(),
            worktree_tree_hash: receipt.worktree_tree_hash.trim().to_string(),
        }
    }
}

/// Optional team context attached to a task belonging to a collaboration team.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrTeamContext {
    pub title: String,
    pub goal: String,
    pub conclusion_markdown: String,
    pub conclusion_source: TeamConclusionSource,
    pub conclusion_author: String,
    /// Fallback summaries of completed team members when `conclusion_markdown` is empty.
    pub member_summaries: Vec<(String, String)>,
}

/// Pure input bundle for synthesizing PR title and Markdown body.
pub struct PrContentContext<'a> {
    pub explicit_title: Option<&'a str>,
    pub explicit_body: Option<&'a str>,
    pub task_title: &'a str,
    pub task_prompt: &'a str,
    pub task_final_summary: Option<&'a str>,
    pub branch_name: &'a str,
    pub base_branch: &'a str,
    pub draft: bool,
    pub team: Option<&'a PrTeamContext>,
    pub snapshot: &'a PrBranchSnapshot,
    pub verification: Option<&'a PrVerificationSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedConventional<'a> {
    kind: &'static str,
    scope: Option<&'a str>,
    description: &'a str,
}

fn canonical_conventional_type(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "doc" {
        return Some("docs");
    }
    CONVENTIONAL_TYPES
        .iter()
        .copied()
        .find(|&candidate| candidate == lower)
}

fn parse_conventional_header(text: &str) -> Option<ParsedConventional<'_>> {
    let trimmed = text.trim();
    let colon_idx = trimmed.find(':')?;
    let header = trimmed[..colon_idx].trim();
    let desc = trimmed[colon_idx + 1..].trim();
    if header.is_empty() || desc.is_empty() {
        return None;
    }

    let header_no_bang = header.strip_suffix('!').unwrap_or(header).trim();
    if let Some(open_idx) = header_no_bang.find('(') {
        if !header_no_bang.ends_with(')') {
            return None;
        }
        let kind_raw = header_no_bang[..open_idx].trim();
        let scope_raw = header_no_bang[open_idx + 1..header_no_bang.len() - 1].trim();
        let kind = canonical_conventional_type(kind_raw)?;
        let scope = (!scope_raw.is_empty()).then_some(scope_raw);
        Some(ParsedConventional {
            kind,
            scope,
            description: desc,
        })
    } else {
        let kind = canonical_conventional_type(header_no_bang)?;
        Some(ParsedConventional {
            kind,
            scope: None,
            description: desc,
        })
    }
}

fn collapse_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_wrapping_brackets(text: &str) -> &str {
    let t = text.trim();
    for (open, close) in [('「', '」'), ('【', '】'), ('[', ']')] {
        if let Some(rest) = t.strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
            let inner = rest.trim();
            if !inner.is_empty() {
                return inner;
            }
        }
    }
    t
}

/// Cleans Baton team-meta labels (e.g. `写审小队`, `协作小队`) and dangling separators from a
/// task/team title while preserving meaningful core semantics.
fn clean_topic_label(raw: &str) -> String {
    let collapsed = collapse_single_line(raw);
    let mut cur = strip_wrapping_brackets(&collapsed).to_string();

    for suffix in TEAM_META_SUFFIXES {
        if let Some(stripped) = cur.strip_suffix(suffix) {
            let candidate = stripped
                .trim_end_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '·' | '-' | '—' | ':' | '：' | '/' | '（' | '(')
                })
                .trim();
            if candidate.chars().count() >= 4 {
                cur = candidate.to_string();
                break;
            }
        }
    }

    cur.trim_end_matches(['.', '。', ':', '：'])
        .trim()
        .to_string()
}

fn is_low_signal_topic(topic: &str) -> bool {
    let trimmed = topic.trim().trim_start_matches('@').trim();
    if trimmed.chars().count() < 4 {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    LOW_SIGNAL_TOPICS.iter().any(|&w| w == lower)
}

fn is_low_signal_commit(subject: &str) -> bool {
    let collapsed = collapse_single_line(subject);
    let lower = collapsed.to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower.starts_with("merge branch ")
        || lower.starts_with("merge pull request ")
        || lower.starts_with("merge remote-tracking branch ")
        || lower.starts_with("fixup!")
        || lower.starts_with("squash!")
        || lower.starts_with("amend!")
    {
        return true;
    }
    LOW_SIGNAL_COMMIT_SUBJECTS.iter().any(|&w| w == lower)
}

fn branch_conventional_type(branch_name: &str) -> Option<&'static str> {
    let prefix = branch_name.trim().split('/').next()?;
    canonical_conventional_type(prefix)
}

fn clean_scope(scope: Option<&str>) -> Option<&str> {
    scope
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("agent"))
}

fn format_conventional_title(kind: &str, scope: Option<&str>, description: &str) -> String {
    let desc = clean_topic_label(description);
    if desc.is_empty() {
        return String::new();
    }
    match clean_scope(scope) {
        Some(sc) => format!("{}({}): {}", kind, sc, desc),
        None => format!("{}: {}", kind, desc),
    }
}

fn format_topic_with_default_kind(
    topic: &str,
    default_kind: &str,
    default_scope: Option<&str>,
) -> String {
    if let Some(conv) = parse_conventional_header(topic) {
        format_conventional_title(
            conv.kind,
            clean_scope(conv.scope).or_else(|| clean_scope(default_scope)),
            conv.description,
        )
    } else {
        format_conventional_title(default_kind, default_scope, topic)
    }
}

fn cap_title_chars(raw: &str) -> String {
    let normalized = collapse_single_line(raw)
        .trim_end_matches(['.', '。'])
        .trim()
        .to_string();
    if normalized.chars().count() <= MAX_PR_TITLE_CHARS {
        return normalized;
    }
    let mut out: String = normalized
        .chars()
        .take(MAX_PR_TITLE_CHARS.saturating_sub(1))
        .collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

fn extract_prompt_topic(prompt: &str) -> Option<String> {
    let mut in_xml_block = false;
    for raw_line in prompt.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('<') && !line.starts_with("</") && line.ends_with('>') {
            in_xml_block = true;
            continue;
        }
        if line.starts_with("</") && line.ends_with('>') {
            in_xml_block = false;
            continue;
        }
        if in_xml_block || line.starts_with('[') || line.starts_with("- ") {
            continue;
        }
        let cleaned = clean_topic_label(line.trim_start_matches('#').trim());
        if !is_low_signal_topic(&cleaned) {
            return Some(cleaned);
        }
    }
    None
}

fn summarize_changed_files_for_title(files: &[PrChangedFileStat]) -> Option<String> {
    let first = files.first()?;
    let primary_path = first
        .path
        .split(" -> ")
        .last()
        .unwrap_or(&first.path)
        .trim();
    let basename = primary_path.rsplit('/').next().unwrap_or(primary_path);
    if basename.is_empty() {
        return None;
    }
    if files.len() == 1 {
        Some(format!("update {}", basename))
    } else {
        Some(format!("update {} and {} files", basename, files.len() - 1))
    }
}

fn preferred_task_or_team_topic(ctx: &PrContentContext) -> Option<String> {
    let task_topic = clean_topic_label(ctx.task_title);
    let task_ok = !is_low_signal_topic(&task_topic);

    let team_topic = ctx.team.and_then(|t| {
        let cleaned_title = clean_topic_label(&t.title);
        if !is_low_signal_topic(&cleaned_title) {
            return Some(cleaned_title);
        }
        let first_goal_line = t.goal.lines().map(str::trim).find(|l| !l.is_empty())?;
        let cleaned_goal = clean_topic_label(first_goal_line);
        (!is_low_signal_topic(&cleaned_goal)).then_some(cleaned_goal)
    });

    match (team_topic, task_ok) {
        (Some(tt), true) => {
            // Prefer team topic when it is more specific/informative than a brief member title.
            if tt.chars().count() >= task_topic.chars().count() {
                Some(tt)
            } else {
                Some(task_topic)
            }
        }
        (Some(tt), false) => Some(tt),
        (None, true) => Some(task_topic),
        (None, false) => None,
    }
}

fn determine_dominant_type_and_scope<'a>(
    commits: &'a [&'a PrBranchCommit],
    branch_name: &str,
    fallback_text: &str,
    task_prompt: &str,
) -> (&'static str, Option<&'a str>) {
    let parsed: Vec<Option<ParsedConventional<'a>>> = commits
        .iter()
        .map(|c| parse_conventional_header(&c.subject))
        .collect();

    // Frequency count of primary (non-test/chore/style) commit types, tie-breaking by first seen.
    let mut primary_counts: HashMap<&'static str, (usize, usize)> = HashMap::new();
    let mut all_counts: HashMap<&'static str, (usize, usize)> = HashMap::new();
    for (idx, p) in parsed.iter().enumerate() {
        if let Some(conv) = p {
            all_counts
                .entry(conv.kind)
                .and_modify(|(cnt, _)| *cnt += 1)
                .or_insert((1, idx));
            if !matches!(conv.kind, "test" | "chore" | "style") {
                primary_counts
                    .entry(conv.kind)
                    .and_modify(|(cnt, _)| *cnt += 1)
                    .or_insert((1, idx));
            }
        }
    }

    let pick_best = |map: &HashMap<&'static str, (usize, usize)>| -> Option<&'static str> {
        map.iter()
            .max_by(|(_, (c1, i1)), (_, (c2, i2))| c1.cmp(c2).then_with(|| i2.cmp(i1)))
            .map(|(&kind, _)| kind)
    };

    let dominant_type = pick_best(&primary_counts)
        .or_else(|| pick_best(&all_counts))
        .or_else(|| branch_conventional_type(branch_name))
        .unwrap_or_else(|| infer_branch_prefix(fallback_text, Some(task_prompt)));

    // Preserve scope if all commits that declare a scope agree on a single non-generic scope.
    let scopes: Vec<&'a str> = parsed
        .iter()
        .filter_map(|p| p.as_ref().and_then(|c| clean_scope(c.scope)))
        .collect();
    let shared_scope = if let Some(&first_scope) = scopes.first() {
        let all_match = scopes
            .iter()
            .all(|s| s.eq_ignore_ascii_case(first_scope));
        all_match.then_some(first_scope)
    } else {
        None
    };

    (dominant_type, shared_scope)
}

/// Synthesizes a concise, accurate, conventional-style PR title grounded in actual branch commits,
/// cleaned task/team intent, and changed files. Always preserves an explicit caller-provided title
/// (normalized to a single line without silently truncating).
pub fn synthesize_pr_title(ctx: &PrContentContext) -> String {
    if let Some(explicit) = ctx
        .explicit_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return collapse_single_line(explicit);
    }

    let meaningful_commits: Vec<&PrBranchCommit> = ctx
        .snapshot
        .commits
        .iter()
        .filter(|c| !is_low_signal_commit(&c.subject))
        .collect();

    let branch_type = branch_conventional_type(ctx.branch_name);
    let preferred_topic = preferred_task_or_team_topic(ctx);

    let raw_title = if meaningful_commits.len() == 1 {
        let commit = meaningful_commits[0];
        if let Some(conv) = parse_conventional_header(&commit.subject) {
            let cleaned_desc = clean_topic_label(conv.description);
            let scope = clean_scope(conv.scope);
            if !is_low_signal_topic(&cleaned_desc) {
                format_conventional_title(conv.kind, scope, &cleaned_desc)
            } else if let Some(topic) = preferred_topic.as_deref() {
                format_topic_with_default_kind(topic, conv.kind, scope)
            } else {
                format_conventional_title(conv.kind, scope, &cleaned_desc)
            }
        } else {
            let cleaned_subject = clean_topic_label(&commit.subject);
            let kind = branch_type.unwrap_or_else(|| {
                infer_branch_prefix(&cleaned_subject, Some(ctx.task_prompt))
            });
            if !is_low_signal_topic(&cleaned_subject) {
                format_conventional_title(kind, None, &cleaned_subject)
            } else if let Some(topic) = preferred_topic.as_deref() {
                format_topic_with_default_kind(topic, kind, None)
            } else {
                format_conventional_title(kind, None, &cleaned_subject)
            }
        }
    } else if meaningful_commits.len() > 1 {
        let fallback_text = preferred_topic
            .as_deref()
            .unwrap_or(ctx.task_title);
        let (dominant_type, shared_scope) = determine_dominant_type_and_scope(
            &meaningful_commits,
            ctx.branch_name,
            fallback_text,
            ctx.task_prompt,
        );

        let primary_commit = meaningful_commits
            .iter()
            .copied()
            .find(|c| {
                parse_conventional_header(&c.subject)
                    .map(|p| p.kind == dominant_type)
                    .unwrap_or(false)
            })
            .unwrap_or(meaningful_commits[0]);

        let use_topic = preferred_topic
            .as_deref()
            .filter(|t| t.chars().count() >= 6);

        if let Some(topic) = use_topic {
            format_topic_with_default_kind(topic, dominant_type, shared_scope)
        } else if let Some(conv) = parse_conventional_header(&primary_commit.subject) {
            let scope = clean_scope(conv.scope).or(shared_scope);
            format_conventional_title(conv.kind, scope, conv.description)
        } else {
            format_conventional_title(dominant_type, shared_scope, &primary_commit.subject)
        }
    } else {
        // 0 meaningful commits (e.g., dirty worktree prior to auto-commit)
        let topic_candidate = preferred_topic
            .or_else(|| extract_prompt_topic(ctx.task_prompt))
            .or_else(|| summarize_changed_files_for_title(&ctx.snapshot.files))
            .unwrap_or_else(|| ctx.branch_name.trim().to_string());

        let kind = branch_type.unwrap_or_else(|| {
            infer_branch_prefix(&topic_candidate, Some(ctx.task_prompt))
        });
        format_topic_with_default_kind(&topic_candidate, kind, None)
    };

    let final_title = cap_title_chars(&raw_title);
    if final_title.is_empty() {
        cap_title_chars(ctx.branch_name)
    } else {
        final_title
    }
}

/// Detects an unclosed Markdown fenced code block (` ``` ` or `~~~`) in `markdown` and returns
/// the matching closing fence string if one is needed.
fn find_unclosed_markdown_fence(markdown: &str) -> Option<String> {
    let mut open_fence: Option<(char, usize)> = None;
    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim_start();
        let fence_char = if trimmed.starts_with('`') {
            '`'
        } else if trimmed.starts_with('~') {
            '~'
        } else {
            continue;
        };
        let run_len = trimmed.chars().take_while(|&c| c == fence_char).count();
        if run_len < 3 {
            continue;
        }
        let rest = trimmed[run_len..].trim();
        match open_fence {
            None => {
                // Backtick info strings cannot contain backticks per CommonMark
                if fence_char == '`' && rest.contains('`') {
                    continue;
                }
                open_fence = Some((fence_char, run_len));
            }
            Some((open_ch, open_len)) => {
                if fence_char == open_ch && run_len >= open_len && rest.is_empty() {
                    open_fence = None;
                }
            }
        }
    }
    open_fence.map(|(ch, len)| std::iter::repeat_n(ch, len).collect())
}

fn cap_utf8_with_notice(text: &str, max_bytes: usize) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut out = trimmed.to_string();
    truncate_utf8_safely(&mut out, max_bytes);
    let mut out = out.trim_end().to_string();
    if let Some(closing_fence) = find_unclosed_markdown_fence(&out) {
        out.push('\n');
        out.push_str(&closing_fence);
    }
    format!("{}\n\n_(truncated)_", out)
}

/// Formats `text` as a CommonMark-compliant inline code span: collapses newlines without escaping
/// `|`, and picks a backtick fence strictly longer than any consecutive backtick run in `text`.
fn format_md_inline_code(text: &str) -> String {
    let single = collapse_single_line(text);
    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    for ch in single.chars() {
        if ch == '`' {
            cur_run += 1;
            max_run = max_run.max(cur_run);
        } else {
            cur_run = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    let needs_padding = single.starts_with('`')
        || single.ends_with('`')
        || (single.starts_with(' ') && single.ends_with(' ') && single.trim().len() < single.len());
    if needs_padding {
        format!("{} {} {}", fence, single, fence)
    } else {
        format!("{}{}{}", fence, single, fence)
    }
}

fn format_duration_ms(ms: i64) -> String {
    if ms < 0 {
        return "0ms".to_string();
    }
    if ms < 1_000 {
        format!("{}ms", ms)
    } else if ms < 60_000 {
        format!("{:.1}s", (ms as f64) / 1_000.0)
    } else {
        let secs = ms / 1_000;
        format!("{}m {}s", secs / 60, secs % 60)
    }
}

fn escape_md_table_cell(text: &str) -> String {
    text.replace('|', "\\|").replace('`', "\\`")
}

fn select_files_for_table(files: &[PrChangedFileStat]) -> (Vec<&PrChangedFileStat>, usize) {
    if files.len() <= MAX_PR_FILES_SHOWN {
        return (files.iter().collect(), 0);
    }
    let mut ranked: Vec<&PrChangedFileStat> = files.iter().collect();
    ranked.sort_by(|a, b| {
        let churn_a = a.additions + a.deletions;
        let churn_b = b.additions + b.deletions;
        churn_b.cmp(&churn_a).then_with(|| a.path.cmp(&b.path))
    });
    ranked.truncate(MAX_PR_FILES_SHOWN);
    ranked.sort_by(|a, b| a.path.cmp(&b.path));
    (ranked, files.len() - MAX_PR_FILES_SHOWN)
}

fn build_summary_section(ctx: &PrContentContext) -> String {
    let mut lines: Vec<String> = Vec::new();
    let stats_line = format!(
        "- **Scope**: `{}` → `{}` · **{} commit(s)** · **{} file(s)** (`+{}` / `-{}`)",
        ctx.branch_name.trim(),
        ctx.base_branch.trim(),
        ctx.snapshot.total_commits,
        ctx.snapshot.files.len(),
        ctx.snapshot.total_additions,
        ctx.snapshot.total_deletions,
    );

    if let Some(team) = ctx.team {
        let team_title = clean_topic_label(&team.title);
        if !team_title.is_empty() {
            lines.push(format!("- **Team**: {}", team_title));
        }
        let goal = collapse_single_line(&team.goal);
        if !goal.is_empty() && goal != team.title.trim() && goal != team_title {
            lines.push(format!("- **Goal**: {}", cap_title_chars(&goal)));
        }
        lines.push(stats_line);

        if let Some(summary) = ctx
            .task_final_summary
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let already_in_conclusion = !team.conclusion_markdown.trim().is_empty()
                && team.conclusion_markdown.contains(summary);
            if !already_in_conclusion {
                lines.push(String::new());
                lines.push(cap_utf8_with_notice(summary, MAX_TASK_SUMMARY_BYTES));
            }
        }
    } else {
        lines.push(stats_line);
        if let Some(summary) = ctx
            .task_final_summary
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            lines.push(String::new());
            lines.push(cap_utf8_with_notice(summary, MAX_TASK_SUMMARY_BYTES));
        } else {
            let cleaned = clean_topic_label(ctx.task_title);
            if !cleaned.is_empty() {
                lines.push(String::new());
                lines.push(cleaned);
            }
        }
    }

    format!("## Summary\n\n{}", lines.join("\n"))
}

fn build_team_conclusion_section(team: &PrTeamContext) -> Option<String> {
    let conclusion = team.conclusion_markdown.trim();
    if !conclusion.is_empty() {
        let attribution = match team.conclusion_source {
            TeamConclusionSource::ExplicitBoard if !team.conclusion_author.trim().is_empty() => {
                format!("_Conclusion by @{}_\n\n", team.conclusion_author.trim())
            }
            TeamConclusionSource::AutoSynthesized => {
                "_Auto-synthesized team conclusion_\n\n".to_string()
            }
            _ => String::new(),
        };
        let capped = cap_utf8_with_notice(conclusion, MAX_TEAM_CONCLUSION_BYTES);
        return Some(format!("## Team Conclusion\n\n{}{}", attribution, capped));
    }

    if !team.member_summaries.is_empty() {
        let mut items = Vec::new();
        for (member, summary) in &team.member_summaries {
            let s = summary.trim();
            if s.is_empty() {
                continue;
            }
            items.push(format!(
                "### @{}\n\n{}",
                member.trim(),
                cap_utf8_with_notice(s, 1_500)
            ));
        }
        if !items.is_empty() {
            return Some(format!("## Team Conclusion\n\n{}", items.join("\n\n")));
        }
    }

    None
}

fn build_changes_section(snapshot: &PrBranchSnapshot) -> Option<String> {
    if snapshot.files.is_empty() {
        return None;
    }

    let (shown, omitted) = select_files_for_table(&snapshot.files);
    let mut lines = vec![
        format!(
            "**{} file(s) changed** (`+{}` / `-{}`)",
            snapshot.files.len(),
            snapshot.total_additions,
            snapshot.total_deletions
        ),
        String::new(),
        "| Status | File | Changes |".to_string(),
        "| --- | --- | --- |".to_string(),
    ];

    for file in shown {
        let changes = if file.is_binary {
            "binary".to_string()
        } else {
            format!("`+{}` / `-{}`", file.additions, file.deletions)
        };
        lines.push(format!(
            "| `{}` | `{}` | {} |",
            escape_md_table_cell(&file.status),
            escape_md_table_cell(&file.path),
            changes
        ));
    }

    if omitted > 0 {
        lines.push(String::new());
        lines.push(format!("_... and {} more file(s) changed._", omitted));
    }

    Some(format!("## Changes\n\n{}", lines.join("\n")))
}

fn build_commits_section(snapshot: &PrBranchSnapshot) -> Option<String> {
    if snapshot.commits.is_empty() {
        return None;
    }

    let total = snapshot.total_commits.max(snapshot.commits.len());
    let include_body = snapshot.commits.len() <= 5;
    let shown_slice = if snapshot.commits.len() > MAX_PR_COMMITS_SHOWN {
        &snapshot.commits[snapshot.commits.len() - MAX_PR_COMMITS_SHOWN..]
    } else {
        &snapshot.commits[..]
    };
    let omitted = total.saturating_sub(shown_slice.len());

    let mut lines = Vec::new();
    if omitted > 0 {
        lines.push(format!("_... {} earlier commit(s) omitted._", omitted));
    }

    for commit in shown_slice {
        lines.push(format!("- `{}` {}", commit.short_sha, commit.subject));
        if include_body && !commit.body.trim().is_empty() {
            let excerpt_raw = commit
                .body
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(4)
                .collect::<Vec<_>>()
                .join(" ");
            if !excerpt_raw.is_empty() {
                let excerpt: String = if excerpt_raw.chars().count() > MAX_COMMIT_BODY_EXCERPT_CHARS
                {
                    let mut s: String = excerpt_raw
                        .chars()
                        .take(MAX_COMMIT_BODY_EXCERPT_CHARS - 1)
                        .collect();
                    s.push('…');
                    s
                } else {
                    excerpt_raw
                };
                lines.push(format!("  > {}", excerpt));
            }
        }
    }

    Some(format!("## Commits\n\n{}", lines.join("\n")))
}

fn build_verification_section(verification: Option<&PrVerificationSummary>) -> String {
    let Some(v) = verification else {
        return "## Verification\n\n- Not run (no verification receipt recorded for this task)."
            .to_string();
    };

    let status_label = if v.passed && v.is_fresh {
        "Passed (verified against current worktree tree)"
    } else if v.passed {
        "Passed (stale — working tree or verify command changed after verification)"
    } else {
        "Failed"
    };

    let mut lines = vec![
        format!("- **Status**: {}", status_label),
        format!("- **Command**: {}", format_md_inline_code(&v.command)),
        format!(
            "- **Result**: exit `{}` · `{}`",
            v.exit_code,
            format_duration_ms(v.duration_ms)
        ),
    ];

    let short_tree: String = v.worktree_tree_hash.chars().take(8).collect();
    let short_head: String = v.head_commit_sha.chars().take(8).collect();
    if !short_tree.is_empty() || !short_head.is_empty() {
        let mut refs = Vec::new();
        if !short_tree.is_empty() {
            refs.push(format!("tree `{}`", short_tree));
        }
        if !short_head.is_empty() {
            refs.push(format!("head `{}`", short_head));
        }
        lines.push(format!("- **Receipt Binding**: {}", refs.join(" · ")));
    }

    format!("## Verification\n\n{}", lines.join("\n"))
}

/// Synthesizes a structured, reviewer-ready PR Markdown body combining summary, team conclusion,
/// changed-file statistics, branch commit log, and deterministic verification receipt.
/// Always preserves an explicit caller-provided body.
pub fn synthesize_pr_body(ctx: &PrContentContext) -> String {
    if let Some(explicit) = ctx.explicit_body.map(str::trim).filter(|s| !s.is_empty()) {
        return explicit.to_string();
    }

    let mut sections = vec![build_summary_section(ctx)];
    if let Some(team) = ctx.team {
        if let Some(team_section) = build_team_conclusion_section(team) {
            sections.push(team_section);
        }
    }
    if let Some(changes_section) = build_changes_section(ctx.snapshot) {
        sections.push(changes_section);
    }
    if let Some(commits_section) = build_commits_section(ctx.snapshot) {
        sections.push(commits_section);
    }
    sections.push(build_verification_section(ctx.verification));

    let draft_note = if ctx.draft { " (Draft)" } else { "" };
    sections.push(format!(
        "---\n_Created via Baton{} · `{}` → `{}`_",
        draft_note,
        ctx.branch_name.trim(),
        ctx.base_branch.trim()
    ));

    let joined = sections.join("\n\n");
    cap_utf8_with_notice(&joined, MAX_PR_BODY_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_commit(sha: &str, subject: &str, body: &str) -> PrBranchCommit {
        PrBranchCommit {
            short_sha: sha.to_string(),
            subject: subject.to_string(),
            body: body.to_string(),
        }
    }

    fn sample_file(path: &str, status: &str, add: i64, del: i64) -> PrChangedFileStat {
        PrChangedFileStat {
            path: path.to_string(),
            status: status.to_string(),
            additions: add,
            deletions: del,
            is_binary: false,
        }
    }

    #[test]
    fn test_explicit_title_and_body_always_take_precedence() {
        let snapshot = PrBranchSnapshot {
            commits: vec![sample_commit("abc1234", "feat(pr): something else", "")],
            total_commits: 1,
            files: vec![sample_file("src/a.rs", "M", 10, 2)],
            total_additions: 10,
            total_deletions: 2,
        };
        let ctx = PrContentContext {
            explicit_title: Some("  Custom UI Title \n "),
            explicit_body: Some("Custom PR body"),
            task_title: "Short task",
            task_prompt: "prompt",
            task_final_summary: Some("summary"),
            branch_name: "feat/demo-1234",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &snapshot,
            verification: None,
        };

        assert_eq!(synthesize_pr_title(&ctx), "Custom UI Title");
        assert_eq!(synthesize_pr_body(&ctx), "Custom PR body");
    }

    #[test]
    fn test_single_meaningful_commit_drives_pr_title_over_short_task_title() {
        let snapshot = PrBranchSnapshot {
            commits: vec![sample_commit(
                "1a2b3c4",
                "feat(pr): synthesize structured PR title and body from git context",
                "",
            )],
            total_commits: 1,
            files: vec![sample_file("crates/agent-teams-core/src/services/pr_content.rs", "A", 180, 0)],
            total_additions: 180,
            total_deletions: 0,
        };
        let ctx = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "优化 PR",
            task_prompt: "优化 PR 标题",
            task_final_summary: Some("已完成"),
            branch_name: "refactor/pr-c337",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &snapshot,
            verification: None,
        };

        assert_eq!(
            synthesize_pr_title(&ctx),
            "feat(pr): synthesize structured PR title and body from git context"
        );
    }

    #[test]
    fn test_multi_commit_team_cleans_team_suffix_and_preserves_shared_scope() {
        let snapshot = PrBranchSnapshot {
            commits: vec![
                sample_commit("1111111", "feat(pr): collect git commits and diff stats", ""),
                sample_commit("2222222", "feat(pr): build structured PR body", ""),
                sample_commit("3333333", "test(pr): add PR synthesis unit tests", ""),
            ],
            total_commits: 3,
            files: vec![
                sample_file("crates/agent-teams-core/src/git/pr.rs", "M", 120, 4),
                sample_file("crates/agent-teams-core/src/services/pr_content.rs", "A", 260, 0),
            ],
            total_additions: 380,
            total_deletions: 4,
        };
        let team = PrTeamContext {
            title: "优化自动创建 PR 标题与正文生成写审小队".to_string(),
            goal: "优化自动创建 PR 标题与正文生成写审小队".to_string(),
            conclusion_markdown: "### 审查结论\n\n所有门禁已通过，无阻断风险。".to_string(),
            conclusion_source: TeamConclusionSource::ExplicitBoard,
            conclusion_author: "reviewer".to_string(),
            member_summaries: vec![],
        };
        let verification = PrVerificationSummary {
            passed: true,
            is_fresh: true,
            command: "cargo test --workspace".to_string(),
            exit_code: 0,
            duration_ms: 12_450,
            head_commit_sha: "3333333444444444555555556666666677777777".to_string(),
            worktree_tree_hash: "aaaaaaaabbbbbbbbccccccccddddddddeeeeeeee".to_string(),
        };
        let ctx = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "coder",
            task_prompt: "实现 PR 优化",
            task_final_summary: Some("已完成 PR 标题与正文优化并提交审查。"),
            branch_name: "refactor/pr-c337",
            base_branch: "main",
            draft: true,
            team: Some(&team),
            snapshot: &snapshot,
            verification: Some(&verification),
        };

        let title = synthesize_pr_title(&ctx);
        assert_eq!(title, "feat(pr): 优化自动创建 PR 标题与正文生成");
        assert!(!title.contains("写审小队"));

        let body = synthesize_pr_body(&ctx);
        assert!(body.contains("## Summary"));
        assert!(body.contains("优化自动创建 PR 标题与正文生成"));
        assert!(body.contains("已完成 PR 标题与正文优化并提交审查。"));
        assert!(body.contains("## Team Conclusion"));
        assert!(body.contains("_Conclusion by @reviewer_"));
        assert!(body.contains("所有门禁已通过，无阻断风险。"));
        assert!(body.contains("## Changes"));
        assert!(body.contains("| `A` | `crates/agent-teams-core/src/services/pr_content.rs` | `+260` / `-0` |"));
        assert!(body.contains("## Commits"));
        assert!(body.contains("- `1111111` feat(pr): collect git commits and diff stats"));
        assert!(body.contains("## Verification"));
        assert!(body.contains("Passed (verified against current worktree tree)"));
        assert!(body.contains("`cargo test --workspace`"));
        assert!(body.contains("`12.4s`") || body.contains("`12.5s`"));
        assert!(body.contains("tree `aaaaaaaa`"));
        assert!(body.contains("head `33333334`"));
    }

    #[test]
    fn test_multi_commit_generic_task_title_falls_back_to_primary_commit() {
        let snapshot = PrBranchSnapshot {
            commits: vec![
                sample_commit("aaaa111", "wip", ""),
                sample_commit(
                    "bbbb222",
                    "fix(auth): refresh expired oauth tokens before retry",
                    "",
                ),
                sample_commit("cccc333", "test(auth): cover oauth expiry", ""),
            ],
            total_commits: 3,
            files: vec![sample_file("src/auth.rs", "M", 22, 8)],
            total_additions: 22,
            total_deletions: 8,
        };
        let ctx = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "修复登录",
            task_prompt: "fix oauth",
            task_final_summary: None,
            branch_name: "fix/oauth-1234",
            base_branch: "main",
            draft: false,
            team: None,
            snapshot: &snapshot,
            verification: None,
        };

        assert_eq!(
            synthesize_pr_title(&ctx),
            "fix(auth): refresh expired oauth tokens before retry"
        );
    }

    #[test]
    fn test_zero_commits_dirty_worktree_falls_back_to_cleaned_topic_or_files() {
        let snapshot = PrBranchSnapshot {
            commits: vec![],
            total_commits: 0,
            files: vec![
                sample_file("crates/agent-teams-core/src/services/delivery_service.rs", "M", 15, 3),
                sample_file("crates/agent-teams-core/src/git/pr.rs", "M", 40, 2),
            ],
            total_additions: 55,
            total_deletions: 5,
        };

        let ctx_named = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "重构权限解析逻辑",
            task_prompt: "refactor auth",
            task_final_summary: None,
            branch_name: "refactor/auth-ab12",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &snapshot,
            verification: None,
        };
        assert_eq!(synthesize_pr_title(&ctx_named), "refactor: 重构权限解析逻辑");

        let ctx_generic = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "coder",
            task_prompt: "[工作区写边界保护]\n<TEAM_COLLABORATION_CONTEXT>\nignored\n</TEAM_COLLABORATION_CONTEXT>",
            task_final_summary: None,
            branch_name: "feat/item-9999",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &snapshot,
            verification: None,
        };
        assert_eq!(
            synthesize_pr_title(&ctx_generic),
            "feat: update delivery_service.rs and 1 files"
        );
    }

    #[test]
    fn test_body_deduplicates_task_summary_already_inside_team_conclusion_and_caps_large_file_list()
    {
        let mut files = Vec::new();
        for i in 0..35 {
            files.push(sample_file(&format!("src/file_{:02}.rs", i), "M", i + 1, 1));
        }
        let snapshot = PrBranchSnapshot {
            commits: vec![sample_commit("1234567", "refactor: bulk cleanup", "Detailed rationale line.")],
            total_commits: 1,
            files,
            total_additions: 630,
            total_deletions: 35,
        };
        let team = PrTeamContext {
            title: "批量清理小队".to_string(),
            goal: "清理冗余模块".to_string(),
            conclusion_markdown: "### 结项结论\n\n已完成全部模块清理与回归测试。".to_string(),
            conclusion_source: TeamConclusionSource::AutoSynthesized,
            conclusion_author: "system".to_string(),
            member_summaries: vec![],
        };
        let ctx = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "批量清理",
            task_prompt: "cleanup",
            task_final_summary: Some("已完成全部模块清理与回归测试。"),
            branch_name: "refactor/cleanup-aaaa",
            base_branch: "main",
            draft: true,
            team: Some(&team),
            snapshot: &snapshot,
            verification: Some(&PrVerificationSummary {
                passed: true,
                is_fresh: false,
                command: "pnpm test".to_string(),
                exit_code: 0,
                duration_ms: 850,
                head_commit_sha: "12345678".to_string(),
                worktree_tree_hash: "87654321".to_string(),
            }),
        };

        let body = synthesize_pr_body(&ctx);
        // Task summary should appear once (in Team Conclusion), not duplicated in Summary
        assert_eq!(body.matches("已完成全部模块清理与回归测试。").count(), 1);
        assert!(body.contains("_... and 5 more file(s) changed._"));
        assert!(body.contains("> Detailed rationale line."));
        assert!(body.contains("Passed (stale — working tree or verify command changed after verification)"));
        assert!(body.contains("`850ms`"));
    }

    #[test]
    fn test_verification_inline_code_preserves_pipes_and_handles_backticks_and_newlines() {
        let snapshot = PrBranchSnapshot::default();
        let verification = PrVerificationSummary {
            passed: true,
            is_fresh: true,
            command: "pnpm test | tail -n 20\necho `git rev-parse HEAD`".to_string(),
            exit_code: 0,
            duration_ms: 420,
            head_commit_sha: "abcdef12".to_string(),
            worktree_tree_hash: "12345678".to_string(),
        };
        let ctx = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "Verify command formatting",
            task_prompt: "test",
            task_final_summary: None,
            branch_name: "test/verify-fmt",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &snapshot,
            verification: Some(&verification),
        };

        let body = synthesize_pr_body(&ctx);
        // Pipe must remain unescaped inside inline code; backticks must trigger double-backtick fence
        assert!(body.contains(
            "- **Command**: `` pnpm test | tail -n 20 echo `git rev-parse HEAD` ``"
        ));
        assert!(!body.contains("\\|"));
    }

    #[test]
    fn test_review_edge_cases_explicit_long_title_agent_scope_single_commit_fallback_and_fence_closure()
    {
        // 1. Long explicit title is normalized to single line without 96-char silent truncation
        let long_explicit = format!("feat(pr): {} end", "detailed-title-segment ".repeat(6));
        let empty_snap = PrBranchSnapshot::default();
        let ctx_explicit = PrContentContext {
            explicit_title: Some(&long_explicit),
            explicit_body: None,
            task_title: "short",
            task_prompt: "",
            task_final_summary: None,
            branch_name: "feat/x",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &empty_snap,
            verification: None,
        };
        let resolved_explicit = synthesize_pr_title(&ctx_explicit);
        assert!(resolved_explicit.ends_with("end"));
        assert!(resolved_explicit.chars().count() > MAX_PR_TITLE_CHARS);

        // 2. Multi-commit fallback to primary_commit strips generic `(agent)` scope
        let multi_agent_snap = PrBranchSnapshot {
            commits: vec![
                sample_commit("1111111", "feat(agent): enrich draft PR body generation", ""),
                sample_commit("2222222", "test(agent): cover draft PR body generation", ""),
            ],
            total_commits: 2,
            files: vec![],
            total_additions: 0,
            total_deletions: 0,
        };
        let ctx_multi_agent = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "优化",
            task_prompt: "",
            task_final_summary: None,
            branch_name: "feat/pr-1",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &multi_agent_snap,
            verification: None,
        };
        assert_eq!(
            synthesize_pr_title(&ctx_multi_agent),
            "feat: enrich draft PR body generation"
        );

        // 3. Single commit with low-signal conventional desc + conventionally-prefixed topic -> no double prefix
        let low_conv_snap = PrBranchSnapshot {
            commits: vec![sample_commit("aaaa111", "feat: wip", "")],
            total_commits: 1,
            files: vec![],
            total_additions: 0,
            total_deletions: 0,
        };
        let ctx_low_conv = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "fix(auth): refresh expired oauth tokens",
            task_prompt: "",
            task_final_summary: None,
            branch_name: "fix/oauth-1",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &low_conv_snap,
            verification: None,
        };
        assert_eq!(
            synthesize_pr_title(&ctx_low_conv),
            "fix(auth): refresh expired oauth tokens"
        );

        // 4. Single commit with low-signal non-conventional subject falls back to preferred topic
        let low_plain_snap = PrBranchSnapshot {
            commits: vec![sample_commit("bbbb222", "修复", "")],
            total_commits: 1,
            files: vec![],
            total_additions: 0,
            total_deletions: 0,
        };
        let ctx_low_plain = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "修复自动创建 PR 正文截断逻辑",
            task_prompt: "",
            task_final_summary: None,
            branch_name: "fix/pr-trunc",
            base_branch: "main",
            draft: true,
            team: None,
            snapshot: &low_plain_snap,
            verification: None,
        };
        assert_eq!(
            synthesize_pr_title(&ctx_low_plain),
            "fix: 修复自动创建 PR 正文截断逻辑"
        );

        // 5. Truncating Markdown inside an open fenced code block closes the fence cleanly
        let long_code_block = format!(
            "Intro\n\n```rust\n{}\n```\n",
            "let x = 1;\n".repeat(1200)
        );
        let team = PrTeamContext {
            title: "代码围栏截断测试小队".to_string(),
            goal: String::new(),
            conclusion_markdown: long_code_block,
            conclusion_source: TeamConclusionSource::ExplicitBoard,
            conclusion_author: "reviewer".to_string(),
            member_summaries: vec![],
        };
        let snap_with_file = PrBranchSnapshot {
            commits: vec![sample_commit("cccc333", "fix(pr): close fences on truncation", "")],
            total_commits: 1,
            files: vec![sample_file("src/pr.rs", "M", 10, 2)],
            total_additions: 10,
            total_deletions: 2,
        };
        let ctx_fence = PrContentContext {
            explicit_title: None,
            explicit_body: None,
            task_title: "Fence test",
            task_prompt: "",
            task_final_summary: None,
            branch_name: "fix/fence",
            base_branch: "main",
            draft: true,
            team: Some(&team),
            snapshot: &snap_with_file,
            verification: None,
        };
        let body = synthesize_pr_body(&ctx_fence);
        let changes_idx = body.find("## Changes").expect("Changes section must exist");
        let before_changes = &body[..changes_idx];
        assert!(
            find_unclosed_markdown_fence(before_changes).is_none(),
            "truncated Team Conclusion must close open code fences before ## Changes"
        );
        assert!(before_changes.contains("_(truncated)_"));
    }
}
