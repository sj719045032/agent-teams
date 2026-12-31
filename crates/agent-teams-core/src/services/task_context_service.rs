//! Automated upstream task/team context materialization & transient handoff injection
//! (`AGENTS.md §1.1, §1.3, §1.5, §1.8`).
//!
//! Responsibilities:
//! 1. Persist complete task/team outputs as atomic read-only Markdown files under
//!    `db.task_outputs_root()` (`~/.baton/task-outputs/` in production, isolated per test DB).
//! 2. Lazily rebuild missing/stale output files from SQLite (`final_summary` + `task_events` /
//!    `team.conclusion_markdown`) for historical tasks or cleaned files.
//! 3. Validate and resolve explicit `context_from_task_ids` (supporting full/prefix task IDs and
//!    `team:<team_id>` references) with Fail-Fast rejection of still-running upstreams.
//! 4. Dynamically assemble bounded `<UPSTREAM_HANDOFF>` prompt blocks at CLI cold-launch time
//!    (water-filling total budget + Markdown outline/head-tail smart excerpt + read-only artifact
//!    path) without ever polluting persisted `tasks.prompt` or `task_events`.

use crate::db::Database;
use crate::git;
use crate::logging;
use crate::models::{ContextSourceKind, ContextSourceRef, Task, TaskStatus, Team, TeamStatus};
use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

/// Maximum number of explicit/combined upstream context sources accepted per downstream task.
pub const MAX_CONTEXT_SOURCES: usize = 8;
/// Global character budget across all inline upstream summaries inside `<UPSTREAM_HANDOFF>`.
pub const TOTAL_HANDOFF_BUDGET_CHARS: usize = 6_000;
/// Maximum inline summary characters allocated to a single upstream source.
pub const PER_TASK_MAX_SUMMARY_CHARS: usize = 2_400;
/// Minimum guaranteed inline summary characters per upstream source (`8 * 600 = 4800 <= 6000`).
pub const PER_TASK_MIN_SUMMARY_CHARS: usize = 600;
/// Maximum changed file paths listed inline per upstream source (full list lives in the artifact).
pub const MAX_FILES_LISTED: usize = 20;
/// Hard cap on a single materialized artifact file (512 KiB) to guard against runaway logs.
const MAX_ARTIFACT_FILE_BYTES: usize = 512 * 1024;

/// Transient handoff bundle injected right before launching a worker CLI process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpstreamContextInjection {
    pub handoff_block: String,
    pub extra_read_only_dirs: Vec<String>,
    pub source_count: usize,
}

/// Validated upstream context reference with human-readable label for clean domain events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedContextRef {
    pub reference: ContextSourceRef,
    pub title: String,
}

#[derive(Debug, Clone)]
struct ContextSourceSnapshot {
    source_kind: ContextSourceKind,
    source_id: String,
    title: String,
    status_label: String,
    branch_name: Option<String>,
    diff_files_count: i64,
    diff_additions: i64,
    diff_deletions: i64,
    changed_files: Vec<String>,
    summary_text: String,
    full_output_path: Option<String>,
    full_output_chars: usize,
}

/// Independent domain service owning upstream artifact materialization and transient
/// `<UPSTREAM_HANDOFF>` prompt assembly.
pub struct TaskContextService {
    db: Arc<Database>,
}

impl TaskContextService {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn outputs_root(&self) -> &Path {
        self.db.task_outputs_root()
    }

    /// Deterministic artifact path for a task's materialized Markdown report.
    pub fn task_output_path(&self, task_id: &str) -> PathBuf {
        self.outputs_root()
            .join(format!("{}.md", sanitize_artifact_stem(task_id)))
    }

    /// Deterministic artifact path for a team's materialized Markdown conclusion.
    pub fn team_output_path(&self, team_id: &str) -> PathBuf {
        self.outputs_root()
            .join(format!("team-{}.md", sanitize_artifact_stem(team_id)))
    }

    /// Resolves and validates raw `context_from_task_ids` tokens (supporting full/prefix task IDs
    /// and `"team:<team_id_or_prefix>"`), enforcing `MAX_CONTEXT_SOURCES`, deduplication,
    /// self-reference rejection, and Fail-Fast rejection of still-running/pending upstreams.
    pub fn resolve_and_validate_context_refs(
        &self,
        raw_refs: &[String],
        self_task_id: Option<&str>,
    ) -> Result<Vec<ResolvedContextRef>> {
        let mut resolved: Vec<ResolvedContextRef> = Vec::new();
        let mut seen: HashSet<ContextSourceRef> = HashSet::new();

        for raw in raw_refs {
            let Some((kind, raw_id)) = ContextSourceRef::parse_raw(raw) else {
                continue;
            };
            match kind {
                ContextSourceKind::Task => {
                    let full_id = self.resolve_task_id(&raw_id)?;
                    if self_task_id.is_some_and(|sid| sid == full_id) {
                        return Err(anyhow!("任务不能引用自身作为前序上下文: {}", full_id));
                    }
                    let key = ContextSourceRef::task(full_id.clone());
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let task = self
                        .db
                        .get_task(&full_id)?
                        .ok_or_else(|| anyhow!("前序上下文任务不存在: {}", full_id))?;
                    self.validate_task_as_context_source(&task)?;
                    resolved.push(ResolvedContextRef {
                        reference: key,
                        title: task.title,
                    });
                }
                ContextSourceKind::Team => {
                    let full_id = self.resolve_team_id(&raw_id)?;
                    let key = ContextSourceRef::team(full_id.clone());
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let team = self
                        .db
                        .get_team(&full_id)?
                        .ok_or_else(|| anyhow!("前序上下文小队不存在: {}", full_id))?;
                    self.validate_team_as_context_source(&team)?;
                    resolved.push(ResolvedContextRef {
                        reference: key,
                        title: team.title,
                    });
                }
            }
        }

        if resolved.len() > MAX_CONTEXT_SOURCES {
            return Err(anyhow!(
                "单次最多关联 {} 个前序上下文来源（当前 {} 个），请精简后重试",
                MAX_CONTEXT_SOURCES,
                resolved.len()
            ));
        }

        Ok(resolved)
    }

    /// Resolves and validates raw external `depends_on` task IDs (full or >=6-char unique prefix).
    pub fn resolve_and_validate_depends_on_ids(
        &self,
        raw_deps: &[String],
    ) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for raw in raw_deps {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let full_id = self.resolve_task_id(trimmed)?;
            if seen.insert(full_id.clone()) {
                out.push(full_id);
            }
        }
        if out.len() > MAX_CONTEXT_SOURCES {
            return Err(anyhow!(
                "单次最多关联 {} 个前置依赖任务（当前 {} 个），请精简后重试",
                MAX_CONTEXT_SOURCES,
                out.len()
            ));
        }
        Ok(out)
    }

    fn validate_task_as_context_source(&self, task: &Task) -> Result<()> {
        let short_id: String = task.id.chars().take(8).collect();
        if task.is_live() || task.has_status(TaskStatus::Standby) {
            return Err(anyhow!(
                "前序任务「{}」({}) 尚未完成（当前状态：{}），无法通过 context_from_task_ids 直接引用；如需等待其完成后自动执行并透传上下文，请改用 depends_on",
                task.title,
                short_id,
                task.status
            ));
        }
        if task
            .status_enum()
            .is_some_and(TaskStatus::is_stopped_or_error)
        {
            let has_summary = task
                .final_summary
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            let has_reply = !has_summary && self.has_any_agent_response_event(&task.id);
            let has_diff = task.diff_files_count > 0;
            if !has_summary && !has_reply && !has_diff {
                return Err(anyhow!(
                    "前序任务「{}」({}) 状态为 {} 且尚未产出有效结论或代码改动，无法作为上下文引用",
                    task.title,
                    short_id,
                    task.status
                ));
            }
        }
        Ok(())
    }

    fn validate_team_as_context_source(&self, team: &Team) -> Result<()> {
        let short_id: String = team.id.chars().take(8).collect();
        if team.is_active() && team.conclusion_markdown.trim().is_empty() {
            let members = self.db.list_tasks_for_team(&team.id).unwrap_or_default();
            let any_done_with_output = members.iter().any(|m| {
                m.has_status(TaskStatus::Done)
                    && m.final_summary
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|s| !s.is_empty())
            });
            if !any_done_with_output {
                return Err(anyhow!(
                    "前序协作小队「{}」({}) 仍在执行中且尚未产出结项结论，请待其收敛后再引用",
                    team.title,
                    short_id
                ));
            }
        }
        Ok(())
    }

    /// Atomically materializes (or refreshes) the full Markdown artifact for `task`.
    /// Returns `Ok(None)` if the task has neither summary/response text nor code diffs yet.
    pub fn materialize_task_output(&self, task: &Task) -> Result<Option<PathBuf>> {
        let baseline = self
            .db
            .get_task_workspace_baseline(&task.id)
            .ok()
            .flatten();
        let (changed_files, diff_files_count, diff_additions, diff_deletions) =
            collect_task_changed_files(task, baseline.as_ref());

        let responses = self.collect_task_agent_responses(&task.id);
        let latest_summary = task
            .final_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| responses.last().cloned())
            .unwrap_or_default();

        if latest_summary.is_empty() && changed_files.is_empty() && diff_files_count == 0 {
            return Ok(None);
        }

        let branch = task
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("(direct / none)");

        let mut doc = String::new();
        doc.push_str(&format!("# Task Output: {}\n\n", task.title.trim()));
        doc.push_str(&format!("- **Task ID**: `{}`\n", task.id));
        doc.push_str(&format!("- **Project**: {}\n", task.project_name.trim()));
        doc.push_str(&format!("- **Status**: {}\n", task.status.trim()));
        doc.push_str(&format!("- **Provider**: {}\n", task.provider.trim()));
        doc.push_str(&format!("- **Branch**: `{}`\n", branch));
        doc.push_str(&format!("- **Updated At (ms)**: {}\n", task.updated_at));
        doc.push_str(&format!(
            "- **Diff Stats**: {} files changed, +{} / -{}\n\n",
            diff_files_count, diff_additions, diff_deletions
        ));

        if !changed_files.is_empty() {
            doc.push_str("## Changed Files\n\n");
            for f in &changed_files {
                doc.push_str(&format!("- `{}`\n", f));
            }
            doc.push('\n');
        }

        doc.push_str("## Latest Conclusion\n\n");
        if latest_summary.is_empty() {
            doc.push_str("(no final summary recorded)\n");
        } else {
            doc.push_str(&latest_summary);
            if !latest_summary.ends_with('\n') {
                doc.push('\n');
            }
        }

        // Preserve earlier turn responses in an appendix so follow-up turns never lose earlier research.
        let prior_turns: Vec<&String> = responses
            .iter()
            .filter(|r| r.trim() != latest_summary.trim())
            .collect();
        if !prior_turns.is_empty() {
            doc.push_str("\n## Prior Turns (Archived)\n\n");
            for (idx, turn) in prior_turns.iter().enumerate() {
                doc.push_str(&format!("### Turn #{}\n\n{}\n\n", idx + 1, turn.trim()));
            }
        }

        let bounded = cap_utf8_bytes(&doc, MAX_ARTIFACT_FILE_BYTES);
        let path = self.task_output_path(&task.id);
        atomic_write_file(&path, &bounded)?;
        Ok(Some(path))
    }

    /// Atomically materializes (or refreshes) the full Markdown conclusion artifact for `team_id`.
    pub fn materialize_team_output(&self, team_id: &str) -> Result<Option<PathBuf>> {
        let Some(team) = self.db.get_team(team_id)? else {
            return Ok(None);
        };
        let members = self.db.list_tasks_for_team(team_id).unwrap_or_default();
        let body = self.resolve_team_conclusion_body(&team, &members);
        if body.is_empty() {
            return Ok(None);
        }

        let mut doc = String::new();
        doc.push_str(&format!("# Team Output: {}\n\n", team.title.trim()));
        doc.push_str(&format!("- **Team ID**: `{}`\n", team.id));
        doc.push_str(&format!("- **Status**: {}\n", team.status.trim()));
        if !team.goal.trim().is_empty() {
            doc.push_str(&format!("- **Goal**: {}\n", team.goal.trim()));
        }
        doc.push_str(&format!("- **Updated At (ms)**: {}\n\n", team.updated_at));

        if !members.is_empty() {
            doc.push_str("## Members\n\n");
            for m in &members {
                let role = if m.member_name.trim().is_empty() {
                    m.title.as_str()
                } else {
                    m.member_name.as_str()
                };
                doc.push_str(&format!(
                    "- @{} (`{}` | {} | {})\n",
                    role, m.provider, m.project_name, m.status
                ));
            }
            doc.push('\n');
        }

        doc.push_str("## Team Conclusion\n\n");
        doc.push_str(&body);
        if !body.ends_with('\n') {
            doc.push('\n');
        }

        let bounded = cap_utf8_bytes(&doc, MAX_ARTIFACT_FILE_BYTES);
        let path = self.team_output_path(&team.id);
        atomic_write_file(&path, &bounded)?;
        Ok(Some(path))
    }

    /// Ensures the on-disk artifact file for `task` exists and matches `task.updated_at`,
    /// lazily rebuilding it from SQLite if missing or stale.
    pub fn ensure_task_output_file(&self, task: &Task) -> Option<PathBuf> {
        let path = self.task_output_path(&task.id);
        if artifact_header_matches_updated_at(&path, task.updated_at) {
            return Some(path);
        }
        match self.materialize_task_output(task) {
            Ok(opt) => opt,
            Err(e) => {
                logging::warn(
                    "context",
                    &format!("物化任务 {} 输出产物文件失败: {}", task.id, e),
                );
                None
            }
        }
    }

    /// Ensures the on-disk artifact file for `team` exists and matches `team.updated_at`.
    pub fn ensure_team_output_file(&self, team: &Team) -> Option<PathBuf> {
        let path = self.team_output_path(&team.id);
        if artifact_header_matches_updated_at(&path, team.updated_at) {
            return Some(path);
        }
        match self.materialize_team_output(&team.id) {
            Ok(opt) => opt,
            Err(e) => {
                logging::warn(
                    "context",
                    &format!("物化小队 {} 结论产物文件失败: {}", team.id, e),
                );
                None
            }
        }
    }

    /// Best-effort cleanup of a deleted task's materialized output artifact.
    pub fn delete_task_output(&self, task_id: &str) {
        let path = self.task_output_path(task_id);
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                logging::warn(
                    "context",
                    &format!("清理任务 {} 产物文件失败: {}", task_id, e),
                );
            }
        }
    }

    /// Best-effort cleanup of a deleted team's materialized conclusion artifact.
    pub fn delete_team_output(&self, team_id: &str) {
        let path = self.team_output_path(team_id);
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                logging::warn(
                    "context",
                    &format!("清理小队 {} 产物文件失败: {}", team_id, e),
                );
            }
        }
    }

    /// Builds the transient `<UPSTREAM_HANDOFF>` prompt block and read-only `extra_dirs`
    /// for `task_id` by combining persisted `task_dependencies` and `task_context_refs`
    /// (ordered & deduplicated). Intended to run right before CLI cold launch (`Events != Prompts`).
    pub fn build_transient_handoff_for_task(
        &self,
        task_id: &str,
    ) -> Option<UpstreamContextInjection> {
        let combined = self.collect_combined_context_refs(task_id);
        if combined.is_empty() {
            return None;
        }

        let mut snapshots = Vec::new();
        let mut has_any_artifact_file = false;

        for src in combined.into_iter().take(MAX_CONTEXT_SOURCES) {
            match src.kind {
                ContextSourceKind::Task => {
                    let Ok(Some(up)) = self.db.get_task(&src.id) else {
                        continue;
                    };
                    if let Some(snap) = self.build_task_snapshot(&up) {
                        if snap.full_output_path.is_some() {
                            has_any_artifact_file = true;
                        }
                        snapshots.push(snap);
                    }
                }
                ContextSourceKind::Team => {
                    let Ok(Some(team)) = self.db.get_team(&src.id) else {
                        continue;
                    };
                    if let Some(snap) = self.build_team_snapshot(&team) {
                        if snap.full_output_path.is_some() {
                            has_any_artifact_file = true;
                        }
                        snapshots.push(snap);
                    }
                }
            }
        }

        if snapshots.is_empty() {
            return None;
        }

        let handoff_block = render_upstream_handoff_block(&snapshots);
        if handoff_block.is_empty() {
            return None;
        }

        let mut extra_read_only_dirs = Vec::new();
        if has_any_artifact_file {
            let root = self.outputs_root();
            if root.exists() {
                extra_read_only_dirs.push(root.to_string_lossy().to_string());
            }
        }

        Some(UpstreamContextInjection {
            handoff_block,
            extra_read_only_dirs,
            source_count: snapshots.len(),
        })
    }

    fn collect_combined_context_refs(&self, task_id: &str) -> Vec<ContextSourceRef> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        if let Ok(deps) = self.db.list_task_dependency_ids(task_id) {
            for dep_id in deps {
                let r = ContextSourceRef::task(dep_id);
                if seen.insert(r.clone()) {
                    out.push(r);
                }
            }
        }
        if let Ok(refs) = self.db.list_task_context_refs(task_id) {
            for r in refs {
                if seen.insert(r.clone()) {
                    out.push(r);
                }
            }
        }
        out
    }

    fn build_task_snapshot(&self, up: &Task) -> Option<ContextSourceSnapshot> {
        let baseline = self
            .db
            .get_task_workspace_baseline(&up.id)
            .ok()
            .flatten();
        let (changed_files, diff_files_count, diff_additions, diff_deletions) =
            collect_task_changed_files(up, baseline.as_ref());

        let summary_text = up
            .final_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.collect_task_agent_responses(&up.id).pop())
            .unwrap_or_default();

        let full_output_path = self
            .ensure_task_output_file(up)
            .map(|p| p.to_string_lossy().to_string());
        let full_output_chars = summary_text.chars().count();

        let status_label = match up.status_enum() {
            Some(TaskStatus::Stopped) => "stopped (partial output)".to_string(),
            Some(TaskStatus::Error) => "error (partial output)".to_string(),
            _ => up.status.trim().to_string(),
        };

        Some(ContextSourceSnapshot {
            source_kind: ContextSourceKind::Task,
            source_id: up.id.clone(),
            title: up.title.clone(),
            status_label,
            branch_name: up.branch_name.clone(),
            diff_files_count,
            diff_additions,
            diff_deletions,
            changed_files,
            summary_text,
            full_output_path,
            full_output_chars,
        })
    }

    fn build_team_snapshot(&self, team: &Team) -> Option<ContextSourceSnapshot> {
        let members = self.db.list_tasks_for_team(&team.id).unwrap_or_default();
        let summary_text = self.resolve_team_conclusion_body(team, &members);
        let full_output_path = self
            .ensure_team_output_file(team)
            .map(|p| p.to_string_lossy().to_string());
        let full_output_chars = summary_text.chars().count();

        let status_label = match team.status_enum() {
            Some(TeamStatus::Paused) => "paused (partial output)".to_string(),
            _ => team.status.trim().to_string(),
        };

        Some(ContextSourceSnapshot {
            source_kind: ContextSourceKind::Team,
            source_id: team.id.clone(),
            title: team.title.clone(),
            status_label,
            branch_name: None,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            changed_files: Vec::new(),
            summary_text,
            full_output_path,
            full_output_chars,
        })
    }

    fn resolve_team_conclusion_body(&self, team: &Team, members: &[Task]) -> String {
        let explicit = team.conclusion_markdown.trim();
        if !explicit.is_empty() {
            return explicit.to_string();
        }
        let mut parts = Vec::new();
        for m in members {
            if let Some(summary) = m
                .final_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let role = if m.member_name.trim().is_empty() {
                    m.title.as_str()
                } else {
                    m.member_name.as_str()
                };
                parts.push(format!("### @{}\n\n{}", role, summary));
            }
        }
        parts.join("\n\n")
    }

    fn collect_task_agent_responses(&self, task_id: &str) -> Vec<String> {
        let Ok(events) = self.db.list_task_events(task_id, 200) else {
            return Vec::new();
        };
        let mut responses = Vec::new();
        for ev in events {
            if ev.step_type.as_deref() == Some("agent_response") {
                let trimmed = ev.content.trim();
                if !trimmed.is_empty() && responses.last().map(String::as_str) != Some(trimmed) {
                    responses.push(trimmed.to_string());
                }
            }
        }
        responses
    }

    fn has_any_agent_response_event(&self, task_id: &str) -> bool {
        self.db
            .list_task_events(task_id, 50)
            .ok()
            .is_some_and(|events| {
                events.iter().any(|ev| {
                    ev.step_type.as_deref() == Some("agent_response")
                        && !ev.content.trim().is_empty()
                })
            })
    }

    fn resolve_task_id(&self, id_or_prefix: &str) -> Result<String> {
        let q = id_or_prefix.trim();
        if q.is_empty() {
            return Err(anyhow!("task_id 不能为空"));
        }
        if let Some(t) = self.db.get_task(q)? {
            return Ok(t.id);
        }
        if q.len() < 6 {
            return Err(anyhow!(
                "task_id 前缀过短（至少需要 6 个字符或完整 ID）: {}",
                q
            ));
        }
        let matches: Vec<String> = self
            .db
            .list_tasks(true)?
            .into_iter()
            .map(|t| t.id)
            .filter(|id| id.starts_with(q))
            .collect();
        match matches.len() {
            0 => Err(anyhow!("找不到前序任务: {}", q)),
            1 => Ok(matches[0].clone()),
            n => Err(anyhow!(
                "task_id 前缀 '{}' 匹配到 {} 个任务，存在歧义，请提供更长的 ID",
                q,
                n
            )),
        }
    }

    fn resolve_team_id(&self, id_or_prefix: &str) -> Result<String> {
        let q = id_or_prefix.trim();
        if q.is_empty() {
            return Err(anyhow!("team_id 不能为空"));
        }
        if let Some(team) = self.db.get_team(q)? {
            return Ok(team.id);
        }
        if q.len() < 6 {
            return Err(anyhow!(
                "team_id 前缀过短（至少需要 6 个字符或完整 ID）: {}",
                q
            ));
        }
        let matches: Vec<String> = self
            .db
            .list_teams_tiered(200)?
            .into_iter()
            .map(|t| t.id)
            .filter(|id| id.starts_with(q))
            .collect();
        match matches.len() {
            0 => Err(anyhow!("找不到前序小队: {}", q)),
            1 => Ok(matches[0].clone()),
            n => Err(anyhow!(
                "team_id 前缀 '{}' 匹配到 {} 个小队，存在歧义，请提供更长的 ID",
                q,
                n
            )),
        }
    }
}

/// Injects a transient context block into `prompt` while keeping any leading native slash
/// command (e.g. `/swarm`, `/batch`, `/teamwork`) strictly at character position 0.
pub fn inject_transient_block_preserving_slash(prompt: &str, block: &str) -> String {
    let trimmed_block = block.trim();
    if trimmed_block.is_empty() {
        return prompt.to_string();
    }
    if prompt.trim_start().starts_with('/') {
        format!("{}\n\n{}", prompt, trimmed_block)
    } else {
        format!("{}\n\n{}", trimmed_block, prompt)
    }
}

/// Collects real changed file paths and diff counts from a task's workspace.
pub(crate) fn collect_task_changed_files(
    task: &Task,
    baseline: Option<&git::WorkspaceBaseline>,
) -> (Vec<String>, i64, i64, i64) {
    if !task.tracks_code_diff() {
        return (
            Vec::new(),
            task.diff_files_count,
            task.diff_additions,
            task.diff_deletions,
        );
    }
    let workdir = task.workdir.trim();
    if workdir.is_empty() || !Path::new(workdir).exists() {
        return (
            Vec::new(),
            task.diff_files_count,
            task.diff_additions,
            task.diff_deletions,
        );
    }
    match git::get_diff_since_baseline(
        workdir,
        task.base_branch.as_deref(),
        &task.isolation_type,
        baseline,
    ) {
        Ok(outcome) if outcome.changed_since_baseline == Some(false) => (Vec::new(), 0, 0, 0),
        Ok(outcome) if outcome.diff.is_git_repo => {
            let diff = outcome.diff;
            let changed_files: Vec<String> = diff.files.into_iter().map(|f| f.path).collect();
            let files_count = if !changed_files.is_empty() {
                changed_files.len() as i64
            } else {
                task.diff_files_count
            };
            let additions = if diff.total_additions > 0 || !changed_files.is_empty() {
                diff.total_additions
            } else {
                task.diff_additions
            };
            let deletions = if diff.total_deletions > 0 || !changed_files.is_empty() {
                diff.total_deletions
            } else {
                task.diff_deletions
            };
            (changed_files, files_count, additions, deletions)
        }
        _ => (
            Vec::new(),
            task.diff_files_count,
            task.diff_additions,
            task.diff_deletions,
        ),
    }
}

/// Water-filling summary character budget allocator across `N` upstream sources.
///
/// Short summaries consume only their actual length, automatically flowing unused budget
/// to longer sources while strictly enforcing `[min_per, max_per]` and `total_budget`.
pub fn allocate_summary_budgets(
    lengths: &[usize],
    total_budget: usize,
    min_per: usize,
    max_per: usize,
) -> Vec<usize> {
    let n = lengths.len();
    if n == 0 {
        return Vec::new();
    }
    let desired: Vec<usize> = lengths.iter().map(|&len| len.min(max_per)).collect();
    let mut budgets = vec![0usize; n];
    let mut active: Vec<usize> = (0..n).collect();
    let mut remaining = total_budget;

    while !active.is_empty() {
        let count = active.len();
        let fair_share = (remaining / count).clamp(min_per, max_per);
        let mut settled_any = false;
        let mut next_active = Vec::with_capacity(count);

        for idx in active {
            if desired[idx] <= fair_share {
                let grant = desired[idx].min(remaining);
                budgets[idx] = grant;
                remaining = remaining.saturating_sub(grant);
                settled_any = true;
            } else {
                next_active.push(idx);
            }
        }

        if !settled_any {
            let rem_count = next_active.len();
            let base = (remaining / rem_count).clamp(min_per, max_per);
            let mut extra = remaining.saturating_sub(base * rem_count);
            for idx in next_active {
                let bump = if extra > 0 && base < max_per {
                    extra -= 1;
                    1
                } else {
                    0
                };
                budgets[idx] = (base + bump).min(desired[idx]);
            }
            break;
        }

        active = next_active;
    }

    budgets
}

/// Produces a budget-bounded excerpt of Markdown text.
///
/// - When `text` fits within `max_chars`, returns `(text, false)` untouched.
/// - When truncated, extracts a concise Markdown heading outline (`#` / `##` / `###`) plus
///   the head (65%) and tail (35%) snapped cleanly to line boundaries so conclusions and
///   action items are preserved.
pub fn smart_excerpt_markdown(text: &str, max_chars: usize) -> (String, bool) {
    let trimmed = text.trim();
    let total_chars = trimmed.chars().count();
    if total_chars <= max_chars || max_chars == 0 {
        return (trimmed.to_string(), false);
    }

    // 1. Collect Markdown headings as structural outline when >= 2 headings exist.
    let headings: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.starts_with("# ") || line.starts_with("## ") || line.starts_with("### ")
        })
        .take(12)
        .collect();
    let outline_block = if headings.len() >= 2 && max_chars >= 400 {
        let max_outline_chars = (max_chars / 5).min(320);
        let mut outline = String::from("[大纲目录]\n");
        for h in headings {
            let line = format!("{}\n", h);
            if outline.chars().count() + line.chars().count() > max_outline_chars {
                break;
            }
            outline.push_str(&line);
        }
        outline.push('\n');
        outline
    } else {
        String::new()
    };

    let marker_reserve = 72usize;
    let outline_chars = outline_block.chars().count();
    let body_budget = max_chars.saturating_sub(outline_chars + marker_reserve);

    if body_budget < 120 {
        let head: String = trimmed.chars().take(max_chars.saturating_sub(16)).collect();
        return (format!("{}...(truncated)", head.trim_end()), true);
    }

    let head_budget = (body_budget * 65) / 100;
    let tail_budget = body_budget.saturating_sub(head_budget);

    let head_slice = take_head_clean(trimmed, head_budget);
    let tail_slice = take_tail_clean(trimmed, tail_budget);

    let shown_chars = head_slice.chars().count() + tail_slice.chars().count();
    let omitted = total_chars.saturating_sub(shown_chars);

    let mut out = String::with_capacity(max_chars + 32);
    if !outline_block.is_empty() {
        out.push_str(&outline_block);
    }
    out.push_str(head_slice.trim_end());
    out.push_str(&format!(
        "\n\n... (已省略约 {} 字符，完整报告请按需读取上方只读产物文件) ...\n\n",
        omitted
    ));
    out.push_str(tail_slice.trim_start());
    (out, true)
}

fn take_head_clean(text: &str, max_chars: usize) -> &str {
    let end_byte = char_index_to_byte(text, max_chars);
    let slice = &text[..end_byte];
    if end_byte < text.len() {
        if let Some(nl) = slice.rfind('\n') {
            if nl >= slice.len() / 2 {
                return &slice[..nl];
            }
        }
    }
    slice
}

fn take_tail_clean(text: &str, max_chars: usize) -> &str {
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text;
    }
    let start_char = total_chars.saturating_sub(max_chars);
    let start_byte = char_index_to_byte(text, start_char);
    let slice = &text[start_byte..];
    if start_byte > 0 {
        if let Some(nl) = slice.find('\n') {
            if nl <= slice.len() / 2 {
                return &slice[nl + 1..];
            }
        }
    }
    slice
}

fn char_index_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(text.len())
}

fn render_upstream_handoff_block(snapshots: &[ContextSourceSnapshot]) -> String {
    if snapshots.is_empty() {
        return String::new();
    }

    let lengths: Vec<usize> = snapshots
        .iter()
        .map(|s| s.summary_text.trim().chars().count())
        .collect();
    let budgets = allocate_summary_budgets(
        &lengths,
        TOTAL_HANDOFF_BUDGET_CHARS,
        PER_TASK_MIN_SUMMARY_CHARS,
        PER_TASK_MAX_SUMMARY_CHARS,
    );

    let mut out = String::new();
    out.push_str("<UPSTREAM_HANDOFF>\n");
    out.push_str(
        "以下前序任务/小队的结论与产出已由系统自动透传，请直接基于这些结论推进，避免重复调研或遗漏关键决策；若某条摘要已截断，请按需用只读工具直接读取对应的完整产物文件（严禁修改产物文件）：\n\n",
    );

    for (idx, (snap, budget)) in snapshots.iter().zip(budgets).enumerate() {
        let kind_tag = match snap.source_kind {
            ContextSourceKind::Task => "",
            ContextSourceKind::Team => "[Team] ",
        };
        out.push_str(&format!(
            "### Upstream #{}: {}{} (id: {})\n",
            idx + 1,
            kind_tag,
            snap.title.trim(),
            snap.source_id.trim()
        ));
        out.push_str(&format!("- Status: {}\n", snap.status_label));
        if snap.source_kind == ContextSourceKind::Task {
            let branch = snap
                .branch_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("(direct / none)");
            out.push_str(&format!("- Branch: {}\n", branch));
            out.push_str(&format!(
                "- Diff Stats: {} files changed, +{} / -{}\n",
                snap.diff_files_count, snap.diff_additions, snap.diff_deletions
            ));
            if !snap.changed_files.is_empty() {
                let shown: Vec<&str> = snap
                    .changed_files
                    .iter()
                    .take(MAX_FILES_LISTED)
                    .map(String::as_str)
                    .collect();
                let extra = snap.changed_files.len().saturating_sub(MAX_FILES_LISTED);
                if extra > 0 {
                    out.push_str(&format!(
                        "- Changed Files: {} (+{} more)\n",
                        shown.join(", "),
                        extra
                    ));
                } else {
                    out.push_str(&format!("- Changed Files: {}\n", shown.join(", ")));
                }
            }
        }

        if let Some(ref path) = snap.full_output_path {
            out.push_str(&format!(
                "- Full Output File (Read-Only, read on demand; DO NOT edit): {} (~{} chars)\n",
                path, snap.full_output_chars
            ));
        }

        let summary_trimmed = snap.summary_text.trim();
        if summary_trimmed.is_empty() {
            out.push_str("- Summary:\n(no final summary recorded)\n\n");
        } else {
            let (excerpt, _was_truncated) = smart_excerpt_markdown(summary_trimmed, budget);
            out.push_str(&format!("- Summary:\n{}\n\n", excerpt));
        }
    }

    out.push_str("</UPSTREAM_HANDOFF>");
    out
}

fn sanitize_artifact_stem(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

fn cap_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let suffix = "\n\n... (artifact truncated at 512 KiB safety cap)\n";
    let keep_bytes = max_bytes.saturating_sub(suffix.len());
    let mut end = keep_bytes.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}", &text[..end], suffix)
}

fn atomic_write_file(target: &Path, content: &str) -> Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = target.with_extension(format!("md.tmp.{}", Uuid::new_v4()));
    if let Err(e) = std::fs::write(&tmp, content) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn artifact_header_matches_updated_at(path: &Path, updated_at: i64) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut buf = [0u8; 768];
    let Ok(n) = file.take(buf.len() as u64).read(&mut buf) else {
        return false;
    };
    let header = String::from_utf8_lossy(&buf[..n]);
    let expected = format!("- **Updated At (ms)**: {}", updated_at);
    header.lines().any(|line| line.trim() == expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, Project, TeamConclusionSource};
    use chrono::Utc;

    fn setup_db() -> (PathBuf, Arc<Database>, TaskContextService) {
        let dir = std::env::temp_dir().join(format!("baton-ctx-svc-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("test.db")).unwrap());
        let svc = TaskContextService::new(Arc::clone(&db));
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "p1".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        (dir, db, svc)
    }

    fn make_task(id: &str, title: &str, status: &str, summary: Option<&str>, updated_at: i64) -> Task {
        Task {
            id: id.into(),
            project_id: "p1".into(),
            project_name: "demo".into(),
            title: title.into(),
            prompt: "prompt".into(),
            status: status.into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: String::new(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: summary.map(str::to_string),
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
            last_activity_at: updated_at,
            created_at: updated_at,
            updated_at,
        }
    }

    #[test]
    fn test_water_filling_budget_flows_unused_quota_and_respects_total() {
        // 1 short (200) + 3 huge (5000 each), total=6000 -> short gets 200, remaining 5800 split ~1933 each
        let budgets = allocate_summary_budgets(&[200, 5000, 5000, 5000], 6000, 600, 2400);
        assert_eq!(budgets[0], 200);
        assert!(budgets[1] >= 1933 && budgets[1] <= 1934);
        assert_eq!(budgets.iter().sum::<usize>(), 6000);

        // Single huge task gets capped at max_per=2400
        let single = allocate_summary_budgets(&[10000], 6000, 600, 2400);
        assert_eq!(single, vec![2400]);

        // 8 huge tasks each get at least min_per=600 and sum to total_budget=6000
        let eight = allocate_summary_budgets(&[8000; 8], 6000, 600, 2400);
        assert!(eight.iter().all(|b| (600..=2400).contains(b)));
        assert_eq!(eight.iter().sum::<usize>(), 6000);
    }

    #[test]
    fn test_smart_excerpt_preserves_headings_head_and_tail() {
        let mut doc = String::new();
        doc.push_str("# 背景与目标\n这是核心背景说明。\n\n");
        doc.push_str("## 根因分析\n");
        for i in 0..80 {
            doc.push_str(&format!("详细分析条目 {}: 调研发现系统存在隔离断层问题。\n", i));
        }
        doc.push_str("\n## 最终落地方案与风险\n关键决策：必须走 TaskContextService 统一动态注入。\n");

        let (excerpt, truncated) = smart_excerpt_markdown(&doc, 800);
        assert!(truncated);
        assert!(excerpt.contains("[大纲目录]"));
        assert!(excerpt.contains("# 背景与目标"));
        assert!(excerpt.contains("## 最终落地方案与风险"));
        assert!(excerpt.contains("关键决策：必须走 TaskContextService 统一动态注入。"));
        assert!(excerpt.contains("已省略约"));
    }

    #[test]
    fn test_fail_fast_validation_and_lazy_rebuild_with_team_ref() {
        let (dir, db, svc) = setup_db();

        let running_task = make_task("task-running-01", "调研进行中", "running", None, 100);
        let done_task = make_task(
            "task-done-0001",
            "架构调研完成",
            "done",
            Some("# 调研结论\n建议采用 TaskContextService 统一透传。"),
            200,
        );
        let archived_task = make_task(
            "task-arch-0001",
            "历史归档调研",
            "archived",
            Some("归档调研记录。"),
            210,
        );
        let empty_stopped = make_task("task-stop-empty", "空停止", "stopped", None, 220);
        let partial_stopped = make_task(
            "task-stop-part1",
            "部分停止",
            "stopped",
            Some("已完成前半段排查结论。"),
            230,
        );
        let downstream = make_task("task-down-0001", "实施任务", "queued", None, 300);

        for t in [
            &running_task,
            &done_task,
            &archived_task,
            &empty_stopped,
            &partial_stopped,
            &downstream,
        ] {
            db.insert_task(t).unwrap();
        }

        // Running task must fail-fast with depends_on hint
        let err = svc
            .resolve_and_validate_context_refs(&["task-running-01".into()], None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("depends_on"), "unexpected error: {err}");

        // Stopped task with zero output must fail-fast
        assert!(svc
            .resolve_and_validate_context_refs(&["task-stop-empty".into()], None)
            .is_err());

        // Done + archived + partial stopped + prefix resolution + deduplication all succeed
        let team = Team {
            id: "team-research-1".into(),
            title: "调研小队".into(),
            goal: "调研方案".into(),
            status: "completed".into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 1,
            conclusion_markdown: "小队最终结论：全部方案已验证通过。".into(),
            conclusion_source: TeamConclusionSource::ExplicitBoard,
            conclusion_author: "reviewer".into(),
            conclusion_updated_at: Some(250),
            created_at: 200,
            updated_at: 250,
        };
        db.insert_team(&team).unwrap();

        let refs = svc
            .resolve_and_validate_context_refs(
                &[
                    "task-done".into(),       // >=6 char prefix
                    "task-done-0001".into(),  // duplicate -> deduplicated
                    "task-arch-0001".into(),
                    "task-stop-part1".into(),
                    "team:team-research".into(),
                ],
                Some("task-down-0001"),
            )
            .unwrap();
        assert_eq!(refs.len(), 4);

        let ref_keys: Vec<ContextSourceRef> = refs.into_iter().map(|r| r.reference).collect();
        db.add_task_context_refs("task-down-0001", &ref_keys)
            .unwrap();

        // Build transient handoff lazily materializes all artifact files on disk
        let injection = svc
            .build_transient_handoff_for_task("task-down-0001")
            .expect("should produce handoff injection");
        assert_eq!(injection.source_count, 4);
        assert_eq!(injection.extra_read_only_dirs.len(), 1);
        assert!(injection.handoff_block.starts_with("<UPSTREAM_HANDOFF>"));
        assert!(injection.handoff_block.ends_with("</UPSTREAM_HANDOFF>"));
        assert!(injection.handoff_block.contains("架构调研完成"));
        assert!(injection.handoff_block.contains("stopped (partial output)"));
        assert!(injection.handoff_block.contains("[Team] 调研小队"));
        assert!(injection.handoff_block.contains("Full Output File (Read-Only"));

        let task_file = svc.task_output_path("task-done-0001");
        assert!(task_file.is_file());
        let team_file = svc.team_output_path("team-research-1");
        assert!(team_file.is_file());

        // Deleting artifact file -> next call lazily rebuilds it cleanly
        std::fs::remove_file(&task_file).unwrap();
        assert!(!task_file.exists());
        let rebuilt = svc.build_transient_handoff_for_task("task-down-0001").unwrap();
        assert!(rebuilt.handoff_block.contains("架构调研完成"));
        assert!(task_file.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_inject_transient_block_preserves_leading_slash_command() {
        let block = "<UPSTREAM_HANDOFF>\nctx\n</UPSTREAM_HANDOFF>";
        let normal = inject_transient_block_preserving_slash("实现功能 A", block);
        assert!(normal.starts_with("<UPSTREAM_HANDOFF>"));
        assert!(normal.ends_with("实现功能 A"));

        let slash = inject_transient_block_preserving_slash("/swarm 实现功能 A", block);
        assert!(slash.starts_with("/swarm 实现功能 A"));
        assert!(slash.ends_with("</UPSTREAM_HANDOFF>"));
    }
}
