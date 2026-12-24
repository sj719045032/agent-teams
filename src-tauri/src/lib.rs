mod attachments;
mod db;
mod git;
mod logging;
mod master;
mod mcp_server;
mod models;
mod orchestrator;
mod worker;

use db::Database;
use models::{
    data_dir, AppSettings, Attachment, DiffResult, DispatchTaskInput, HealthStatus, MasterMessage,
    MergeResult, ModelInfo, Project, Task, TaskEvent,
};
use orchestrator::Orchestrator;
use std::process::Command;
use std::sync::Arc;
use tauri::{Manager, RunEvent, State};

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
fn list_tasks(state: State<'_, AppState>, include_archived: bool) -> Result<Vec<Task>, String> {
    state
        .orch
        .db
        .list_tasks(include_archived)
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
            force_skip_permissions.unwrap_or(false),
            attachment_ids.unwrap_or_default(),
        )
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
) -> Result<Vec<ModelInfo>, String> {
    let orch = Arc::clone(&state.orch);
    let refresh = force_refresh.unwrap_or(false);
    tokio::task::spawn_blocking(move || orch.list_available_models(refresh))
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
fn stop_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.orch.stop_task(&task_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn archive_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.orch.archive_task(&task_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn unarchive_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state
        .orch
        .unarchive_task(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.orch.delete_task(&task_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_task_diff(state: State<'_, AppState>, task_id: String) -> Result<DiffResult, String> {
    state
        .orch
        .get_task_diff(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn merge_task_worktree(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<MergeResult, String> {
    state
        .orch
        .merge_task_worktree(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn cleanup_task_worktree(
    state: State<'_, AppState>,
    task_id: String,
    delete_branch: bool,
) -> Result<String, String> {
    state
        .orch
        .cleanup_task_worktree(&task_id, delete_branch)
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
async fn send_master_message(
    state: State<'_, AppState>,
    content: String,
    attachment_ids: Option<Vec<String>>,
) -> Result<MasterMessage, String> {
    state
        .orch
        .send_master_user_message(content, attachment_ids.unwrap_or_default())
        .await
        .map_err(|e| e.to_string())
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
fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    state.orch.db.load_settings().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    state
        .orch
        .update_settings(settings)
        .map_err(|e| e.to_string())
}

fn parse_ide_command(raw: &str) -> Result<(String, Vec<String>), String> {
    let parts: Vec<String> = raw
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let bin = parts
        .first()
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "外部 IDE 命令不能为空".to_string())?;
    // Disallow shell metacharacters in executable name
    if bin
        .chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\n' | '\r'))
    {
        return Err("外部 IDE 命令包含非法字符".to_string());
    }
    let extra_args = parts.into_iter().skip(1).collect();
    Ok((bin, extra_args))
}

#[tauri::command]
fn open_in_terminal(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let safe_path = state
        .orch
        .validate_authorized_path(&path)
        .map_err(|e| e.to_string())?;
    Command::new("open")
        .arg("-a")
        .arg("Terminal")
        .arg(&safe_path)
        .spawn()
        .map_err(|e| format!("打开终端失败: {}", e))?;
    Ok(())
}

#[tauri::command]
fn open_in_ide(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let safe_path = state
        .orch
        .validate_authorized_path(&path)
        .map_err(|e| e.to_string())?;
    let ide_cmd = state
        .orch
        .db
        .load_settings()
        .map(|s| s.ide_command)
        .unwrap_or_else(|_| "code".to_string());
    let (bin, extra_args) = parse_ide_command(&ide_cmd)?;
    let res = Command::new(&bin)
        .args(&extra_args)
        .arg(&safe_path)
        .env("PATH", worker::enriched_path_env())
        .spawn();
    if res.is_err() {
        Command::new("open")
            .arg(&safe_path)
            .spawn()
            .map_err(|e| format!("打开目录失败: {}", e))?;
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let db = Arc::new(
        Database::open(data_dir().join("data.db")).expect("Failed to open SQLite database"),
    );

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let orch = Orchestrator::new(Arc::clone(&db), handle);

            let orch_for_mcp = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                match mcp_server::start_mcp_server(Arc::clone(&orch_for_mcp)).await {
                    Ok(url) => {
                        orch_for_mcp.set_mcp_url(url.clone());
                        logging::info("mcp", "内置 MCP Server 已启动");
                        let _ = master::prepare_master_workspace(&url);
                        // Pre-warm persistent ACP Master Agent so even the 1st message has 0 cold-start!
                        if let Err(e) = master::prewarm_master(&orch_for_mcp).await {
                            logging::warn("master-acp", &format!("预热常驻总控警告: {}", e));
                        }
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
            update_task_mode,
            update_task_model,
            set_master_model,
            list_available_models,
            set_default_worker_mode,
            stop_task,
            archive_task,
            unarchive_task,
            delete_task,
            get_task_diff,
            merge_task_worktree,
            cleanup_task_worktree,
            list_master_messages,
            send_master_message,
            cancel_master_turn,
            reset_master_context,
            get_settings,
            save_settings,
            check_health,
            save_attachment_bytes,
            save_attachment_path,
            read_attachment_data_url,
            open_in_terminal,
            open_in_ide,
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
    use super::*;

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
}
