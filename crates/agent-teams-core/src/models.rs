use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn legacy_data_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".agent-teams")
}

pub fn data_dir() -> PathBuf {
    for var in ["BATON_HOME", "AGENT_TEAMS_HOME"] {
        if let Ok(custom) = std::env::var(var) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".baton")
}

pub fn has_custom_data_dir_env() -> bool {
    ["BATON_HOME", "AGENT_TEAMS_HOME"].iter().any(|var| {
        std::env::var(var)
            .ok()
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    })
}

fn copy_dir_recursive_if_missing(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    if !src.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive_if_missing(&entry.path(), &target)?;
        } else if file_type.is_file() && !target.exists() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// One-time, lossless copy migration from `~/.agent-teams` to `~/.baton`.
///
/// Guarantees:
/// - Never modifies, moves, or deletes anything inside `legacy_dir` (strict read-only backup).
/// - No-op if `target_dir/data.db` already exists or `legacy_dir/data.db` does not exist.
/// - Rewrites copied attachment / general-workspace path prefixes inside the NEW `target_dir/data.db`
///   only, while leaving existing Git worktrees untouched so active branches stay intact.
pub fn migrate_legacy_data_dir_if_needed(
    target_dir: &std::path::Path,
    legacy_dir: &std::path::Path,
) -> anyhow::Result<bool> {
    if target_dir == legacy_dir {
        return Ok(false);
    }
    let target_db = target_dir.join("data.db");
    let legacy_db = legacy_dir.join("data.db");
    if target_db.exists() || !legacy_db.exists() {
        return Ok(false);
    }

    std::fs::create_dir_all(target_dir)?;

    // Copy SQLite database + WAL/SHM sidecars cleanly (leaving legacy files untouched)
    std::fs::copy(&legacy_db, &target_db)?;
    for suffix in ["data.db-wal", "data.db-shm"] {
        let src_sidecar = legacy_dir.join(suffix);
        if src_sidecar.is_file() {
            let _ = std::fs::copy(&src_sidecar, target_dir.join(suffix));
        }
    }

    // Copy user data subdirectories (skills, attachments, general workspace);
    // intentionally leave `worktrees/` in place so git metadata pointers stay valid.
    for sub in ["attachments", "skills", "workspace"] {
        let _ = copy_dir_recursive_if_missing(&legacy_dir.join(sub), &target_dir.join(sub));
    }

    // Rewrite internal paths in the NEW copied database so attachments & workspace resolve under `~/.baton`
    let old_prefix = std::fs::canonicalize(legacy_dir)
        .unwrap_or_else(|_| legacy_dir.to_path_buf())
        .to_string_lossy()
        .trim_end_matches('/')
        .to_string();
    let new_prefix = std::fs::canonicalize(target_dir)
        .unwrap_or_else(|_| target_dir.to_path_buf())
        .to_string_lossy()
        .trim_end_matches('/')
        .to_string();

    if old_prefix != new_prefix && !old_prefix.is_empty() {
        if let Ok(conn) = rusqlite::Connection::open(&target_db) {
            let _ = conn.execute(
                "UPDATE attachments
                 SET storage_path = REPLACE(storage_path, ?1, ?2)
                 WHERE storage_path LIKE ?3",
                rusqlite::params![&old_prefix, &new_prefix, format!("{}/attachments%", old_prefix)],
            );
            let _ = conn.execute(
                "UPDATE projects
                 SET path = REPLACE(path, ?1, ?2)
                 WHERE id = ?3 AND path LIKE ?4",
                rusqlite::params![
                    &old_prefix,
                    &new_prefix,
                    BUILTIN_WORKSPACE_PROJECT_ID,
                    format!("{}/workspace%", old_prefix)
                ],
            );
            let _ = conn.execute(
                "UPDATE tasks
                 SET workdir = REPLACE(workdir, ?1, ?2)
                 WHERE project_id = ?3 AND workdir LIKE ?4",
                rusqlite::params![
                    &old_prefix,
                    &new_prefix,
                    BUILTIN_WORKSPACE_PROJECT_ID,
                    format!("{}/workspace%", old_prefix)
                ],
            );
        }
    }

    Ok(true)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub file_name: String,
    pub mime_type: String,
    pub storage_path: String,
    pub byte_size: i64,
    pub created_at: i64,
}

pub const BUILTIN_WORKSPACE_PROJECT_ID: &str = "__workspace__";
pub const PROJECT_KIND_USER: &str = "user";
pub const PROJECT_KIND_WORKSPACE: &str = "workspace";

pub const STEP_KIND_STEP: &str = "step";
pub const STEP_KIND_THINKING: &str = "thinking";

pub fn default_step_kind() -> String {
    STEP_KIND_STEP.to_string()
}

pub fn default_project_kind() -> String {
    PROJECT_KIND_USER.to_string()
}

pub fn is_builtin_workspace_id(project_id: &str) -> bool {
    project_id.trim() == BUILTIN_WORKSPACE_PROJECT_ID
}

pub fn builtin_workspace_root() -> PathBuf {
    data_dir().join("workspace")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    pub description: String,
    pub default_mode: String, // turbo | auto | accept-edits | plan
    pub init_script: Option<String>,
    #[serde(default)]
    pub default_instructions: String,
    /// First-class project kind: `"user"` (registered local repo/folder) or `"workspace"`
    /// (built-in non-git general workspace for research/planning tasks without a repo).
    #[serde(default = "default_project_kind")]
    pub kind: String,
    pub created_at: i64,
}

impl Project {
    pub fn is_builtin_workspace(&self) -> bool {
        self.kind == PROJECT_KIND_WORKSPACE || self.id == BUILTIN_WORKSPACE_PROJECT_ID
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub title: String,
    pub prompt: String,
    pub status: String, // queued | running | waiting_input | done | error | stopped | archived
    pub mode: String,   // turbo | auto | accept-edits | plan
    pub model: String,  // empty = follow global/agy default, or resolved model id
    #[serde(default = "default_provider_val")]
    pub provider: String, // agy | codex | claude
    pub isolation_type: String, // direct | worktree
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    pub agy_conversation_id: Option<String>,
    pub latest_step_text: String,
    #[serde(default = "default_step_kind")]
    pub latest_step_kind: String, // step | thinking
    pub final_summary: Option<String>,
    pub error_message: Option<String>,
    pub waiting_reason: Option<String>,
    pub total_tokens: i64,
    pub diff_files_count: i64,
    pub diff_additions: i64,
    pub diff_deletions: i64,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub member_name: String,
    pub last_activity_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Task {
    /// Returns whether this task owns/tracks workspace code diffs.
    /// Read-only `plan` tasks never write code, so scanning a shared working tree's
    /// `git diff` would falsely attribute sibling tasks' or user edits to them.
    pub fn tracks_code_diff(&self) -> bool {
        self.mode != "plan"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: String,
    pub title: String,
    pub goal: String,
    /// `active` | `paused` | `completed` | `disbanded`
    pub status: String,
    pub max_handoff_rounds: i64,
    pub handoff_rounds_used: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMessage {
    pub seq: i64,
    pub team_id: String,
    pub sender_task_id: Option<String>,
    pub sender_name: String,
    #[serde(default)]
    pub mentions: Vec<String>,
    pub content: String,
    #[serde(default)]
    pub artifact_summary: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamDetail {
    pub team: Team,
    pub members: Vec<Task>,
    pub messages: Vec<TeamMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeamMemberInput {
    pub member_name: String,
    #[serde(default)]
    pub project: String,
    pub title: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub isolation: Option<String>,
    /// Optional member name in the same team whose workdir/worktree this member shares
    /// (typically a read-only reviewer inspecting a coder's live worktree).
    #[serde(default)]
    pub share_workdir_with: Option<String>,
    #[serde(default)]
    pub native_team: bool,
    /// If `false`, the member is registered idle/asleep until woken by an `@mention`
    /// or `depends_on` completion. Defaults to `true`.
    #[serde(default = "default_true")]
    pub start_immediately: bool,
    #[serde(default)]
    pub depends_on_members: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeamInput {
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub max_handoff_rounds: Option<i64>,
    pub members: Vec<CreateTeamMemberInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEvent {
    pub id: i64,
    pub task_id: String,
    pub event_type: String,
    pub step_index: Option<i64>,
    pub step_type: Option<String>,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterMessage {
    pub id: String,
    pub role: String, // user | assistant | system_event
    pub content: String,
    pub related_task_ids: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub ui_cards: Vec<serde_json::Value>,
    #[serde(default)]
    pub next_actions: Vec<crate::directives::NextActionChip>,
    #[serde(default)]
    pub quoted_message_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub master_conversation_id: Option<String>,
    pub stall_timeout_minutes: i64,
    pub notifications_enabled: bool,
    #[serde(default)]
    pub auto_resume_interrupted: bool,
    pub ide_command: String,
    #[serde(default = "default_terminal_command_val")]
    pub terminal_command: String,
    pub agy_path: String,
    #[serde(default = "default_worker_mode_val")]
    pub default_worker_mode: String, // turbo | auto | accept-edits | plan
    #[serde(default = "default_master_model_val")]
    pub master_model: String,
    #[serde(default)]
    pub worker_model: String,
    #[serde(default = "default_language_val")]
    pub language: String,
    #[serde(default = "default_provider_val")]
    pub default_worker_provider: String,
    #[serde(default = "default_provider_val")]
    pub master_provider: String,
    #[serde(default)]
    pub provider_paths: HashMap<String, String>,
    #[serde(default = "default_max_concurrent_workers_val")]
    pub max_concurrent_workers: usize,
    #[serde(default = "default_max_concurrent_workers_auto_val")]
    pub max_concurrent_workers_auto: bool,
}

fn default_worker_mode_val() -> String {
    "turbo".to_string()
}

fn default_master_model_val() -> String {
    "gemini-4-hydrogen-low".to_string()
}

pub fn default_language_val() -> String {
    "zh-CN".to_string()
}

pub fn default_terminal_command_val() -> String {
    "Terminal".to_string()
}

pub fn default_provider_val() -> String {
    "agy".to_string()
}

pub fn default_max_concurrent_workers_val() -> usize {
    crate::system_profile::SystemProfile::current().recommended_max_concurrent_workers
}

pub fn default_max_concurrent_workers_auto_val() -> bool {
    true
}

pub fn normalize_provider_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default_provider_val();
    }
    crate::worker::provider::AgentCliKind::from_id(trimmed)
        .id()
        .to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            master_conversation_id: None,
            stall_timeout_minutes: 8,
            notifications_enabled: true,
            auto_resume_interrupted: false,
            ide_command: "code".to_string(),
            terminal_command: default_terminal_command_val(),
            agy_path: resolve_default_agy_path(),
            default_worker_mode: default_worker_mode_val(),
            master_model: default_master_model_val(),
            worker_model: String::new(),
            language: default_language_val(),
            default_worker_provider: default_provider_val(),
            master_provider: default_provider_val(),
            provider_paths: HashMap::new(),
            max_concurrent_workers: default_max_concurrent_workers_val(),
            max_concurrent_workers_auto: default_max_concurrent_workers_auto_val(),
        }
    }
}

pub fn normalize_mode(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "turbo" => "turbo",
        "auto" => "auto",
        "accept-edits" | "accept_edits" => "accept-edits",
        "plan" => "plan",
        _ => "turbo",
    }
}

pub fn resolve_default_agy_path() -> String {
    let candidates = [
        dirs::home_dir()
            .map(|h| h.join(".local/bin/agy").to_string_lossy().to_string())
            .unwrap_or_default(),
        "/opt/homebrew/bin/agy".to_string(),
        "/usr/local/bin/agy".to_string(),
    ];
    for c in candidates {
        if !c.is_empty() && std::path::Path::new(&c).exists() {
            return c;
        }
    }
    "agy".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    pub path: String,
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub files: Vec<DiffFile>,
    pub raw_diff: String,
    pub total_additions: i64,
    pub total_deletions: i64,
    pub branch: String,
    pub is_git_repo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePrResult {
    pub pr_url: String,
    pub branch_name: String,
    pub base_branch: String,
    pub created: bool,
    pub used_fallback_url: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushBranchResult {
    pub branch_name: String,
    pub remote_name: String,
    pub pushed_commits: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskGitContext {
    pub has_remote: bool,
    pub default_base_branch: String,
    pub target_branches: Vec<String>,
    pub pr_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiActionEvent {
    pub kind: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    pub success: bool,
    pub message: String,
    pub has_conflicts: bool,
    pub conflicted_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
}

/// User-queued follow-up instruction waiting to execute automatically as soon as
/// the currently running turn finishes (or immediately on explicit steer/interrupt).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueuedTaskFollowup {
    pub id: String,
    pub task_id: String,
    pub message: String,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskQueuedFollowupsEvent {
    pub task_id: String,
    pub items: Vec<QueuedTaskFollowup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchTaskInput {
    #[serde(default)]
    pub project_id: String,
    pub title: String,
    pub prompt: String,
    pub isolation: Option<String>, // auto | direct | worktree
    pub mode: Option<String>,      // turbo | auto | accept-edits | plan
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,  // agy | codex | claude
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// True only for explicit user-initiated UI dispatches; Master MCP dispatches
    /// keep this `false` so `PermissionPolicy` enforces the user's global default ceiling.
    #[serde(default)]
    pub allow_mode_escalation: bool,
    /// Enable the target CLI's native multi-agent / swarm orchestration
    /// (`agy` -> `/swarm`, `claude` -> Agent Teams & slash skills, `codex` -> `multi_agent_v2`).
    #[serde(default)]
    pub native_team: bool,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub member_name: Option<String>,
    /// Optional existing task ID whose `workdir` & `branch_name` this task should share
    /// (isolation_type = "shared", ideal for read-only cross-engine code review).
    #[serde(default)]
    pub share_workdir_from_task_id: Option<String>,
    #[serde(default)]
    pub extra_dirs: Vec<String>,
    /// When `false`, create the task in idle `stopped` state (ready to be woken by `@mention`).
    #[serde(default = "default_true")]
    pub start_immediately: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthStatus {
    pub agy_found: bool,
    pub agy_path: String,
    pub mcp_ready: bool,
    pub master_connected: bool,
    pub log_file: String,
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use uuid::Uuid;

    #[test]
    fn test_migrate_legacy_data_dir_lossless_copy_and_path_rewrite() {
        let root = std::env::temp_dir().join(format!("baton-migrate-test-{}", Uuid::new_v4()));
        let legacy = root.join(".agent-teams");
        let target = root.join(".baton");
        std::fs::create_dir_all(legacy.join("skills")).unwrap();
        std::fs::create_dir_all(legacy.join("attachments")).unwrap();
        std::fs::write(legacy.join("skills").join("custom.md"), "# custom").unwrap();
        std::fs::write(legacy.join("attachments").join("a.png"), b"png").unwrap();

        let legacy_db_path = legacy.join("data.db");
        let db = Database::open(legacy_db_path.clone()).unwrap();
        let legacy_canon = std::fs::canonicalize(&legacy)
            .unwrap()
            .to_string_lossy()
            .to_string();
        db.insert_attachment(&Attachment {
            id: "att-1".to_string(),
            file_name: "a.png".to_string(),
            mime_type: "image/png".to_string(),
            storage_path: format!("{}/attachments/a.png", legacy_canon),
            byte_size: 3,
            created_at: 1,
        })
        .unwrap();
        drop(db);

        // First migration copies cleanly and rewrites paths in target DB ONLY
        assert!(migrate_legacy_data_dir_if_needed(&target, &legacy).unwrap());
        assert!(target.join("data.db").is_file());
        assert!(target.join("skills").join("custom.md").is_file());
        assert!(target.join("attachments").join("a.png").is_file());

        // Legacy DB remains 100% untouched
        let legacy_db = Database::open(legacy_db_path).unwrap();
        let legacy_att = legacy_db.get_attachment("att-1").unwrap().unwrap();
        assert!(legacy_att.storage_path.contains(".agent-teams/attachments/a.png"));

        // Target DB has rewritten path pointing under `.baton`
        let target_db = Database::open(target.join("data.db")).unwrap();
        let target_att = target_db.get_attachment("att-1").unwrap().unwrap();
        assert!(target_att.storage_path.contains(".baton/attachments/a.png"));

        // Idempotent: second call is a no-op
        assert!(!migrate_legacy_data_dir_if_needed(&target, &legacy).unwrap());

        let _ = std::fs::remove_dir_all(root);
    }
}
