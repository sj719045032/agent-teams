use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("AGENT_TEAMS_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".agent-teams")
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

pub fn default_provider_val() -> String {
    "agy".to_string()
}

pub fn default_max_concurrent_workers_val() -> usize {
    crate::scheduler::DEFAULT_MAX_GLOBAL_CONCURRENT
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
            agy_path: resolve_default_agy_path(),
            default_worker_mode: default_worker_mode_val(),
            master_model: default_master_model_val(),
            worker_model: String::new(),
            language: default_language_val(),
            default_worker_provider: default_provider_val(),
            master_provider: default_provider_val(),
            provider_paths: HashMap::new(),
            max_concurrent_workers: default_max_concurrent_workers_val(),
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
