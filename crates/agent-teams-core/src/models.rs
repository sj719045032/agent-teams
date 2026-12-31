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

pub const ISOLATION_DIRECT: &str = "direct";
pub const ISOLATION_MAIN_BRANCH: &str = "main_branch";
pub const ISOLATION_WORKTREE: &str = "worktree";
pub const ISOLATION_SHARED: &str = "shared";
pub const ISOLATION_WORKTREE_CLEANED: &str = "worktree_cleaned";

/// Returns `true` when `isolation_type` represents an owned Git feature-branch workspace
/// (either allocated directly in the project's main directory on a feature branch, or backed
/// off to an isolated Git worktree directory).
pub fn is_feature_branch_isolation(isolation_type: &str) -> bool {
    matches!(isolation_type, ISOLATION_WORKTREE | ISOLATION_MAIN_BRANCH)
}

/// Returns `true` when `isolation_type` represents a feature branch occupying the main repo directory.
pub fn is_main_branch_isolation(isolation_type: &str) -> bool {
    isolation_type == ISOLATION_MAIN_BRANCH
}

/// Returns `true` when `isolation_type` represents an isolated on-disk Git worktree directory.
pub fn is_worktree_isolation(isolation_type: &str) -> bool {
    isolation_type == ISOLATION_WORKTREE
}

/// Returns `true` when `isolation_type` represents a cleaned/released workspace.
pub fn is_cleaned_isolation(isolation_type: &str) -> bool {
    isolation_type == ISOLATION_WORKTREE_CLEANED
}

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

/// Orchestration autonomy level (orthogonal to worker-internal `PermissionMode`).
/// Strictly controlled by the User UI control plane — never mutable by Master or Worker MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutonomyLevel {
    /// L1: report after each phase and wait for explicit user clicks/instructions.
    Supervised,
    /// L2 (default): auto-advance research -> implementation -> review -> verification & bounded self-heal;
    /// pause only for milestone approvals, final delivery confirmation, or exhausted retry budgets.
    #[default]
    Milestone,
    /// L3: auto-deliver (PR or local merge + cleanup + archive) once verification gate passes;
    /// still halts on merge conflicts, missing verification receipts, or irreversible checkpoints.
    HandsFree,
}

impl AutonomyLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Supervised => "supervised",
            Self::Milestone => "milestone",
            Self::HandsFree => "hands_free",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "supervised" | "l1" => Self::Supervised,
            "hands_free" | "hands-free" | "handsfree" | "l3" => Self::HandsFree,
            _ => Self::Milestone,
        }
    }
}

/// Project-level delivery strategy once a writable task/team completes and passes verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryPolicy {
    /// Keep worktree intact for manual review (safe default when no verify_command is configured).
    #[default]
    KeepWorktreeForReview,
    /// Push feature branch and open a draft pull request.
    CreateDraftPr,
    /// Push feature branch and open a ready-for-review pull request.
    CreateReadyPr,
    /// Safely merge into base branch locally, remove worktree/branch, disband completed team, and archive.
    LocalMergeAndCleanup,
}

impl DeliveryPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::KeepWorktreeForReview => "keep_worktree_for_review",
            Self::CreateDraftPr => "create_draft_pr",
            Self::CreateReadyPr => "create_ready_pr",
            Self::LocalMergeAndCleanup => "local_merge_and_cleanup",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "create_draft_pr" | "create-draft-pr" | "draft_pr" => Self::CreateDraftPr,
            "create_ready_pr" | "create-ready-pr" | "ready_pr" => Self::CreateReadyPr,
            "local_merge_and_cleanup" | "local-merge-and-cleanup" | "merge_and_cleanup" => {
                Self::LocalMergeAndCleanup
            }
            _ => Self::KeepWorktreeForReview,
        }
    }
}

/// Concrete atomic delivery action executed by `DeliveryService`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryAction {
    MergeAndCleanup,
    CreateDraftPr,
    CreateReadyPr,
}

impl DeliveryAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MergeAndCleanup => "merge_and_cleanup",
            Self::CreateDraftPr => "create_draft_pr",
            Self::CreateReadyPr => "create_ready_pr",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "merge_and_cleanup" | "merge-and-cleanup" | "local_merge_and_cleanup" => {
                Some(Self::MergeAndCleanup)
            }
            "create_draft_pr" | "create-draft-pr" | "draft_pr" => Some(Self::CreateDraftPr),
            "create_ready_pr" | "create-ready-pr" | "ready_pr" => Some(Self::CreateReadyPr),
            _ => None,
        }
    }
}

/// Structured result of an atomic delivery execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryOutcome {
    pub action: DeliveryAction,
    pub merged: bool,
    pub cleaned_up: bool,
    pub team_disbanded: bool,
    pub archived: bool,
    pub pr_url: Option<String>,
    pub downgraded_reason: Option<String>,
    pub receipt_id: Option<String>,
}

/// Deterministic verification gate receipt cryptographically bound to the exact
/// `HEAD` commit SHA and working-tree snapshot hash tested by `verify_command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationReceipt {
    pub id: String,
    pub task_id: String,
    pub workdir: String,
    pub head_commit_sha: String,
    pub worktree_tree_hash: String,
    pub command: String,
    pub passed: bool,
    pub exit_code: i32,
    pub duration_ms: i64,
    pub output_tail: String,
    pub created_at: i64,
}

/// First-class lifecycle status for a persisted multi-stage `WorkflowRun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRunStatus {
    #[default]
    Running,
    Verifying,
    AwaitingGate,
    Delivering,
    Paused,
    Completed,
    Cancelled,
}

impl WorkflowRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::AwaitingGate => "awaiting_gate",
            Self::Delivering => "delivering",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Verifying | Self::Delivering)
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "verifying" => Self::Verifying,
            "awaiting_gate" | "awaiting-gate" => Self::AwaitingGate,
            "delivering" => Self::Delivering,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "cancelled" | "canceled" => Self::Cancelled,
            _ => Self::Running,
        }
    }
}

/// Semantic kind of an individual step inside a `WorkflowRun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepKind {
    Research,
    Implement,
    TeamReview,
    VerifyGate,
    Deliver,
    ReleaseCheckpoint,
}

impl WorkflowStepKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Research => "research",
            Self::Implement => "implement",
            Self::TeamReview => "team_review",
            Self::VerifyGate => "verify_gate",
            Self::Deliver => "deliver",
            Self::ReleaseCheckpoint => "release_checkpoint",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "research" => Self::Research,
            "team_review" | "team-review" => Self::TeamReview,
            "verify_gate" | "verify-gate" => Self::VerifyGate,
            "deliver" => Self::Deliver,
            "release_checkpoint" | "release-checkpoint" => Self::ReleaseCheckpoint,
            _ => Self::Implement,
        }
    }
}

/// Lifecycle status of an individual `WorkflowStep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepStatus {
    #[default]
    Pending,
    Running,
    Passed,
    Failed,
    AwaitingGate,
    Skipped,
    Cancelled,
}

impl WorkflowStepStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::AwaitingGate => "awaiting_gate",
            Self::Skipped => "skipped",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "passed" => Self::Passed,
            "failed" => Self::Failed,
            "awaiting_gate" | "awaiting-gate" => Self::AwaitingGate,
            "skipped" => Self::Skipped,
            "cancelled" | "canceled" => Self::Cancelled,
            _ => Self::Pending,
        }
    }
}

/// Failure handling strategy for a `WorkflowStep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowFailurePolicy {
    Retry,
    Escalate,
    #[default]
    Pause,
}

impl WorkflowFailurePolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Escalate => "escalate",
            Self::Pause => "pause",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "retry" => Self::Retry,
            "escalate" => Self::Escalate,
            _ => Self::Pause,
        }
    }
}

/// A single step inside a persisted `WorkflowRun`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStep {
    pub id: String,
    pub workflow_run_id: String,
    pub step_index: i64,
    pub name: String,
    pub kind: WorkflowStepKind,
    pub status: WorkflowStepStatus,
    #[serde(default)]
    pub linked_task_id: Option<String>,
    #[serde(default)]
    pub linked_team_id: Option<String>,
    #[serde(default)]
    pub verification_receipt_id: Option<String>,
    #[serde(default)]
    pub on_failure: WorkflowFailurePolicy,
    #[serde(default)]
    pub retries_used: i64,
    #[serde(default)]
    pub max_retries: i64,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub summary: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl WorkflowStep {
    /// Binds this workflow step exclusively to a standalone task, clearing any previous team link.
    pub fn bind_task(&mut self, task_id: impl Into<String>) {
        self.linked_task_id = Some(task_id.into());
        self.linked_team_id = None;
    }

    /// Binds this workflow step exclusively to a collaboration team, clearing any previous task link.
    pub fn bind_team(&mut self, team_id: impl Into<String>) {
        self.linked_team_id = Some(team_id.into());
        self.linked_task_id = None;
    }

    /// Applies an optional link override while keeping `linked_task_id` and `linked_team_id`
    /// mutually exclusive (matching frontend navigation priority where team supersedes task).
    pub fn apply_link_override(
        &mut self,
        linked_task_id: Option<&str>,
        linked_team_id: Option<&str>,
    ) {
        if let Some(team_id) = linked_team_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.bind_team(team_id);
        } else if let Some(task_id) = linked_task_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.bind_task(task_id);
        }
    }
}

/// First-class persisted multi-stage goal pipeline (`WorkflowRun`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRun {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    pub goal: String,
    #[serde(default)]
    pub autonomy_level: AutonomyLevel,
    #[serde(default)]
    pub status: WorkflowRunStatus,
    #[serde(default)]
    pub current_step_index: i64,
    #[serde(default = "default_workflow_max_hops")]
    pub max_hops: i64,
    #[serde(default)]
    pub hops_used: i64,
    #[serde(default = "default_checkpoint_policy")]
    pub checkpoint_policy: String,
    #[serde(default)]
    pub runbook_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
}

fn default_workflow_max_hops() -> i64 {
    DEFAULT_MAX_AUTO_ORCHESTRATOR_HOPS as i64
}

fn default_checkpoint_policy() -> String {
    "milestone".to_string()
}

impl WorkflowRun {
    /// Resolves a target step ID within this workflow run:
    /// - If `requested_step_id` matches an existing step's `id`, returns that step's `id`.
    /// - If `requested_step_id` is empty or `None`, falls back to the active step at
    ///   `current_step_index` (exact `step_index` match, or clamped to valid bounds).
    pub fn resolve_step_id(&self, requested_step_id: Option<&str>) -> Option<String> {
        if let Some(req) = requested_step_id.map(str::trim).filter(|s| !s.is_empty()) {
            return self
                .steps
                .iter()
                .find(|s| s.id == req)
                .map(|s| s.id.clone());
        }
        if self.steps.is_empty() {
            return None;
        }
        if let Some(step) = self
            .steps
            .iter()
            .find(|s| s.step_index == self.current_step_index)
        {
            return Some(step.id.clone());
        }
        let clamped = self
            .current_step_index
            .clamp(0, (self.steps.len() - 1) as i64) as usize;
        self.steps.get(clamped).map(|s| s.id.clone())
    }
}

/// Reversible preparation step inside a `ProjectRunbook` (auto-executed before the gate).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunbookPrepareStep {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub description: String,
}

/// High-impact/irreversible final step inside a `ProjectRunbook` (always gated by `interrupt_before`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunbookCommitStep {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub irreversible: bool,
}

/// Project-scoped declarative 90/10 Runbook (must be explicitly authorized by user UI before execution).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRunbook {
    pub id: String,
    pub project_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub prepare_steps: Vec<RunbookPrepareStep>,
    pub commit_step: RunbookCommitStep,
    #[serde(default)]
    pub authorized_by_user: bool,
    #[serde(default)]
    pub authorized_at: Option<i64>,
    #[serde(default)]
    pub source_path: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Structured user decision for a `workflow_gate` checkpoint card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowGateDecision {
    Approve,
    EditAndContinue { overrides: serde_json::Value },
    Cancel,
}

impl WorkflowGateDecision {
    pub fn from_action(
        action: &str,
        overrides: Option<serde_json::Value>,
    ) -> anyhow::Result<Self> {
        match action.trim().to_ascii_lowercase().as_str() {
            "approve" | "approve_gate" | "allow" | "allow_once" | "continue" => Ok(Self::Approve),
            "edit_and_continue" | "edit" | "modify" => Ok(Self::EditAndContinue {
                overrides: overrides.unwrap_or_else(|| serde_json::json!({})),
            }),
            "cancel" | "cancel_gate" | "deny" | "reject" | "stop" => Ok(Self::Cancel),
            other => Err(anyhow::anyhow!("未知的工作流闸门决策: {}", other)),
        }
    }
}

pub const DEFAULT_MAX_AUTO_VERIFY_RETRIES: u8 = 2;
pub const MAX_AUTO_VERIFY_RETRIES_CAP: u8 = 5;
pub const DEFAULT_MAX_AUTO_ORCHESTRATOR_HOPS: u8 = 5;
pub const MIN_AUTO_ORCHESTRATOR_HOPS: u8 = 1;
pub const MAX_AUTO_ORCHESTRATOR_HOPS_CAP: u8 = 12;

pub fn default_max_auto_verify_retries_val() -> u8 {
    DEFAULT_MAX_AUTO_VERIFY_RETRIES
}

pub fn default_max_auto_orchestrator_hops_val() -> u8 {
    DEFAULT_MAX_AUTO_ORCHESTRATOR_HOPS
}

pub fn clamp_auto_verify_retries(val: u8) -> u8 {
    val.min(MAX_AUTO_VERIFY_RETRIES_CAP)
}

pub fn clamp_auto_orchestrator_hops(val: u8) -> u8 {
    val.clamp(MIN_AUTO_ORCHESTRATOR_HOPS, MAX_AUTO_ORCHESTRATOR_HOPS_CAP)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    pub description: String,
    pub default_mode: String, // auto | turbo
    pub init_script: Option<String>,
    #[serde(default)]
    pub default_instructions: String,
    /// First-class project kind: `"user"` (registered local repo/folder) or `"workspace"`
    /// (built-in non-git general workspace for research/planning tasks without a repo).
    #[serde(default = "default_project_kind")]
    pub kind: String,
    /// Optional deterministic verification gate command (user-controlled).
    #[serde(default)]
    pub verify_command: Option<String>,
    /// Project delivery policy once verification passes (user-controlled).
    #[serde(default)]
    pub delivery_policy: DeliveryPolicy,
    /// Optional project-level override of global `AppSettings.default_autonomy_level` (user-controlled).
    #[serde(default)]
    pub autonomy_override: Option<AutonomyLevel>,
    pub created_at: i64,
}

impl Project {
    pub fn is_builtin_workspace(&self) -> bool {
        self.kind == PROJECT_KIND_WORKSPACE || self.id == BUILTIN_WORKSPACE_PROJECT_ID
    }
}

/// First-class lifecycle status for a `Task` (`AGENTS.md §1.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    Standby,
    WaitingInput,
    Done,
    Error,
    Stopped,
    Archived,
}

impl TaskStatus {
    /// Live statuses (`running | queued | waiting_input`) as canonical DB strings for CAS checks.
    pub const LIVE_STATUS_STRS: &'static [&'static str] = &[
        Self::Running.as_str(),
        Self::Queued.as_str(),
        Self::WaitingInput.as_str(),
    ];

    /// All non-archived task statuses as canonical DB strings for archive CAS transitions.
    pub const NON_ARCHIVED_STATUS_STRS: &'static [&'static str] = &[
        Self::Queued.as_str(),
        Self::Running.as_str(),
        Self::Standby.as_str(),
        Self::WaitingInput.as_str(),
        Self::Done.as_str(),
        Self::Error.as_str(),
        Self::Stopped.as_str(),
    ];

    /// Non-archived, non-error statuses archived when disbanding a team (retains `error` members).
    pub const DISBAND_ARCHIVE_STATUS_STRS: &'static [&'static str] = &[
        Self::Queued.as_str(),
        Self::Running.as_str(),
        Self::Standby.as_str(),
        Self::WaitingInput.as_str(),
        Self::Done.as_str(),
        Self::Stopped.as_str(),
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Standby => "standby",
            Self::WaitingInput => "waiting_input",
            Self::Done => "done",
            Self::Error => "error",
            Self::Stopped => "stopped",
            Self::Archived => "archived",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "standby" => Some(Self::Standby),
            "waiting_input" | "waiting-input" => Some(Self::WaitingInput),
            "done" => Some(Self::Done),
            "error" => Some(Self::Error),
            "stopped" => Some(Self::Stopped),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::from_str_opt(raw)
    }

    /// True when the task expects a live worker or in-memory scheduler entry
    /// (`queued | running | waiting_input`).
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::WaitingInput)
    }

    /// Alias for [`Self::is_live`].
    pub const fn is_active(self) -> bool {
        self.is_live()
    }

    /// True when the task is actively running or queued for execution (`running | queued`).
    pub const fn is_running_or_queued(self) -> bool {
        matches!(self, Self::Running | Self::Queued)
    }

    /// True when the task has not reached any terminal state
    /// (`queued | running | waiting_input | standby`).
    pub const fn is_non_terminal(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Running | Self::WaitingInput | Self::Standby
        )
    }

    /// True when the task has reached any terminal state (`done | error | stopped | archived`).
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Error | Self::Stopped | Self::Archived
        )
    }

    /// True when the task is in a visible terminal state (`done | error | stopped`, excluding `archived`).
    pub const fn is_terminal_visible(self) -> bool {
        matches!(self, Self::Done | Self::Error | Self::Stopped)
    }

    /// True when the task has completed or been archived and must never be re-dispatched by recovery.
    pub const fn is_completed_or_archived(self) -> bool {
        matches!(self, Self::Done | Self::Archived)
    }

    /// True when the task is stopped or errored (`stopped | error`).
    pub const fn is_stopped_or_error(self) -> bool {
        matches!(self, Self::Stopped | Self::Error)
    }

    /// True when a settled/idle team member can be woken by an `@mention`
    /// (`done | stopped | standby | error`).
    pub const fn is_wakeable_team_member(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Stopped | Self::Standby | Self::Error
        )
    }
}

/// First-class lifecycle status for a `Team` (`AGENTS.md §1.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamStatus {
    Active,
    Paused,
    Completed,
    Disbanded,
}

impl TeamStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Disbanded => "disbanded",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "disbanded" => Some(Self::Disbanded),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::from_str_opt(raw)
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }

    /// True when a settled team (`paused | completed`) can be reactivated back to `active`.
    pub const fn is_resumable(self) -> bool {
        matches!(self, Self::Paused | Self::Completed)
    }

    /// True when a disbanded team can be restored (undo disbandment) back to `completed` or `paused`.
    pub const fn is_restorable(self) -> bool {
        matches!(self, Self::Disbanded)
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Disbanded)
    }
}

/// First-class provenance of a team's persisted conclusion (`AGENTS.md §1.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TeamConclusionSource {
    #[default]
    None,
    ExplicitBoard,
    AutoSynthesized,
}

impl TeamConclusionSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ExplicitBoard => "explicit_board",
            Self::AutoSynthesized => "auto_synthesized",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "explicit_board" | "explicit" => Self::ExplicitBoard,
            "auto_synthesized" | "auto" => Self::AutoSynthesized,
            _ => Self::None,
        }
    }
}

/// First-class workspace access mode for a task/team member (`AGENTS.md §1.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceAccessMode {
    #[default]
    ReadWrite,
    ReadOnly,
}

impl WorkspaceAccessMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadWrite => "read_write",
            Self::ReadOnly => "read_only",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read_only" | "readonly" | "read-only" | "ro" => Self::ReadOnly,
            _ => Self::ReadWrite,
        }
    }

    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::ReadOnly)
    }
}

/// Role of a member participating in a [`WorkspaceDeliverable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceParticipantAccess {
    OwnerRw,
    SharedRw,
    MountedRo,
}

/// Single member attached to a [`WorkspaceDeliverable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceParticipant {
    pub task_id: String,
    pub member_name: String,
    pub provider: String,
    pub status: String,
    pub access: WorkspaceParticipantAccess,
}

/// Deduplicated workspace delivery unit bridging one or more execution members (`Task`)
/// to a single concrete Git repository / working directory with authoritative ownership
/// for Diff, VerificationReceipt, CI state, PR, and Merge/Cleanup actions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDeliverable {
    pub workspace_key: String,
    pub project_id: String,
    pub project_name: String,
    pub project_path: String,
    pub owner_task_id: String,
    pub owner_member_name: String,
    pub owner_status: String,
    pub isolation_type: String,
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    pub pr_url: Option<String>,
    pub diff_files_count: i64,
    pub diff_additions: i64,
    pub diff_deletions: i64,
    pub git_context: Option<TaskGitContext>,
    pub latest_verification: Option<VerificationReceipt>,
    pub ci_state: Option<TaskCiState>,
    pub participants: Vec<WorkspaceParticipant>,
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
    pub mode: String,   // auto | turbo
    pub model: String,  // empty = follow global/agy default, or resolved model id
    #[serde(default = "default_provider_val")]
    pub provider: String, // agy | codex | claude
    pub isolation_type: String, // main_branch | worktree | shared | worktree_cleaned | direct
    pub workdir: String,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub merged_pr_head_sha: Option<String>,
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
    #[serde(default)]
    pub verify_retries_used: i64,
    #[serde(default)]
    pub inherit_workdir_from: Option<String>,
    #[serde(default)]
    pub workflow_run_id: Option<String>,
    #[serde(default)]
    pub workflow_step_id: Option<String>,
    #[serde(default)]
    pub access_mode: WorkspaceAccessMode,
    #[serde(default)]
    pub mounted_task_ids: Vec<String>,
    pub last_activity_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Task {
    /// Parses `self.status` into the strongly-typed [`TaskStatus`] enum.
    pub fn status_enum(&self) -> Option<TaskStatus> {
        TaskStatus::parse(&self.status)
    }

    /// Returns true when `self.status` matches the given [`TaskStatus`].
    pub fn has_status(&self, status: TaskStatus) -> bool {
        self.status_enum() == Some(status)
    }

    /// Returns true when this task is live (`queued | running | waiting_input`).
    pub fn is_live(&self) -> bool {
        self.status_enum().is_some_and(TaskStatus::is_live)
    }

    /// Returns true when this task is `running` or `queued`.
    pub fn is_running_or_queued(&self) -> bool {
        self.status_enum()
            .is_some_and(TaskStatus::is_running_or_queued)
    }

    /// Returns true when this task is non-terminal (`queued | running | waiting_input | standby`).
    pub fn is_non_terminal(&self) -> bool {
        self.status_enum().is_some_and(TaskStatus::is_non_terminal)
    }

    /// Returns true when this task has reached a terminal state (`done | error | stopped | archived`).
    pub fn is_terminal(&self) -> bool {
        self.status_enum().is_some_and(TaskStatus::is_terminal)
    }

    /// Returns true when this task is in a visible terminal state (`done | error | stopped`).
    pub fn is_terminal_visible(&self) -> bool {
        self.status_enum()
            .is_some_and(TaskStatus::is_terminal_visible)
    }

    /// Returns true when this task is `done` or `archived`.
    pub fn is_completed_or_archived(&self) -> bool {
        self.status_enum()
            .is_some_and(TaskStatus::is_completed_or_archived)
    }

    /// Returns whether this task owns a dedicated Git feature-branch workspace
    /// (`main_branch` in main repo dir OR isolated `worktree`).
    pub fn owns_feature_branch_workspace(&self) -> bool {
        is_feature_branch_isolation(&self.isolation_type)
    }

    /// Returns whether this task currently occupies the project's main directory on a feature branch.
    pub fn is_main_branch_workspace(&self) -> bool {
        is_main_branch_isolation(&self.isolation_type)
    }

    /// Returns whether this task owns an isolated Git worktree directory on disk.
    pub fn is_isolated_worktree(&self) -> bool {
        is_worktree_isolation(&self.isolation_type)
    }

    /// Returns whether this task's workspace has been cleaned/released.
    pub fn is_workspace_cleaned(&self) -> bool {
        is_cleaned_isolation(&self.isolation_type)
    }

    /// Returns whether this task owns/tracks workspace code diffs.
    /// Team members sharing another member's workspace (`team_id.is_some() && isolation_type == "shared"`,
    /// such as a Prompt-constrained code reviewer) do not duplicate the owner's diff stats, and
    /// tasks whose workspace was already cleaned (`worktree_cleaned`) do not inherit main-repo diffs,
    /// while standalone DAG tasks inheriting an upstream workdir still track their own diffs.
    pub fn tracks_code_diff(&self) -> bool {
        self.isolation_type != ISOLATION_WORKTREE_CLEANED
            && !self.access_mode.is_read_only()
            && !(self.team_id.is_some() && self.isolation_type == ISOLATION_SHARED)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: String,
    pub title: String,
    pub goal: String,
    /// `active` | `paused` | `completed` | `disbanded`
    pub status: String,
    pub max_handoff_rounds: i64,
    pub handoff_rounds_used: i64,
    #[serde(default)]
    pub conclusion_markdown: String,
    #[serde(default)]
    pub conclusion_source: TeamConclusionSource,
    #[serde(default)]
    pub conclusion_author: String,
    #[serde(default)]
    pub conclusion_updated_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Team {
    /// Parses `self.status` into the strongly-typed [`TeamStatus`] enum.
    pub fn status_enum(&self) -> Option<TeamStatus> {
        TeamStatus::parse(&self.status)
    }

    /// Returns true when `self.status` matches the given [`TeamStatus`].
    pub fn has_status(&self, status: TeamStatus) -> bool {
        self.status_enum() == Some(status)
    }

    /// Returns true when this team is currently `active`.
    pub fn is_active(&self) -> bool {
        self.has_status(TeamStatus::Active)
    }

    /// Returns true when this team is `disbanded`.
    pub fn is_disbanded(&self) -> bool {
        self.has_status(TeamStatus::Disbanded)
    }

    /// Returns true when this team is settled (`paused | completed`) and resumable.
    pub fn is_resumable(&self) -> bool {
        self.status_enum().is_some_and(TeamStatus::is_resumable)
    }

    /// Returns true when this team is `disbanded` and eligible for restore (undo disbandment).
    pub fn is_restorable(&self) -> bool {
        self.status_enum().is_some_and(TeamStatus::is_restorable)
    }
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
    #[serde(default)]
    pub is_conclusion: bool,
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
pub struct TeamPage {
    pub items: Vec<TeamDetail>,
    pub total: i64,
    pub has_more: bool,
}

/// Strongly-typed kind for a persisted upstream context source (`task_context_refs`, schema v24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextSourceKind {
    Task,
    Team,
}

impl ContextSourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Team => "team",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "task" => Some(Self::Task),
            "team" => Some(Self::Team),
            _ => None,
        }
    }
}

/// Persisted reference linking a downstream task to an upstream task or team conclusion.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSourceRef {
    pub kind: ContextSourceKind,
    pub id: String,
}

impl ContextSourceRef {
    pub fn task(id: impl Into<String>) -> Self {
        Self {
            kind: ContextSourceKind::Task,
            id: id.into(),
        }
    }

    pub fn team(id: impl Into<String>) -> Self {
        Self {
            kind: ContextSourceKind::Team,
            id: id.into(),
        }
    }

    /// Formats a canonical reference token (`<task_id>` or `team:<team_id>`).
    pub fn canonical_token(&self) -> String {
        match self.kind {
            ContextSourceKind::Task => self.id.clone(),
            ContextSourceKind::Team => format!("team:{}", self.id),
        }
    }

    /// Parses a raw token into `(ContextSourceKind, raw_id)` (supports `"team:<id>"` prefix).
    pub fn parse_raw(raw: &str) -> Option<(ContextSourceKind, String)> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(rest) = trimmed
            .strip_prefix("team:")
            .or_else(|| trimmed.strip_prefix("TEAM:"))
        {
            let id = rest.trim();
            if id.is_empty() {
                None
            } else {
                Some((ContextSourceKind::Team, id.to_string()))
            }
        } else {
            Some((ContextSourceKind::Task, trimmed.to_string()))
        }
    }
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
    pub isolation: Option<String>,
    /// Optional member name in the same team whose workdir/worktree this member shares
    /// (typically a read-only reviewer inspecting a coder's live worktree).
    #[serde(default)]
    pub share_workdir_with: Option<String>,
    /// Explicit workspace access mode (`read_write` default | `read_only` hard write lock).
    #[serde(default)]
    pub access_mode: WorkspaceAccessMode,
    /// Optional list of prior member names whose materialized worktrees should be mounted
    /// read-only into this member (ideal for cross-repo reviewers).
    #[serde(default)]
    pub mount_members: Vec<String>,
    #[serde(default)]
    pub native_team: bool,
    /// If `false`, the member is registered idle/asleep until woken by an `@mention`
    /// or `depends_on` completion. Defaults to `true`.
    #[serde(default = "default_true")]
    pub start_immediately: bool,
    #[serde(default)]
    pub depends_on_members: Vec<String>,
    /// Optional member-specific upstream task IDs (or `"team:<team_id>"`) whose conclusions
    /// are automatically injected into this member's cold-start prompt.
    #[serde(default)]
    pub context_from_task_ids: Vec<String>,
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
    /// Optional team-level default project (ID, name, or local path). Inherited by members
    /// that omit `project` so code-repository teams never silently fall back to General.
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub max_handoff_rounds: Option<i64>,
    /// Optional team-wide upstream task IDs (or `"team:<team_id>"`) whose conclusions and
    /// full output artifact paths are automatically inherited by every member.
    #[serde(default)]
    pub context_from_task_ids: Vec<String>,
    /// Optional external upstream task IDs that must finish (`done`) before the team's
    /// immediate members start executing (also auto-injecting their conclusions).
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Optional parent `WorkflowRun` ID when this team executes a step of a persisted workflow.
    #[serde(default)]
    pub workflow_run_id: Option<String>,
    /// Optional parent `WorkflowStep` ID inside `workflow_run_id` (defaults to the run's current
    /// step when `workflow_run_id` is provided without `workflow_step_id`).
    #[serde(default)]
    pub workflow_step_id: Option<String>,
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
    pub default_worker_mode: String, // auto | turbo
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
    #[serde(default)]
    pub default_autonomy_level: AutonomyLevel,
    #[serde(default = "default_max_auto_verify_retries_val")]
    pub max_auto_verify_retries: u8,
    #[serde(default = "default_max_auto_orchestrator_hops_val")]
    pub max_auto_orchestrator_hops: u8,
    #[serde(default = "default_true")]
    pub auto_settle_stalled_tools: bool,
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
            default_autonomy_level: AutonomyLevel::default(),
            max_auto_verify_retries: default_max_auto_verify_retries_val(),
            max_auto_orchestrator_hops: default_max_auto_orchestrator_hops_val(),
            auto_settle_stalled_tools: true,
        }
    }
}

/// Normalizes any raw permission mode string via the single Fail-Closed parser
/// (`PermissionMode::parse`): unknown, empty, or corrupted inputs ALWAYS tighten to `"auto"`.
pub fn normalize_mode(mode: &str) -> &'static str {
    crate::worker::permission::PermissionMode::parse(mode).as_str()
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

/// Explicit semantic scope describing what Git range a [`DiffResult`] represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    /// Live uncommitted / unmerged changes relative to the active base reference (`merge-base` or `HEAD`).
    #[default]
    Working,
    /// Worktree feature branch has already been merged into `base_branch`; showing its historical branch diff.
    MergedBranch,
    /// Direct-mode task committed changes on the branch; showing commits since its launch baseline.
    CommittedDirect,
    /// Task does not own workspace diffs (e.g. shared team reviewer or cleaned worktree).
    NotTracked,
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
    #[serde(default)]
    pub scope: DiffScope,
    #[serde(default)]
    pub base_ref: Option<String>,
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
    #[serde(default)]
    pub branch_merged: bool,
}

/// Read-only remote PR metadata returned by hosting provider CLI (`gh pr view`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemotePrInfo {
    pub url: Option<String>,
    /// Canonical lowercase state: `"open" | "merged" | "closed"`.
    pub state: String,
    /// RFC3339 merge timestamp reported by `gh pr view --json mergedAt`, if merged.
    #[serde(default)]
    pub merged_at: Option<String>,
    /// Commit SHA at the tip of the PR head branch when queried/merged.
    pub head_ref_oid: Option<String>,
}

impl RemotePrInfo {
    /// Returns `true` only when the remote PR state is canonically `"merged"`.
    pub fn is_merged(&self) -> bool {
        self.state.eq_ignore_ascii_case("merged")
    }

    /// Returns `true` only when the remote PR state is canonically `"open"`.
    pub fn is_open(&self) -> bool {
        self.state.eq_ignore_ascii_case("open")
    }
}

/// First-class aggregated remote CI status for a PR-linked task (`AGENTS.md §1.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CiStatus {
    Pending,
    Passing,
    Failing,
    #[default]
    Unknown,
}

impl CiStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Passing => "passing",
            Self::Failing => "failing",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" | "running" | "in_progress" | "queued" => Some(Self::Pending),
            "passing" | "pass" | "success" => Some(Self::Passing),
            "failing" | "fail" | "failure" | "error" => Some(Self::Failing),
            "unknown" | "none" => Some(Self::Unknown),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Self {
        Self::from_str_opt(raw).unwrap_or(Self::Unknown)
    }
}

/// Single check entry parsed from `gh pr checks --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePrCheckItem {
    pub name: String,
    #[serde(default)]
    pub workflow: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub link: Option<String>,
}

/// Aggregated result of stage-1 read-only `gh pr checks` probing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePrChecks {
    pub status: CiStatus,
    pub total_checks: usize,
    pub passed_checks: usize,
    pub failed_checks: usize,
    pub pending_checks: usize,
    #[serde(default)]
    pub failed_check_names: Vec<String>,
    /// First numeric GitHub Actions run ID extracted from a failing check link, if any.
    #[serde(default)]
    pub primary_failed_run_id: Option<String>,
    #[serde(default)]
    pub checks: Vec<RemotePrCheckItem>,
}

/// Persisted per-task remote CI snapshot (`task_ci_states` table, schema v18).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCiState {
    pub task_id: String,
    #[serde(default)]
    pub pr_url: Option<String>,
    pub head_sha: String,
    pub status: CiStatus,
    pub total_checks: i64,
    pub passed_checks: i64,
    pub failed_checks: i64,
    pub pending_checks: i64,
    #[serde(default)]
    pub failed_check_names: Vec<String>,
    #[serde(default)]
    pub failure_summary: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub heal_blocked_reason: Option<String>,
    #[serde(default)]
    pub heal_attempts_for_sha: i64,
    #[serde(default)]
    pub last_healed_sha: Option<String>,
    pub checked_at: i64,
    pub updated_at: i64,
}

/// First-class lifecycle status for a persisted background worktree cleanup job (schema v23).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeCleanupJobStatus {
    Pending,
    Running,
    Done,
    Preserved,
    Cancelled,
    Failed,
}

impl WorktreeCleanupJobStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Preserved => "preserved",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "done" => Some(Self::Done),
            "preserved" => Some(Self::Preserved),
            "cancelled" | "canceled" => Some(Self::Cancelled),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Self {
        Self::from_str_opt(raw).unwrap_or(Self::Pending)
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Preserved | Self::Cancelled | Self::Failed
        )
    }
}

/// Persistent background worktree cleanup job (`pending_worktree_cleanups`, schema v23).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingWorktreeCleanupJob {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub team_id: Option<String>,
    pub workdir: String,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub owner_task_ids: Vec<String>,
    #[serde(default)]
    pub member_task_ids: Vec<String>,
    #[serde(default)]
    pub member_labels: Vec<String>,
    pub status: WorktreeCleanupJobStatus,
    #[serde(default)]
    pub reason: Option<String>,
    pub attempts: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Structured reason why a worktree is verified safe to remove and archive.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeCleanupSafeReason {
    AlreadyMissing,
    NoUnmergedChanges,
    PrMerged,
}

/// Structured Fail-Closed reason why a worktree must be preserved.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeCleanupBlockReason {
    SharedWithActiveTask,
    NotAGitRepo,
    WorktreeDirty,
    PrStillOpen,
    PrClosedUnmerged,
    LocalCommitsAfterPrMerge,
    UnmergedChanges,
}

/// Single-source-of-truth safety verdict for removing a task's isolated worktree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCleanupSafety {
    pub safe: bool,
    #[serde(default)]
    pub safe_reason: Option<WorktreeCleanupSafeReason>,
    #[serde(default)]
    pub block_reason: Option<WorktreeCleanupBlockReason>,
    pub detail: String,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_state: Option<String>,
    #[serde(default)]
    pub verified_head_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CleanedWorktreeItem {
    pub task_id: String,
    pub project: String,
    pub title: String,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    pub reason: WorktreeCleanupSafeReason,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkippedWorktreeCleanupItem {
    pub task_id: String,
    pub project: String,
    pub title: String,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_state: Option<String>,
    pub reason: WorktreeCleanupBlockReason,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CleanupMergedWorktreesReport {
    pub dry_run: bool,
    pub scanned_count: usize,
    pub cleaned: Vec<CleanedWorktreeItem>,
    pub skipped: Vec<SkippedWorktreeCleanupItem>,
    #[serde(default)]
    pub errors: Vec<String>,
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
    pub mode: Option<String>,      // auto | turbo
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

/// First-class lifecycle status for a committed `BacklogItem` (`AGENTS.md §1.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BacklogStatus {
    #[default]
    Pending,
    InProgress,
    Blocked,
    Done,
    Cancelled,
}

impl BacklogStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" | "todo" | "open" => Some(Self::Pending),
            "in_progress" | "in-progress" | "inprogress" | "doing" | "active" => {
                Some(Self::InProgress)
            }
            "blocked" => Some(Self::Blocked),
            "done" | "completed" => Some(Self::Done),
            "cancelled" | "canceled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::from_str_opt(raw)
    }

    pub const fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::InProgress | Self::Blocked)
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }

    /// Explicit first-class state transition guard:
    /// - Open states (`Pending | InProgress | Blocked`) may transition to any state.
    /// - `Done` may reopen to `Pending` or `InProgress` (cannot jump directly to `Cancelled`).
    /// - `Cancelled` may reopen to `Pending` (cannot jump directly to `Done` or `InProgress`).
    /// - Self-transition is always allowed as an idempotent no-op.
    pub const fn can_transition_to(self, next: Self) -> bool {
        if self as u8 == next as u8 {
            return true;
        }
        match self {
            Self::Pending | Self::InProgress | Self::Blocked => true,
            Self::Done => matches!(next, Self::Pending | Self::InProgress),
            Self::Cancelled => matches!(next, Self::Pending),
        }
    }
}

/// First-class priority level for a committed `BacklogItem`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BacklogPriority {
    P0,
    #[default]
    P1,
    P2,
}

impl BacklogPriority {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::P0 => "p0",
            Self::P1 => "p1",
            Self::P2 => "p2",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "p0" | "high" | "urgent" | "critical" => Some(Self::P0),
            "p1" | "medium" | "normal" => Some(Self::P1),
            "p2" | "low" => Some(Self::P2),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::from_str_opt(raw)
    }

    pub const fn rank(self) -> i64 {
        match self {
            Self::P0 => 0,
            Self::P1 => 1,
            Self::P2 => 2,
        }
    }
}

/// Project-scoped committed backlog item (Project Backlog ledger).
///
/// Anti-noise invariant: only explicitly user-committed items may be persisted here;
/// speculative LLM suggestions or transient intermediate subtasks must NOT enter the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BacklogItem {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub title: String,
    pub description: String,
    pub status: BacklogStatus,
    pub priority: BacklogPriority,
    /// Concise commitment basis proving explicit user sign-off (anti-noise guard).
    pub user_commitment: String,
    #[serde(default)]
    pub linked_task_id: Option<String>,
    #[serde(default)]
    pub linked_team_id: Option<String>,
    #[serde(default)]
    pub linked_workflow_run_id: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub completed_at: Option<i64>,
}

/// First-class lightweight continuation contract registered when Master dispatches an
/// intermediate step (`dispatch_task` / `send_to_task` / `create_team` / `post_team_message`)
/// or dynamically attaches/updates a follow-up goal while tasks/teams are running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingContinuation {
    pub id: String,
    pub session_id: String,
    /// Task IDs or `"team:<team_id>"` entities whose completion triggers this continuation.
    pub trigger_ids: Vec<String>,
    /// Concise natural-language description of what remains after the trigger finishes.
    pub goal: String,
    #[serde(default)]
    pub backlog_item_id: Option<String>,
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// Strategy when dynamically attaching a continuation goal to a trigger that already has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContinuationUpdateMode {
    /// Append new goal instructions onto any existing pending continuation for the same triggers.
    #[default]
    Append,
    /// Replace any existing pending continuation goal for the same triggers.
    Replace,
}

impl ContinuationUpdateMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Replace => "replace",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "append" | "add" | "merge" => Some(Self::Append),
            "replace" | "overwrite" | "set" => Some(Self::Replace),
            _ => None,
        }
    }
}

/// Outcome of dynamically attaching a continuation goal to running or settling tasks/teams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachContinuationOutcome {
    /// Registered a new pending continuation bound to active or in-flight trigger(s).
    Attached,
    /// Updated (appended or replaced) an existing pending continuation for the same trigger(s).
    Updated,
    /// All target trigger(s) have already settled cleanly (no future callback will arrive).
    AlreadySettled,
}

/// Structured result returned by `attach_continuation_goal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachContinuationResult {
    pub outcome: AttachContinuationOutcome,
    #[serde(default)]
    pub continuation_id: Option<String>,
    pub active_triggers: Vec<String>,
    pub already_settled_triggers: Vec<String>,
    pub goal: String,
    #[serde(default)]
    pub backlog_item_id: Option<String>,
    /// True when the caller requested immediate wakeup for an already-settled target and
    /// a synthetic callback was enqueued to Master.
    #[serde(default)]
    pub immediate_wakeup_dispatched: bool,
}

// ============================================================================
// Orthogonal Task / Team Business-Closure & Archive/Disband Safety Models
// ============================================================================

/// Orthogonal business-closure stage distinct from execution-turn `TaskStatus` (`AGENTS.md §1.2`).
///
/// `TaskStatus::Done` strictly preserves execution convergence ("current worker turn finished").
/// `TaskClosureStage` indicates whether the broader business matter (active long-horizon
/// workflow, pending continuation goal, or unmerged worktree / open PR acceptance) is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskClosureStage {
    /// Execution turn is still live or awaiting wake-up (`queued | running | waiting_input | standby`).
    InProgress,
    /// Bound to a non-terminal long-horizon `WorkflowRun` or an unconsumed `PendingContinuation`.
    OrchestrationActive,
    /// Execution turn converged (`done`), but code changes / worktree / PR remain unmerged or pending acceptance.
    PendingAcceptance,
    /// Execution turn stopped or errored without active orchestration bindings.
    NeedsAttention,
    /// Execution converged (`done`) with no active planning or unmerged delivery blockers.
    Closed,
    /// Already archived (`TaskStatus::Archived`).
    Archived,
}

/// Orthogonal business-closure stage for a collaboration `Team`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamClosureStage {
    /// Team still has live, waiting-input, or standby members.
    InProgress,
    /// Team or a member is bound to a non-terminal `WorkflowRun` or an unconsumed `PendingContinuation`.
    OrchestrationActive,
    /// Team execution converged (`completed`), but one or more member worktrees / PRs / diffs remain unmerged.
    PendingAcceptance,
    /// Team is paused or has errored/stopped members requiring review.
    NeedsAttention,
    /// Team completed with no active planning bindings and no unmerged worktree / pending acceptance.
    Closed,
    /// Already disbanded (`TeamStatus::Disbanded`).
    Disbanded,
}

/// Shared risk tier for task archival and team disbandment preflight evaluations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveRiskLevel {
    /// Safe for silent / one-click archival or batch cleanup.
    Safe,
    /// Unmerged code / open PR / pending acceptance: auto-skipped by default in batch cleanup,
    /// requires explicit confirmation on single-item action.
    HighRisk,
    /// Hard-protected active execution or long-horizon planning binding (`ActiveWorkflow`,
    /// `PendingContinuation`, `WaitingInput`, `Standby`, `RunningOrQueued`): unconditionally
    /// skipped in batch cleanup and requires explicit high-risk confirmation on single-item action.
    Protected,
}

/// Structured reason why archiving a task carries risk or is auto-protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskArchiveRiskReason {
    ActiveWorkflow,
    PendingContinuation,
    WaitingInput,
    Standby,
    RunningOrQueued,
    UnmergedWorktree,
    OpenPr,
    UnreviewedChanges,
}

impl TaskArchiveRiskReason {
    /// Hard-protected reasons unconditionally auto-skipped during batch "Archive Done" operations.
    pub const fn is_hard_protected(self) -> bool {
        matches!(
            self,
            Self::ActiveWorkflow
                | Self::PendingContinuation
                | Self::WaitingInput
                | Self::Standby
                | Self::RunningOrQueued
        )
    }

    pub const fn is_delivery_pending(self) -> bool {
        matches!(
            self,
            Self::UnmergedWorktree | Self::OpenPr | Self::UnreviewedChanges
        )
    }
}

/// Preflight assessment for archiving a single task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskArchivePreflight {
    pub task_id: String,
    pub task_title: String,
    pub status: String,
    pub closure_stage: TaskClosureStage,
    pub risk_level: ArchiveRiskLevel,
    /// True when this task is eligible for automatic batch archival ("归档已完成").
    pub safe_for_batch_archive: bool,
    /// True when single-task archiving should prompt for explicit user confirmation.
    pub requires_confirmation: bool,
    pub reasons: Vec<TaskArchiveRiskReason>,
    #[serde(default)]
    pub active_workflow_ids: Vec<String>,
    #[serde(default)]
    pub pending_continuation_ids: Vec<String>,
    pub detail: String,
}

/// Structured outcome of `archive_task_safe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveTaskOutcome {
    pub archived: bool,
    pub forced: bool,
    pub preflight: TaskArchivePreflight,
}

/// Single skipped task entry reported by `archive_completed_tasks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedArchiveTaskItem {
    pub task_id: String,
    pub project: String,
    pub title: String,
    pub status: String,
    pub closure_stage: TaskClosureStage,
    pub risk_level: ArchiveRiskLevel,
    pub reasons: Vec<TaskArchiveRiskReason>,
    pub detail: String,
}

/// Structured report returned by safe batch archiving (`archive_completed_tasks`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchArchiveReport {
    pub archived_count: usize,
    pub skipped_count: usize,
    pub protected_skipped_count: usize,
    pub unmerged_skipped_count: usize,
    pub archived_ids: Vec<String>,
    pub skipped: Vec<SkippedArchiveTaskItem>,
}

/// Structured reason why disbanding a collaboration team carries risk or blocks silent cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamDisbandRiskReason {
    ActiveWorkflow,
    PendingContinuation,
    ActiveMembers,
    WaitingInputMembers,
    StandbyMembers,
    UnmergedWorktree,
    OpenPr,
    UnreviewedChanges,
}

impl TeamDisbandRiskReason {
    pub const fn is_hard_protected(self) -> bool {
        matches!(
            self,
            Self::ActiveWorkflow
                | Self::PendingContinuation
                | Self::ActiveMembers
                | Self::WaitingInputMembers
                | Self::StandbyMembers
        )
    }

    pub const fn is_delivery_pending(self) -> bool {
        matches!(
            self,
            Self::UnmergedWorktree | Self::OpenPr | Self::UnreviewedChanges
        )
    }
}

/// Per-member risk summary attached to `TeamDisbandPreflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamDisbandMemberRisk {
    pub task_id: String,
    pub member_name: String,
    pub status: String,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    pub reasons: Vec<TaskArchiveRiskReason>,
}

/// Preflight assessment for disbanding a collaboration team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamDisbandPreflight {
    pub team_id: String,
    pub team_title: String,
    pub status: String,
    pub closure_stage: TeamClosureStage,
    pub risk_level: ArchiveRiskLevel,
    /// True only when this completed team can be safely auto-disbanded without confirmation.
    pub safe_for_batch_cleanup: bool,
    /// True when disbanding should surface a high-risk warning confirmation.
    pub requires_high_risk_confirmation: bool,
    pub reasons: Vec<TeamDisbandRiskReason>,
    #[serde(default)]
    pub active_workflow_ids: Vec<String>,
    #[serde(default)]
    pub pending_continuation_ids: Vec<String>,
    #[serde(default)]
    pub affected_members: Vec<TeamDisbandMemberRisk>,
    pub detail: String,
}

/// Structured outcome of `disband_team_safe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisbandTeamOutcome {
    pub disbanded: bool,
    pub forced: bool,
    #[serde(default)]
    pub team: Option<Team>,
    pub preflight: TeamDisbandPreflight,
}

/// Single skipped team entry reported by `disband_completed_teams`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedDisbandTeamItem {
    pub team_id: String,
    pub title: String,
    pub status: String,
    pub closure_stage: TeamClosureStage,
    pub risk_level: ArchiveRiskLevel,
    pub reasons: Vec<TeamDisbandRiskReason>,
    pub detail: String,
}

/// Structured report returned by safe batch cleanup of completed teams (`disband_completed_teams`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDisbandTeamsReport {
    pub disbanded_count: usize,
    pub skipped_count: usize,
    pub protected_skipped_count: usize,
    pub unmerged_skipped_count: usize,
    pub disbanded_ids: Vec<String>,
    pub skipped: Vec<SkippedDisbandTeamItem>,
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

    #[test]
    fn test_normalize_mode_strictly_fail_closed_never_escalates_to_turbo() {
        for explicit_turbo in ["turbo", "TURBO", "  turbo ", "bypass", "bypass-permissions", "bypassPermissions"] {
            assert_eq!(normalize_mode(explicit_turbo), "turbo");
        }
        for safe_or_invalid in [
            "",
            "   ",
            "auto",
            "AUTO",
            "plan",
            "read-only",
            "accept-edits",
            "acceptEdits",
            "turb0",
            "turbo-max",
            "yolo",
            "full-access",
            "root",
            "unknown_mode",
        ] {
            assert_eq!(
                normalize_mode(safe_or_invalid),
                "auto",
                "normalize_mode({:?}) must Fail-Closed to \"auto\"",
                safe_or_invalid
            );
        }
    }

    #[test]
    fn test_task_and_team_status_predicates() {
        assert!(TaskStatus::Queued.is_live());
        assert!(TaskStatus::Running.is_live());
        assert!(TaskStatus::WaitingInput.is_live());
        assert!(!TaskStatus::Standby.is_live());
        assert!(!TaskStatus::Done.is_live());

        assert!(TaskStatus::Running.is_running_or_queued());
        assert!(TaskStatus::Queued.is_running_or_queued());
        assert!(!TaskStatus::WaitingInput.is_running_or_queued());

        assert!(TaskStatus::Standby.is_non_terminal());
        assert!(!TaskStatus::Standby.is_terminal());
        assert!(TaskStatus::Done.is_terminal());
        assert!(TaskStatus::Archived.is_terminal());
        assert!(TaskStatus::Done.is_terminal_visible());
        assert!(TaskStatus::Error.is_terminal_visible());
        assert!(TaskStatus::Stopped.is_terminal_visible());
        assert!(!TaskStatus::Archived.is_terminal_visible());

        assert!(TaskStatus::Stopped.is_stopped_or_error());
        assert!(TaskStatus::Error.is_stopped_or_error());
        assert!(!TaskStatus::Done.is_stopped_or_error());

        for wakeable in [
            TaskStatus::Done,
            TaskStatus::Stopped,
            TaskStatus::Standby,
            TaskStatus::Error,
        ] {
            assert!(wakeable.is_wakeable_team_member());
        }
        for non_wakeable in [
            TaskStatus::Queued,
            TaskStatus::Running,
            TaskStatus::WaitingInput,
            TaskStatus::Archived,
        ] {
            assert!(!non_wakeable.is_wakeable_team_member());
        }

        assert_eq!(TaskStatus::LIVE_STATUS_STRS.len(), 3);
        assert_eq!(TaskStatus::NON_ARCHIVED_STATUS_STRS.len(), 7);
        assert_eq!(TaskStatus::DISBAND_ARCHIVE_STATUS_STRS.len(), 6);

        assert!(TeamStatus::Active.is_active());
        assert!(!TeamStatus::Paused.is_active());
        assert!(TeamStatus::Paused.is_resumable());
        assert!(TeamStatus::Completed.is_resumable());
        assert!(!TeamStatus::Active.is_resumable());
        assert!(!TeamStatus::Disbanded.is_resumable());
    }
}
