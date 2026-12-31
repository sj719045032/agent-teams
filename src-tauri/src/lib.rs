use agent_teams_core::db::Database;
use agent_teams_core::diagnostics::DiagnosticExportResult;
use agent_teams_core::host::HostBridge;
use agent_teams_core::logging;
use agent_teams_core::master;
use agent_teams_core::mcp;
use agent_teams_core::migrations::{MasterSession, TelemetrySummary, UiActionStat};
use agent_teams_core::models::{
    self, data_dir, AppSettings, Attachment, AutonomyLevel, CreatePrResult,
    DeliveryAction, DeliveryOutcome, DeliveryPolicy, DiffResult, DispatchTaskInput, HealthStatus,
    MasterMessage, MergeResult, ModelInfo, Project, ProjectRunbook, PushBranchResult, Task,
    TaskCiState, TaskEvent, TaskGitContext, VerificationReceipt, WorkflowRun, WorkspaceDeliverable,
};
use agent_teams_core::orchestrator::Orchestrator;
use agent_teams_core::recovery::WorktreeGcReport;
use agent_teams_core::scheduler::SchedulerSnapshot;
use agent_teams_core::services::file_preview::LocalFilePreview;
use agent_teams_core::services::native_swarm::NativeMultiAgentSnapshot;
use agent_teams_core::system_profile::SystemProfile;
use agent_teams_core::worker::approval;
use agent_teams_core::worker::provider::ProviderBinaryStatus;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tauri_plugin_notification::NotificationExt;

fn default_notification_sound() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "NSUserNotificationDefaultSoundName"
    }
    #[cfg(target_os = "windows")]
    {
        "Default"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "message-new-instant"
    }
}

/// Thin Tauri v2 adapter implementing `agent_teams_core::host::HostBridge`.
struct TauriHostBridge(AppHandle);

impl HostBridge for TauriHostBridge {
    fn emit_event(&self, event: &str, payload: serde_json::Value) {
        let _ = self.0.emit(event, payload);
    }

    fn notify(&self, title: &str, body: &str) {
        if let Err(e) = self
            .0
            .notification()
            .builder()
            .title(title)
            .body(body)
            .sound(default_notification_sound())
            .show()
        {
            logging::warn("notification", &format!("发送系统通知失败: {}", e));
        }
        // Gently bounce Dock / flash taskbar when window is in the background
        if let Some(window) = self.0.get_webview_window("main") {
            if !window.is_focused().unwrap_or(true) {
                let _ = window.request_user_attention(Some(
                    tauri::UserAttentionType::Informational,
                ));
            }
        }
    }
}

struct AppState {
    orch: Arc<Orchestrator>,
}

#[tauri::command]
fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, String> {
    state.orch.db.list_projects().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_project(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    path: String,
    description: String,
    default_mode: String,
    init_script: Option<String>,
    default_instructions: Option<String>,
) -> Result<Project, String> {
    state
        .orch
        .register_project(
            id,
            name,
            path,
            description,
            default_mode,
            init_script,
            default_instructions.unwrap_or_default(),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_project(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.orch.delete_project(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_tasks(
    state: State<'_, AppState>,
    include_archived: bool,
) -> Result<Vec<Task>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.db.list_tasks(include_archived))
        .await
        .map_err(|e| format!("查询任务列表线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_task_events(state: State<'_, AppState>, task_id: String) -> Result<Vec<TaskEvent>, String> {
    state
        .orch
        .get_task_events(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn dispatch_task(
    state: State<'_, AppState>,
    input: DispatchTaskInput,
) -> Result<Task, String> {
    state.orch.dispatch_task(input).map_err(|e| e.to_string())
}

#[tauri::command]
fn send_to_task(
    state: State<'_, AppState>,
    task_id: String,
    message: String,
    override_mode: Option<String>,
    override_model: Option<String>,
    override_provider: Option<String>,
    force_skip_permissions: Option<bool>,
    attachment_ids: Option<Vec<String>>,
) -> Result<Task, String> {
    state
        .orch
        .send_to_task(
            &task_id,
            message,
            override_mode,
            override_model,
            override_provider,
            force_skip_permissions.unwrap_or(false),
            attachment_ids.unwrap_or_default(),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_queued_task_followups(
    state: State<'_, AppState>,
    task_id: String,
) -> Vec<models::QueuedTaskFollowup> {
    state.orch.list_queued_task_followups(&task_id)
}

#[tauri::command]
fn queue_task_followup(
    state: State<'_, AppState>,
    task_id: String,
    message: String,
    attachment_ids: Option<Vec<String>>,
) -> Result<Vec<models::QueuedTaskFollowup>, String> {
    state
        .orch
        .queue_task_followup(&task_id, message, attachment_ids.unwrap_or_default())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn cancel_queued_task_followup(
    state: State<'_, AppState>,
    task_id: String,
    followup_id: String,
) -> Vec<models::QueuedTaskFollowup> {
    state
        .orch
        .cancel_queued_task_followup(&task_id, &followup_id)
}

#[tauri::command]
fn send_queued_task_followup_now(
    state: State<'_, AppState>,
    task_id: String,
    followup_id: Option<String>,
) -> Result<Task, String> {
    state
        .orch
        .send_queued_task_followup_now(&task_id, followup_id.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_pending_approvals(
    state: State<'_, AppState>,
) -> Vec<approval::PendingApproval> {
    state.orch.list_pending_approvals()
}

#[tauri::command]
fn resolve_task_approval(
    state: State<'_, AppState>,
    approval_id: String,
    decision: String,
    reason: Option<String>,
    answers: Option<std::collections::HashMap<String, Vec<String>>>,
    overrides: Option<serde_json::Value>,
) -> Result<approval::PendingApproval, String> {
    state
        .orch
        .resolve_approval_with_overrides(&approval_id, &decision, reason, answers, overrides)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_teams(state: State<'_, AppState>) -> Result<Vec<models::TeamDetail>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.list_team_details())
        .await
        .map_err(|e| format!("查询协作小队线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_disbanded_teams(
    state: State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
    search: Option<String>,
) -> Result<models::TeamPage, String> {
    let orch = Arc::clone(&state.orch);
    let lim = limit.unwrap_or(agent_teams_core::services::team_service::DEFAULT_DISBANDED_TEAMS_LIMIT);
    let off = offset.unwrap_or(0);
    tokio::task::spawn_blocking(move || {
        orch.list_disbanded_team_details(lim, off, search.as_deref())
    })
    .await
    .map_err(|e| format!("查询已解散小队线程失败: {}", e))?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_team_detail(
    state: State<'_, AppState>,
    team_id: String,
) -> Result<models::TeamDetail, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.get_team_detail(&team_id))
        .await
        .map_err(|e| format!("查询小队详情线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_team_workspaces(
    state: State<'_, AppState>,
    team_id: String,
) -> Result<Vec<WorkspaceDeliverable>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.get_team_workspaces(&team_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_task_workspaces(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Vec<WorkspaceDeliverable>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.get_task_workspaces(&task_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn post_team_message(
    state: State<'_, AppState>,
    team_id: String,
    content: String,
    mentions: Option<Vec<String>>,
    attachment_ids: Option<Vec<String>>,
) -> Result<models::TeamMessage, String> {
    state
        .orch
        .post_team_message(
            &team_id,
            None,
            "user",
            &mentions.unwrap_or_default(),
            &content,
            false,
            &attachment_ids.unwrap_or_default(),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn disband_team(state: State<'_, AppState>, team_id: String) -> Result<models::Team, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.disband_team(&team_id))
        .await
        .map_err(|e| format!("解散小队线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn notify_window_focused(state: State<'_, AppState>) {
    state.orch.notify_window_focused();
}

#[tauri::command]
async fn preflight_disband_team(
    state: State<'_, AppState>,
    team_id: String,
) -> Result<models::TeamDisbandPreflight, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.preflight_disband_team(&team_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn disband_team_safe(
    state: State<'_, AppState>,
    team_id: String,
    force: Option<bool>,
) -> Result<models::DisbandTeamOutcome, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.disband_team_safe(&team_id, force.unwrap_or(false)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn disband_completed_teams(
    state: State<'_, AppState>,
    team_ids: Option<Vec<String>>,
    project: Option<String>,
) -> Result<models::BatchDisbandTeamsReport, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || {
        orch.disband_completed_teams(team_ids.as_deref(), project.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn resume_team(
    state: State<'_, AppState>,
    team_id: String,
) -> Result<models::TeamDetail, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.resume_team(&team_id))
        .await
        .map_err(|e| format!("恢复小队协作线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn restore_team(
    state: State<'_, AppState>,
    team_id: String,
) -> Result<models::TeamDetail, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.restore_team(&team_id))
        .await
        .map_err(|e| format!("撤销解散小队线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_startup_recovery(
    state: State<'_, AppState>,
) -> Option<agent_teams_core::orchestrator::StartupRecoveryState> {
    state.orch.get_startup_recovery()
}

#[tauri::command]
fn resume_interrupted_work(
    state: State<'_, AppState>,
) -> Result<agent_teams_core::orchestrator::ResumeInterruptedResult, String> {
    state
        .orch
        .resume_interrupted_work()
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn dismiss_startup_recovery(state: State<'_, AppState>) {
    state.orch.dismiss_startup_recovery();
}

#[tauri::command]
fn resume_task(
    state: State<'_, AppState>,
    task_id: String,
    message: Option<String>,
    provider: Option<String>,
    model: Option<String>,
) -> Result<Task, String> {
    state
        .orch
        .resume_task(&task_id, message, provider, model)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn rename_task(
    state: State<'_, AppState>,
    task_id: String,
    title: String,
) -> Result<Task, String> {
    state
        .orch
        .rename_task(&task_id, &title)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn update_task_mode(
    state: State<'_, AppState>,
    task_id: String,
    mode: String,
) -> Result<Task, String> {
    state
        .orch
        .update_task_mode(&task_id, &mode)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn update_task_model(
    state: State<'_, AppState>,
    task_id: String,
    model: String,
) -> Result<Task, String> {
    state
        .orch
        .update_task_model(&task_id, &model)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn update_task_provider(
    state: State<'_, AppState>,
    task_id: String,
    provider: String,
) -> Result<Task, String> {
    state
        .orch
        .update_task_provider(&task_id, &provider)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_master_model(
    state: State<'_, AppState>,
    model: String,
) -> Result<AppSettings, String> {
    state
        .orch
        .set_master_model(&model)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_available_models(
    state: State<'_, AppState>,
    force_refresh: Option<bool>,
    provider: Option<String>,
) -> Result<Vec<ModelInfo>, String> {
    let orch = Arc::clone(&state.orch);
    let refresh = force_refresh.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        orch.list_models_for_provider(provider.as_deref(), refresh)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn detect_providers(
    state: State<'_, AppState>,
) -> Result<Vec<ProviderBinaryStatus>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.detect_providers())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_default_worker_mode(
    state: State<'_, AppState>,
    mode: String,
    apply_to_existing_projects: bool,
) -> Result<AppSettings, String> {
    state
        .orch
        .set_default_worker_mode(&mode, apply_to_existing_projects)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_default_autonomy_level(
    state: State<'_, AppState>,
    level: AutonomyLevel,
) -> Result<AppSettings, String> {
    state
        .orch
        .set_default_autonomy_level(level)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_task_verification(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<VerificationReceipt, String> {
    state.orch.run_task_verification(&task_id).await
}

#[tauri::command]
fn list_task_verifications(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Vec<VerificationReceipt>, String> {
    state.orch.list_task_verifications(&task_id)
}

#[tauri::command]
fn get_task_ci_state(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Option<TaskCiState>, String> {
    state.orch.get_task_ci_state(&task_id)
}

#[tauri::command]
fn list_task_ci_states(state: State<'_, AppState>) -> Result<Vec<TaskCiState>, String> {
    state.orch.list_task_ci_states()
}

#[tauri::command]
async fn deliver_task(
    state: State<'_, AppState>,
    task_id: String,
    action: DeliveryAction,
    require_verification: Option<bool>,
) -> Result<DeliveryOutcome, String> {
    state
        .orch
        .deliver_task(&task_id, action, require_verification.unwrap_or(true))
        .await
}

#[tauri::command]
async fn detect_project_verify_command(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<String>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.detect_verify_command_for_project(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn update_project_autonomy_settings(
    state: State<'_, AppState>,
    project_id: String,
    verify_command: Option<String>,
    delivery_policy: DeliveryPolicy,
    autonomy_override: Option<AutonomyLevel>,
) -> Result<Project, String> {
    state
        .orch
        .update_project_autonomy_settings(
            &project_id,
            verify_command,
            delivery_policy,
            autonomy_override,
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_workflow_runs(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Vec<WorkflowRun>, String> {
    state.orch.list_workflow_runs(project_id.as_deref())
}

#[tauri::command]
fn get_workflow_run(
    state: State<'_, AppState>,
    workflow_run_id: String,
) -> Result<Option<WorkflowRun>, String> {
    state.orch.get_workflow_run(&workflow_run_id)
}

#[tauri::command]
fn pause_workflow_run(
    state: State<'_, AppState>,
    workflow_run_id: String,
) -> Result<WorkflowRun, String> {
    state.orch.pause_workflow_run(&workflow_run_id)
}

#[tauri::command]
fn resume_workflow_run(
    state: State<'_, AppState>,
    workflow_run_id: String,
) -> Result<WorkflowRun, String> {
    state.orch.resume_workflow_run(&workflow_run_id)
}

#[tauri::command]
fn cancel_workflow_run(
    state: State<'_, AppState>,
    workflow_run_id: String,
) -> Result<WorkflowRun, String> {
    state.orch.cancel_workflow_run(&workflow_run_id)
}

#[tauri::command]
fn list_project_runbooks(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectRunbook>, String> {
    state.orch.list_project_runbooks(&project_id)
}

#[tauri::command]
async fn discover_project_runbooks(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectRunbook>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.discover_project_runbooks(&project_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn authorize_project_runbook(
    state: State<'_, AppState>,
    runbook_id: String,
    authorized: bool,
) -> Result<ProjectRunbook, String> {
    state
        .orch
        .authorize_project_runbook(&runbook_id, authorized)
}

#[tauri::command]
async fn start_project_runbook(
    state: State<'_, AppState>,
    project_id: String,
    runbook_id: String,
    params: Option<serde_json::Value>,
) -> Result<WorkflowRun, String> {
    state
        .orch
        .execute_runbook_prepare_phase(&project_id, &runbook_id, params)
        .await
}

#[tauri::command]
fn stop_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.orch.stop_task(&task_id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn archive_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.archive_task(&task_id))
        .await
        .map_err(|e| format!("归档任务线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preflight_archive_task(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<models::TaskArchivePreflight, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.preflight_archive_task(&task_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preflight_archive_tasks(
    state: State<'_, AppState>,
    task_ids: Option<Vec<String>>,
) -> Result<Vec<models::TaskArchivePreflight>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.preflight_archive_tasks(task_ids.as_deref()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn archive_task_safe(
    state: State<'_, AppState>,
    task_id: String,
    force: Option<bool>,
) -> Result<models::ArchiveTaskOutcome, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.archive_task_safe(&task_id, force.unwrap_or(false)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn archive_completed_tasks(
    state: State<'_, AppState>,
    task_ids: Option<Vec<String>>,
    project: Option<String>,
    include_unmerged: Option<bool>,
) -> Result<models::BatchArchiveReport, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || {
        orch.archive_completed_tasks(
            task_ids.as_deref(),
            project.as_deref(),
            include_unmerged.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn unarchive_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.unarchive_task(&task_id))
        .await
        .map_err(|e| format!("取消归档任务线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.delete_task(&task_id))
        .await
        .map_err(|e| format!("删除任务线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_task_diff(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<DiffResult, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.get_task_diff(&task_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn push_task_branch(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<PushBranchResult, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.push_task_branch(&task_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_task_pr(
    state: State<'_, AppState>,
    task_id: String,
    title: Option<String>,
    body: Option<String>,
    draft: Option<bool>,
    base_branch: Option<String>,
) -> Result<CreatePrResult, String> {
    let orch = Arc::clone(&state.orch);
    let is_draft = draft.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        orch.create_task_pr(
            &task_id,
            title.as_deref(),
            body.as_deref(),
            is_draft,
            base_branch.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_task_pr(
    state: State<'_, AppState>,
    task_id: String,
    commit_message: Option<String>,
) -> Result<PushBranchResult, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || {
        orch.update_task_pr(&task_id, commit_message.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_task_git_context(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<TaskGitContext, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.get_task_git_context(&task_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Pure URL validator strictly allowing only safe `http://` and `https://` external URLs.
/// Rejects `file://`, `javascript:`, empty strings, control chars, whitespace, and shell metacharacters.
pub fn validate_external_http_url(url: &str) -> Result<&str, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("外部链接不能为空".to_string());
    }
    if trimmed.len() > 4096 {
        return Err("外部链接过长".to_string());
    }

    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return Err("仅允许打开 http:// 或 https:// 协议的外部链接".to_string());
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('&') {
        return Err("外部链接缺少有效主机名".to_string());
    }

    if trimmed.contains("&&")
        || trimmed.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    ';' | '|' | '`' | '$' | '\'' | '"' | '\\' | '<' | '>' | '(' | ')' | '{' | '}' | '^' | '*'
                )
        })
    {
        return Err("外部链接包含非法空白、控制字符或危险字符".to_string());
    }

    Ok(trimmed)
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let valid = validate_external_http_url(&url)?;
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open")
        .arg(valid)
        .status()
        .map_err(|e| format!("无法打开默认浏览器: {}", e))?;
    #[cfg(target_os = "linux")]
    let status = std::process::Command::new("xdg-open")
        .arg(valid)
        .status()
        .map_err(|e| format!("无法打开默认浏览器: {}", e))?;
    #[cfg(target_os = "windows")]
    let status = {
        let escaped = valid.replace('&', "^&");
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &escaped])
            .status()
            .map_err(|e| format!("无法打开默认浏览器: {}", e))?
    };
    if !status.success() {
        return Err(format!("打开外部链接失败 (exit: {:?})", status.code()));
    }
    Ok(())
}

#[tauri::command]
async fn merge_task_worktree(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<MergeResult, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.merge_task_worktree(&task_id))
        .await
        .map_err(|e| format!("合并分支线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cleanup_task_worktree(
    state: State<'_, AppState>,
    task_id: String,
    delete_branch: bool,
) -> Result<String, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.cleanup_task_worktree(&task_id, delete_branch))
        .await
        .map_err(|e| format!("清理 Worktree 线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_master_messages(state: State<'_, AppState>) -> Result<Vec<MasterMessage>, String> {
    state
        .orch
        .db
        .list_master_messages(200)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_skills(state: State<'_, AppState>) -> Vec<agent_teams_core::skills::SkillDef> {
    state.orch.list_skills()
}

#[tauri::command]
fn reload_skills(state: State<'_, AppState>) -> Vec<agent_teams_core::skills::SkillDef> {
    state.orch.reload_skills()
}

fn open_path_in_os(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open")
        .arg(path)
        .status()
        .map_err(|e| format!("无法打开路径: {}", e))?;
    #[cfg(target_os = "linux")]
    let status = std::process::Command::new("xdg-open")
        .arg(path)
        .status()
        .map_err(|e| format!("无法打开路径: {}", e))?;
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("explorer")
        .arg(path)
        .status()
        .map_err(|e| format!("无法打开路径: {}", e))?;

    #[cfg(not(target_os = "windows"))]
    if !status.success() {
        return Err(format!("打开路径失败 (exit: {:?})", status.code()));
    }
    #[cfg(target_os = "windows")]
    let _ = status;

    Ok(())
}

#[tauri::command]
fn open_skills_dir() -> Result<String, String> {
    let dir = agent_teams_core::skills::ensure_user_skills_dir_with_readme()
        .map_err(|e| e.to_string())?;
    open_path_in_os(&dir)?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
fn create_skill_override(
    state: State<'_, AppState>,
    skill_id: String,
) -> Result<agent_teams_core::skills::ScaffoldSkillResult, String> {
    let locale = agent_teams_core::i18n::normalize_locale(
        &state
            .orch
            .db
            .load_settings()
            .map(|s| s.language)
            .unwrap_or_default(),
    );
    let result = agent_teams_core::skills::scaffold_builtin_override(&skill_id, locale)
        .map_err(|e| e.to_string())?;

    // Open in configured IDE first; fall back to system opener for the file or parent directory.
    if state.orch.open_path_in_ide(&result.path).is_err() {
        let target = std::path::Path::new(&result.path);
        if open_path_in_os(target).is_err() {
            if let Some(parent) = target.parent() {
                let _ = open_path_in_os(parent);
            }
        }
    }

    Ok(result)
}

#[tauri::command]
async fn send_master_message(
    state: State<'_, AppState>,
    content: String,
    attachment_ids: Option<Vec<String>>,
    skill_id: Option<String>,
    client_message_id: Option<String>,
    quoted_message_id: Option<String>,
    related_task_ids: Option<Vec<String>>,
) -> Result<MasterMessage, String> {
    state
        .orch
        .send_master_user_message(
            content,
            attachment_ids.unwrap_or_default(),
            skill_id,
            client_message_id,
            quoted_message_id,
            related_task_ids.unwrap_or_default(),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_master_runtime_state(state: State<'_, AppState>) -> master::MasterRuntimeState {
    state.orch.get_master_runtime_state()
}

#[tauri::command]
fn cancel_master_turn(state: State<'_, AppState>) -> bool {
    state.orch.cancel_master_turn()
}

#[tauri::command]
async fn check_health(state: State<'_, AppState>) -> Result<HealthStatus, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.check_health())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_attachment_bytes(
    state: State<'_, AppState>,
    bytes: Vec<u8>,
    file_name: Option<String>,
) -> Result<Attachment, String> {
    state
        .orch
        .save_attachment_bytes(bytes, file_name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_attachment_path(
    state: State<'_, AppState>,
    path: String,
) -> Result<Attachment, String> {
    state
        .orch
        .save_attachment_path(path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn read_attachment_data_url(
    state: State<'_, AppState>,
    attachment_id: String,
) -> Result<String, String> {
    state
        .orch
        .read_attachment_data_url(&attachment_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn reset_master_context(state: State<'_, AppState>) -> Result<(), String> {
    state
        .orch
        .reset_master_context()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn compact_master_context(state: State<'_, AppState>) -> Result<MasterMessage, String> {
    state
        .orch
        .compact_master_context()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    state.orch.db.load_settings().map_err(|e| e.to_string())
}

#[tauri::command]
fn send_test_notification(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let locale = agent_teams_core::i18n::normalize_locale(
        &state
            .orch
            .db
            .load_settings()
            .map(|s| s.language)
            .unwrap_or_default(),
    );
    let (title, body) = match locale {
        agent_teams_core::i18n::Locale::EnUs => (
            "Baton · Test Notification",
            "Desktop notifications are working! You'll be alerted when tasks finish or need approval.",
        ),
        agent_teams_core::i18n::Locale::ZhCn => (
            "Baton · 测试通知",
            "系统通知已就绪！后台任务完成、报错或待审批时都会及时提醒你。",
        ),
    };
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .sound(default_notification_sound())
        .show()
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let prev = state.orch.db.load_settings().ok();
    let saved = state
        .orch
        .update_settings(settings)
        .map_err(|e| e.to_string())?;
    let prev_master_provider = prev
        .as_ref()
        .map(|s| models::normalize_provider_id(&s.master_provider))
        .unwrap_or_else(|| "agy".to_string());
    let next_master_provider = models::normalize_provider_id(&saved.master_provider);
    let agy_binary_changed = prev
        .as_ref()
        .map(|s| state.orch.resolve_agy_binary_path(s) != state.orch.resolve_agy_binary_path(&saved))
        .unwrap_or(false);
    if prev_master_provider != next_master_provider
        || (next_master_provider == "agy" && agy_binary_changed)
    {
        master::drop_warm_master(&state.orch).await;
    } else if next_master_provider == "agy"
        && prev
            .as_ref()
            .map(|s| s.master_model != saved.master_model)
            .unwrap_or(false)
    {
        master::sync_master_model(&state.orch, &saved.master_model).await;
    }
    Ok(saved)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DroppedPathsClassification {
    directories: Vec<String>,
    images: Vec<String>,
    files: Vec<String>,
}

#[tauri::command]
fn classify_dropped_paths(paths: Vec<String>) -> DroppedPathsClassification {
    let mut directories = Vec::new();
    let mut images = Vec::new();
    let mut files = Vec::new();
    for raw in paths {
        let trimmed = raw.trim();
        let p = std::path::Path::new(trimmed);
        if p.is_dir() {
            directories.push(trimmed.to_string());
        } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            let low = ext.to_ascii_lowercase();
            if matches!(low.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
                images.push(trimmed.to_string());
            } else if agent_teams_core::attachments::is_supported_dropped_file(p) {
                files.push(trimmed.to_string());
            }
        } else if agent_teams_core::attachments::is_supported_dropped_file(p) {
            files.push(trimmed.to_string());
        }
    }
    DroppedPathsClassification {
        directories,
        images,
        files,
    }
}

#[tauri::command]
fn open_in_terminal(state: State<'_, AppState>, path: String) -> Result<(), String> {
    state
        .orch
        .open_path_in_terminal(&path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_in_ide(state: State<'_, AppState>, path: String) -> Result<(), String> {
    state.orch.open_path_in_ide(&path).map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_task_native_swarm(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Option<NativeMultiAgentSnapshot>, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.get_task_native_swarm(&task_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn read_local_file_preview(
    state: State<'_, AppState>,
    path: String,
    base_dir: Option<String>,
) -> Result<LocalFilePreview, String> {
    state
        .orch
        .read_authorized_file_preview(&path, base_dir.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn read_local_image_data_url(
    state: State<'_, AppState>,
    path: String,
    base_dir: Option<String>,
) -> Result<String, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || {
        orch.read_authorized_image_data_url(&path, base_dir.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn export_diagnostics(
    state: State<'_, AppState>,
) -> Result<DiagnosticExportResult, String> {
    let orch = Arc::clone(&state.orch);
    tokio::task::spawn_blocking(move || orch.export_diagnostics())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_telemetry_summary(
    state: State<'_, AppState>,
    since_ms: Option<i64>,
) -> Result<TelemetrySummary, String> {
    state
        .orch
        .get_telemetry_summary(since_ms)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_scheduler_snapshot(state: State<'_, AppState>) -> SchedulerSnapshot {
    state.orch.get_scheduler_snapshot()
}

#[tauri::command]
fn get_system_profile(state: State<'_, AppState>) -> SystemProfile {
    state.orch.get_system_profile()
}

#[tauri::command]
fn list_master_sessions(
    state: State<'_, AppState>,
    include_archived: Option<bool>,
) -> Result<Vec<MasterSession>, String> {
    state
        .orch
        .list_master_sessions(include_archived.unwrap_or(false))
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_master_session(
    state: State<'_, AppState>,
    title: Option<String>,
) -> Result<MasterSession, String> {
    state
        .orch
        .create_master_session(title)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn switch_master_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<MasterSession, String> {
    state
        .orch
        .switch_master_session(&session_id)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RestoredSessionResult {
    session_id: String,
    title: String,
    message_count: i64,
}

#[tauri::command]
async fn restore_past_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<RestoredSessionResult, String> {
    let (restored, message_count) = state
        .orch
        .restore_past_session(&session_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(RestoredSessionResult {
        session_id: restored.id,
        title: restored.title,
        message_count,
    })
}

#[tauri::command]
fn list_backlog_items(
    state: State<'_, AppState>,
    project_id: Option<String>,
    include_closed: Option<bool>,
) -> Result<Vec<models::BacklogItem>, String> {
    state
        .orch
        .list_backlog_items(
            project_id.as_deref(),
            None,
            include_closed.unwrap_or(true),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn create_backlog_item(
    state: State<'_, AppState>,
    project_id: String,
    title: String,
    description: Option<String>,
    priority: Option<String>,
    user_commitment: Option<String>,
) -> Result<models::BacklogItem, String> {
    let parsed_priority = match priority.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => models::BacklogPriority::from_str_opt(raw)
            .ok_or_else(|| format!("不支持的优先级: {}", raw))?,
        None => models::BacklogPriority::P1,
    };
    state
        .orch
        .create_backlog_item(
            agent_teams_core::services::backlog_service::CreateBacklogRequest {
                project: project_id,
                title,
                description: description.unwrap_or_default(),
                priority: parsed_priority,
                user_commitment: user_commitment.unwrap_or_default(),
                sort_order: 0,
            },
            agent_teams_core::services::backlog_service::BacklogCreateSource::UserUi,
        )
        .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
fn update_backlog_item(
    state: State<'_, AppState>,
    item_id: String,
    title: Option<String>,
    description: Option<String>,
    status: Option<String>,
    priority: Option<String>,
    linked_task_id: Option<String>,
    linked_team_id: Option<String>,
) -> Result<models::BacklogItem, String> {
    let parsed_status = match status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            models::BacklogStatus::from_str_opt(raw)
                .ok_or_else(|| format!("不支持的待办状态: {}", raw))?,
        ),
        None => None,
    };
    let parsed_priority = match priority.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            models::BacklogPriority::from_str_opt(raw)
                .ok_or_else(|| format!("不支持的优先级: {}", raw))?,
        ),
        None => None,
    };
    state
        .orch
        .update_backlog_item(
            &item_id,
            agent_teams_core::services::backlog_service::UpdateBacklogRequest {
                title,
                description,
                status: parsed_status,
                priority: parsed_priority,
                user_commitment: None,
                linked_task_id: linked_task_id.map(|s| {
                    let trimmed = s.trim().to_string();
                    if trimmed.is_empty() { None } else { Some(trimmed) }
                }),
                linked_team_id: linked_team_id.map(|s| {
                    let trimmed = s.trim().to_string();
                    if trimmed.is_empty() { None } else { Some(trimmed) }
                }),
                linked_workflow_run_id: None,
                sort_order: None,
            },
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_backlog_item(state: State<'_, AppState>, item_id: String) -> Result<bool, String> {
    state
        .orch
        .delete_backlog_item(&item_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_pending_continuations(
    state: State<'_, AppState>,
) -> Vec<models::PendingContinuation> {
    state.orch.list_pending_continuations()
}

#[tauri::command]
fn attach_continuation_goal(
    state: State<'_, AppState>,
    targets: Vec<String>,
    goal: String,
    mode: Option<String>,
    backlog_item_id: Option<String>,
) -> Result<models::AttachContinuationResult, String> {
    let parsed_mode = match mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => models::ContinuationUpdateMode::from_str_opt(raw)
            .ok_or_else(|| format!("不支持的续推更新模式: {}", raw))?,
        None => models::ContinuationUpdateMode::Append,
    };
    state
        .orch
        .attach_continuation_goal(targets, goal, parsed_mode, backlog_item_id, true)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_continuation_goal(
    state: State<'_, AppState>,
    continuation_id: Option<String>,
    target: Option<String>,
) -> Result<usize, String> {
    state
        .orch
        .clear_continuation_goal(continuation_id.as_deref(), target.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_worktree_gc(
    state: State<'_, AppState>,
    dry_run: Option<bool>,
    min_age_secs: Option<u64>,
) -> Result<WorktreeGcReport, String> {
    let orch = Arc::clone(&state.orch);
    let dry = dry_run.unwrap_or(false);
    let age = min_age_secs.unwrap_or(3600);
    tokio::task::spawn_blocking(move || orch.run_worktree_gc(dry, age))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn sanitize_updater_log_field(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut truncated: String = trimmed.chars().take(max_chars).collect();
        truncated.push('…');
        truncated
    }
}

fn format_updater_log_entry(stage: &str, message: &str) -> String {
    let safe_stage = sanitize_updater_log_field(stage, 32);
    let safe_stage = if safe_stage.is_empty() {
        "unknown".to_string()
    } else {
        safe_stage
    };
    let safe_message = sanitize_updater_log_field(message, 500);
    format!("stage={} {}", safe_stage, safe_message)
}

#[tauri::command]
fn log_updater_event(level: String, stage: String, message: String) {
    let entry = format_updater_log_entry(&stage, &message);
    match level.trim().to_ascii_lowercase().as_str() {
        "error" => logging::error("updater", &entry),
        "warn" | "warning" => logging::warn("updater", &entry),
        _ => logging::info("updater", &entry),
    }
}

#[tauri::command]
async fn record_ui_action_click(
    state: State<'_, AppState>,
    action_id: String,
    surface: String,
) -> Result<(), String> {
    let svc = Arc::clone(&state.orch.diagnostics_service);
    tokio::task::spawn_blocking(move || svc.record_ui_action_click(&action_id, &surface))
        .await
        .map_err(|e| format!("记录 UI 点击统计线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_ui_action_stats(state: State<'_, AppState>) -> Result<Vec<UiActionStat>, String> {
    let svc = Arc::clone(&state.orch.diagnostics_service);
    tokio::task::spawn_blocking(move || svc.list_ui_action_stats())
        .await
        .map_err(|e| format!("查询 UI 点击统计线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn clear_ui_action_stats(state: State<'_, AppState>) -> Result<usize, String> {
    let svc = Arc::clone(&state.orch.diagnostics_service);
    tokio::task::spawn_blocking(move || svc.clear_ui_action_stats())
        .await
        .map_err(|e| format!("清空 UI 点击统计线程失败: {}", e))?
        .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if !agent_teams_core::models::has_custom_data_dir_env() {
        let target = data_dir();
        let legacy = agent_teams_core::models::legacy_data_dir();
        match agent_teams_core::models::migrate_legacy_data_dir_if_needed(&target, &legacy) {
            Ok(true) => logging::info(
                "startup",
                &format!(
                    "已自动无损迁移旧版数据目录 {} -> {}",
                    legacy.display(),
                    target.display()
                ),
            ),
            Ok(false) => {}
            Err(e) => logging::warn(
                "startup",
                &format!("迁移旧版数据目录失败（继续启动）: {}", e),
            ),
        }
    }

    let db = Arc::new(
        Database::open(data_dir().join("data.db")).expect("Failed to open SQLite database"),
    );

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            agent_teams_core::shell_env::warm_up_in_background();
            let handle = app.handle().clone();
            let handle_for_notif = handle.clone();
            if let Err(e) = app.notification().on_action(move |_action| {
                if let Some(window) = handle_for_notif.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }) {
                logging::warn("notification", &format!("注册通知点击回调失败: {}", e));
            }
            let tauri::async_runtime::RuntimeHandle::Tokio(rt_handle) = tauri::async_runtime::handle();
            let orch = Orchestrator::new(
                Arc::clone(&db),
                Arc::new(TauriHostBridge(handle)),
                rt_handle,
            );

            let orch_for_mcp = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                match mcp::start_mcp_server(Arc::clone(&orch_for_mcp)).await {
                    Ok(url) => {
                        orch_for_mcp.set_mcp_url(url.clone());
                        logging::info("mcp", "内置 MCP Server 已启动");
                        let master_provider = orch_for_mcp
                            .db
                            .load_settings()
                            .map(|s| s.master_provider)
                            .unwrap_or_default();
                        let _ = master::prepare_master_workspace(&url, &master_provider);
                        orch_for_mcp.emit_health_changed();
                        orch_for_mcp.maybe_auto_resume_interrupted();
                        let orch_for_prov = Arc::clone(&orch_for_mcp);
                        tauri::async_runtime::spawn(async move {
                            let _ = tokio::task::spawn_blocking(move || orch_for_prov.detect_providers()).await;
                        });
                        // Pre-warm persistent ACP Master Agent so even the 1st message has 0 cold-start!
                        if let Err(e) = master::prewarm_master(&orch_for_mcp).await {
                            logging::warn("master-acp", &format!("预热常驻总控警告: {}", e));
                        }
                        orch_for_mcp.emit_health_changed();
                    }
                    Err(e) => {
                        logging::error("mcp", &format!("启动内置 MCP Server 失败: {}", e));
                    }
                }
            });

            app.manage(AppState { orch });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_projects,
            save_project,
            delete_project,
            list_tasks,
            get_task_events,
            dispatch_task,
            send_to_task,
            list_queued_task_followups,
            queue_task_followup,
            cancel_queued_task_followup,
            send_queued_task_followup_now,
            resume_task,
            list_pending_approvals,
            resolve_task_approval,
            list_teams,
            list_disbanded_teams,
            get_team_detail,
            post_team_message,
            disband_team,
            notify_window_focused,
            preflight_disband_team,
            disband_team_safe,
            disband_completed_teams,
            resume_team,
            restore_team,
            get_startup_recovery,
            resume_interrupted_work,
            dismiss_startup_recovery,
            rename_task,
            update_task_mode,
            update_task_model,
            update_task_provider,
            set_master_model,
            list_available_models,
            detect_providers,
            set_default_worker_mode,
            set_default_autonomy_level,
            run_task_verification,
            list_task_verifications,
            get_task_ci_state,
            list_task_ci_states,
            deliver_task,
            detect_project_verify_command,
            update_project_autonomy_settings,
            list_workflow_runs,
            get_workflow_run,
            pause_workflow_run,
            resume_workflow_run,
            cancel_workflow_run,
            list_project_runbooks,
            discover_project_runbooks,
            authorize_project_runbook,
            start_project_runbook,
            stop_task,
            archive_task,
            preflight_archive_task,
            preflight_archive_tasks,
            archive_task_safe,
            archive_completed_tasks,
            unarchive_task,
            delete_task,
            get_task_diff,
            get_team_workspaces,
            get_task_workspaces,
            create_task_pr,
            update_task_pr,
            get_task_git_context,
            push_task_branch,
            open_external_url,
            merge_task_worktree,
            cleanup_task_worktree,
            list_master_messages,
            list_skills,
            reload_skills,
            open_skills_dir,
            create_skill_override,
            send_master_message,
            get_master_runtime_state,
            cancel_master_turn,
            reset_master_context,
            compact_master_context,
            get_settings,
            save_settings,
            send_test_notification,
            check_health,
            save_attachment_bytes,
            save_attachment_path,
            read_attachment_data_url,
            classify_dropped_paths,
            open_in_terminal,
            open_in_ide,
            get_task_native_swarm,
            read_local_file_preview,
            read_local_image_data_url,
            export_diagnostics,
            get_telemetry_summary,
            get_scheduler_snapshot,
            get_system_profile,
            list_master_sessions,
            create_master_session,
            switch_master_session,
            restore_past_session,
            list_backlog_items,
            create_backlog_item,
            update_backlog_item,
            delete_backlog_item,
            list_pending_continuations,
            attach_continuation_goal,
            clear_continuation_goal,
            run_worktree_gc,
            log_updater_event,
            record_ui_action_click,
            list_ui_action_stats,
            clear_ui_action_stats,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.orch.shutdown_all();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{format_updater_log_entry, sanitize_updater_log_field, validate_external_http_url};
    use agent_teams_core::orchestrator::parse_ide_command;

    #[test]
    fn test_format_updater_log_entry_sanitizes_control_chars_and_truncates() {
        assert_eq!(
            format_updater_log_entry("download\n", "failed:\tnetwork\r\ntimeout"),
            "stage=download failed: network  timeout"
        );
        assert_eq!(
            format_updater_log_entry("   ", "ok"),
            "stage=unknown ok"
        );
        let long_msg = "啊".repeat(600);
        let truncated = sanitize_updater_log_field(&long_msg, 500);
        assert_eq!(truncated.chars().count(), 501);
        assert!(truncated.ends_with('…'));
    }

    #[test]
    fn test_parse_ide_command_blocks_shell_injection() {
        assert!(parse_ide_command("code").is_ok());
        assert_eq!(
            parse_ide_command("open -a Cursor").unwrap(),
            ("open".to_string(), vec!["-a".to_string(), "Cursor".to_string()])
        );
        assert!(parse_ide_command("code; rm -rf /").is_err());
        assert!(parse_ide_command("$(whoami)").is_err());
        assert!(parse_ide_command("").is_err());
    }

    #[test]
    fn test_validate_external_http_url_allows_safe_http_and_blocks_dangerous_inputs() {
        for ok in [
            "https://github.com/acme/repo/pull/42",
            "https://github.com/acme/repo/compare/main...agent/pr-1?expand=1&title=Fix%20Bug",
            "https://gitlab.com/org/repo/-/merge_requests/new?merge_request%5Bsource_branch%5D=agent%2Ffeat&merge_request%5Btarget_branch%5D=main",
            "https://bitbucket.org/ws/repo/pull-requests/new?source=agent%2Ffeat&dest=main&t=1",
            "http://localhost:3000/org/repo/pulls/1",
            "  https://github.com/acme/repo  ",
        ] {
            assert!(
                validate_external_http_url(ok).is_ok(),
                "expected url {:?} to be allowed",
                ok
            );
        }

        for bad in [
            "",
            "   ",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "ssh://git@github.com/acme/repo.git",
            "ftp://example.com/file",
            "https://",
            "https:///no-host",
            "https://github.com/org/repo;rm -rf /",
            "https://github.com/org/repo$(whoami)",
            "https://github.com/org/repo`id`",
            "https://github.com/org/repo|cat",
            "https://github.com/org/repo&&whoami",
            "https://github.com/org/repo with spaces",
            "https://github.com/org/repo\nwhoami",
            "https://github.com/org/repo'quote",
            "https://github.com/org/repo\"quote",
        ] {
            assert!(
                validate_external_http_url(bad).is_err(),
                "expected url {:?} to be rejected",
                bad
            );
        }
    }
}
