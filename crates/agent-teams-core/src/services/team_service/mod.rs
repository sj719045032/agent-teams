//! Multi-agent team collaboration bus, `@mention` wakeup, lifecycle convergence, and safe
//! disbandment service (`TeamService`).

mod board;
mod creation;
mod disband;
mod disband_guard;
mod helpers;
mod lifecycle;

pub use disband_guard::{evaluate_team_disband_preflight, format_team_risk_reason_label};
pub use lifecycle::synthesize_team_conclusion;

pub use helpers::{
    derive_team_mcp_url, extract_mentions, sanitize_member_name, DEFAULT_DISBANDED_TEAMS_LIMIT,
    DEFAULT_MAX_HANDOFF_ROUNDS, MAX_DISBANDED_TEAMS_PAGE_LIMIT, MAX_MEMBERS_PER_TEAM,
};
pub(crate) use helpers::{
    build_team_member_preamble_for_db, build_team_peer_extra_dirs_for_db,
    emit_teams_changed_for_db, list_disbanded_team_details_for_db, list_team_details_for_db,
    refresh_transient_team_context_in_prompt,
};

use crate::db::Database;
use crate::host::HostBridge;
use crate::models::{TeamDetail, TeamPage};
use crate::scheduler::TaskScheduler;
use crate::services::approval_service::ApprovalService;
use crate::services::continuation_service::{ContinuationService, MasterContinuationEngine};
use crate::services::git_service::GitService;
use crate::services::report_batch::CallbackSignal;
use crate::services::task_context_service::TaskContextService;
use crate::services::task_service::TaskService;
use crate::services::worktree_cleanup_service::WorktreeCleanupService;
use crate::services::KeyedLockMap;
use anyhow::{anyhow, Result};
use crate::services::watchdog::StallAlertTracker;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Explicit dependency bundle for constructing [`TeamService`].
pub struct TeamServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub runtime: tokio::runtime::Handle,
    pub scheduler: Arc<TaskScheduler>,
    pub continuation: Arc<MasterContinuationEngine>,
    pub stall_alerts: Arc<StallAlertTracker>,
    pub mcp_url: Arc<Mutex<String>>,
    pub team_mcp_secret: Arc<Mutex<String>>,
    pub project_git_locks: Arc<KeyedLockMap>,
    pub team_locks: Arc<KeyedLockMap>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub approval_service: Arc<ApprovalService>,
    pub task_service: Arc<TaskService>,
    pub git_service: Arc<GitService>,
    pub continuation_service: Arc<ContinuationService>,
    pub worktree_cleanup_service: Arc<WorktreeCleanupService>,
    pub task_context_service: Arc<TaskContextService>,
}

/// Multi-agent team collaboration bus, `@mention` wakeup, lifecycle convergence, and safe
/// disbandment service (`TeamService`).
pub struct TeamService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    runtime: tokio::runtime::Handle,
    scheduler: Arc<TaskScheduler>,
    continuation: Arc<MasterContinuationEngine>,
    stall_alerts: Arc<StallAlertTracker>,
    mcp_url: Arc<Mutex<String>>,
    team_mcp_secret: Arc<Mutex<String>>,
    project_git_locks: Arc<KeyedLockMap>,
    team_locks: Arc<KeyedLockMap>,
    system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    approval_service: Arc<ApprovalService>,
    task_service: Arc<TaskService>,
    git_service: Arc<GitService>,
    continuation_service: Arc<ContinuationService>,
    worktree_cleanup_service: Arc<WorktreeCleanupService>,
    task_context_service: Arc<TaskContextService>,
}

impl TeamService {
    pub fn new(deps: TeamServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            runtime: deps.runtime,
            scheduler: deps.scheduler,
            continuation: deps.continuation,
            stall_alerts: deps.stall_alerts,
            mcp_url: deps.mcp_url,
            team_mcp_secret: deps.team_mcp_secret,
            project_git_locks: deps.project_git_locks,
            team_locks: deps.team_locks,
            system_callback_tx: deps.system_callback_tx,
            approval_service: deps.approval_service,
            task_service: deps.task_service,
            git_service: deps.git_service,
            continuation_service: deps.continuation_service,
            worktree_cleanup_service: deps.worktree_cleanup_service,
            task_context_service: deps.task_context_service,
        }
    }

    pub fn emit_teams_changed(&self) {
        emit_teams_changed_for_db(&self.db, self.host.as_ref());
    }

    pub fn team_mcp_url_for_task(&self, team_id: &str, task_id: &str) -> Option<String> {
        let base = self
            .mcp_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let secret = self
            .team_mcp_secret
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        derive_team_mcp_url(&base, &secret, team_id, task_id)
    }

    pub fn build_team_peer_extra_dirs(
        &self,
        team_id: &str,
        self_task_id: &str,
        self_workdir: &str,
    ) -> Vec<String> {
        build_team_peer_extra_dirs_for_db(&self.db, team_id, self_task_id, self_workdir)
    }

    pub fn build_team_member_preamble(
        &self,
        team_id: &str,
        self_task_id: &str,
        member_name: &str,
    ) -> String {
        build_team_member_preamble_for_db(&self.db, team_id, self_task_id, member_name)
    }

    pub fn list_team_details(&self) -> Result<Vec<TeamDetail>> {
        list_team_details_for_db(&self.db)
    }

    pub fn list_disbanded_team_details(
        &self,
        limit: i64,
        offset: i64,
        search: Option<&str>,
    ) -> Result<TeamPage> {
        list_disbanded_team_details_for_db(&self.db, limit, offset, search)
    }

    pub fn get_team_detail(&self, team_id: &str) -> Result<TeamDetail> {
        let team = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        let members = self.db.list_tasks_for_team(&team.id)?;
        let messages = self.db.list_team_messages(&team.id, None, 200)?;
        Ok(TeamDetail {
            team,
            members,
            messages,
        })
    }
}
