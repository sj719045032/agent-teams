use crate::attachments;
use crate::db::Database;
use crate::git;
use crate::i18n;
use crate::logging;
use crate::master::{
    self, MasterBusyEvent, MasterStreamEvent, MasterTraceEvent, PersistentMasterAcp,
    TaskStreamEvent,
};
use crate::models::{
    data_dir, normalize_mode, normalize_provider_id, AppSettings, Attachment, DiffResult,
    DispatchTaskInput, HealthStatus, MasterMessage, MergeResult, ModelInfo, Project,
    ProjectDiffResponse, ProjectGitLog, Task, TaskEvent, UiActionEvent,
};
use crate::worker::agy::{run_agy_worker, AgyRunOptions};
use crate::worker::provider::{AgentCliKind, ProviderBinaryStatus, ProviderRunRequest};
use crate::worker::registry::ProviderRegistry;
use crate::worker::runner::run_provider_worker;
use crate::worker::{kill_process_group, WorkerEvent, WorkerPool};
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};
use uuid::Uuid;

pub struct Orchestrator {
    pub db: Arc<Database>,
    pub workers: Arc<WorkerPool>,
    pub provider_registry: Arc<ProviderRegistry>,
    pub app: AppHandle,
    pub worker_event_tx: mpsc::UnboundedSender<WorkerEvent>,
    pub system_callback_tx: mpsc::UnboundedSender<SystemCallbackEvent>,
    pub master_lock: Arc<AsyncMutex<()>>,
    pub master_acp: Arc<AsyncMutex<Option<PersistentMasterAcp>>>,
    pub master_acp_pid: Arc<AtomicU32>,
    pub mcp_url: Mutex<String>,
    pub stalled_notified: Mutex<HashSet<String>>,
    pub cached_models: Mutex<HashMap<String, Vec<ModelInfo>>>,
    project_git_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    turn_touched_task_ids: Mutex<Vec<String>>,
    turn_ui_cards: Mutex<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone)]
pub struct SystemCallbackEvent {
    pub task_id: String,
    pub project_name: String,
    pub task_title: String,
    pub kind: String, // done | error | waiting_input | stalled
    pub detail: String,
}

impl Orchestrator {
    pub fn new(db: Arc<Database>, app: AppHandle) -> Arc<Self> {
        let (worker_event_tx, worker_event_rx) = mpsc::unbounded_channel();
        let (system_callback_tx, system_callback_rx) = mpsc::unbounded_channel();

        let orch = Arc::new(Self {
            db,
            workers: Arc::new(WorkerPool::new()),
            provider_registry: Arc::new(ProviderRegistry::with_builtin_providers()),
            app,
            worker_event_tx,
            system_callback_tx,
            master_lock: Arc::new(AsyncMutex::new(())),
            master_acp: Arc::new(AsyncMutex::new(None)),
            master_acp_pid: Arc::new(AtomicU32::new(0)),
            mcp_url: Mutex::new(String::new()),
            stalled_notified: Mutex::new(HashSet::new()),
            cached_models: Mutex::new(HashMap::new()),
            project_git_locks: Mutex::new(HashMap::new()),
            turn_touched_task_ids: Mutex::new(Vec::new()),
            turn_ui_cards: Mutex::new(Vec::new()),
        });

        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                orch_clone.run_worker_event_loop(worker_event_rx).await;
            });
        }

        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                orch_clone
                    .run_system_callback_loop(system_callback_rx)
                    .await;
            });
        }

        {
            let orch_clone = Arc::clone(&orch);
            tauri::async_runtime::spawn(async move {
                orch_clone.run_stall_watchdog().await;
            });
        }

        orch
    }

    fn project_git_lock(&self, project_id: &str) -> Arc<Mutex<()>> {
        let mut map = self
            .project_git_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(project_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub fn set_mcp_url(&self, url: String) {
        let mut guard = self.mcp_url.lock().unwrap_or_else(|e| e.into_inner());
        *guard = url;
    }

    pub fn get_mcp_url(&self) -> String {
        self.mcp_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn emit_tasks_changed(&self) {
        if let Ok(tasks) = self.db.list_tasks(true) {
            let _ = self.app.emit("tasks-updated", tasks);
        }
    }

    /// Lightweight incremental update for a single task (avoids full-table reload + full-board churn).
    pub fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            let _ = self.app.emit("task-updated", task);
        }
    }

    pub fn emit_projects_changed(&self) {
        if let Ok(projects) = self.db.list_projects() {
            let _ = self.app.emit("projects-updated", projects);
        }
    }

    pub fn emit_master_messages_changed(&self) {
        if let Ok(msgs) = self.db.list_master_messages(200) {
            let _ = self.app.emit("master-messages-updated", msgs);
        }
    }

    pub fn clear_turn_touched_tasks(&self) {
        self.turn_touched_task_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn record_turn_touched_task(&self, task_id: &str) {
        if task_id.trim().is_empty() {
            return;
        }
        let mut guard = self
            .turn_touched_task_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !guard.iter().any(|x| x == task_id) {
            guard.push(task_id.to_string());
        }
    }

    pub fn take_turn_touched_tasks(&self) -> Vec<String> {
        let mut guard = self
            .turn_touched_task_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    pub fn clear_turn_ui_cards(&self) {
        self.turn_ui_cards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn record_turn_ui_card(&self, card: serde_json::Value) {
        let card_type = match card.get("type").and_then(|v| v.as_str()) {
            Some(t) if !t.trim().is_empty() => t.trim(),
            _ => return,
        };
        let mut guard = self
            .turn_ui_cards
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let is_singleton = matches!(card_type, "tasks" | "projects" | "settings" | "repos");
        if is_singleton {
            if let Some(pos) = guard
                .iter()
                .position(|c| c.get("type").and_then(|v| v.as_str()) == Some(card_type))
            {
                guard[pos] = card;
                return;
            }
        } else if card_type == "diff" {
            let pid = card.get("projectId").and_then(|v| v.as_str());
            let tid = card.get("taskId").and_then(|v| v.as_str());
            let scope = card.get("scope").and_then(|v| v.as_str());
            let cref = card.get("commitRef").and_then(|v| v.as_str());
            if let Some(pos) = guard.iter().position(|c| {
                c.get("type").and_then(|v| v.as_str()) == Some("diff")
                    && c.get("projectId").and_then(|v| v.as_str()) == pid
                    && c.get("taskId").and_then(|v| v.as_str()) == tid
                    && c.get("scope").and_then(|v| v.as_str()) == scope
                    && c.get("commitRef").and_then(|v| v.as_str()) == cref
            }) {
                guard[pos] = card;
                return;
            }
        } else if card_type == "git_log" {
            let pid = card.get("projectId").and_then(|v| v.as_str());
            if let Some(pos) = guard.iter().position(|c| {
                c.get("type").and_then(|v| v.as_str()) == Some("git_log")
                    && c.get("projectId").and_then(|v| v.as_str()) == pid
            }) {
                guard[pos] = card;
                return;
            }
        }
        guard.push(card);
    }

    pub fn take_turn_ui_cards(&self) -> Vec<serde_json::Value> {
        let mut guard = self
            .turn_ui_cards
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    pub fn emit_ui_action(&self, kind: &str, payload: serde_json::Value) {
        let _ = self.app.emit(
            "ui-action",
            UiActionEvent {
                kind: kind.to_string(),
                payload,
            },
        );
    }

    pub fn emit_health_changed(&self) {
        let status = self.check_health();
        let _ = self.app.emit("health-updated", status);
    }

    pub fn emit_master_busy(&self, busy: bool, status_text: &str) {
        let _ = self.app.emit(
            "master-busy",
            MasterBusyEvent {
                busy,
                status_text: status_text.to_string(),
            },
        );
    }

    fn send_native_notification(&self, title: &str, body: &str) {
        let enabled = self
            .db
            .load_settings()
            .map(|s| s.notifications_enabled)
            .unwrap_or(true);
        if !enabled {
            return;
        }
        let _ = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
    }

    // ---------- Core Operations ----------

    pub fn shutdown_all(&self) {
        logging::info("orchestrator", "正在关闭所有 Worker 与常驻总控进程...");
        self.workers.stop_all();
        let pid = self.master_acp_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            kill_process_group(pid);
        }
        if let Ok(mut guard) = self.master_acp.try_lock() {
            if let Some(ref mut client) = *guard {
                client.kill();
            }
            *guard = None;
        }
    }

    pub fn cancel_master_turn(&self) -> bool {
        let pid = self.master_acp_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            logging::info("orchestrator", &format!("用户手动中止总控进程 (pid={})", pid));
            kill_process_group(pid);
            let _ = self.app.emit(
                "master-trace",
                MasterTraceEvent {
                    active: false,
                    steps: vec![],
                },
            );
            self.emit_master_busy(false, "");
            return true;
        }
        false
    }

    pub fn check_health(&self) -> HealthStatus {
        let settings = self.db.load_settings().unwrap_or_default();
        let agy_found = std::process::Command::new(&settings.agy_path)
            .arg("--help")
            .env("PATH", crate::worker::enriched_path_env())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let mcp_ready = !self.get_mcp_url().is_empty();
        let master_connected = self.master_acp_pid.load(Ordering::SeqCst) > 0;
        let mut warnings = Vec::new();
        if !agy_found {
            warnings.push(format!(
                "未检测到可执行 agy CLI ({})，请在设置中检查 agy 路径或安装 agy CLI。",
                settings.agy_path
            ));
        }
        if !mcp_ready {
            warnings.push("内置 MCP 控制面尚未就绪，总控工具调度不可用。".to_string());
        }
        HealthStatus {
            agy_found,
            agy_path: settings.agy_path,
            mcp_ready,
            master_connected,
            log_file: logging::log_file_path().to_string_lossy().to_string(),
            warnings,
        }
    }

    pub fn validate_authorized_path(&self, raw_path: &str) -> Result<std::path::PathBuf> {
        let expanded = expand_tilde(raw_path.trim());
        let target = std::fs::canonicalize(&expanded)
            .map_err(|_| anyhow!("目标目录不存在或无权访问: {}", raw_path))?;
        let projects = self.db.list_projects()?;
        for p in &projects {
            if let Ok(base) = std::fs::canonicalize(&p.path) {
                if target == base || target.starts_with(&base) {
                    return Ok(target);
                }
            }
        }
        let tasks = self.db.list_tasks(true)?;
        for t in &tasks {
            if let Ok(wt) = std::fs::canonicalize(&t.workdir) {
                if target == wt || target.starts_with(&wt) {
                    return Ok(target);
                }
            }
        }
        Err(anyhow!("安全拦截：路径不在任何已登记项目或任务工作区内"))
    }

    pub fn open_path_in_terminal(&self, raw_path: &str) -> Result<()> {
        let safe_path = self.validate_authorized_path(raw_path)?;
        std::process::Command::new("open")
            .arg("-a")
            .arg("Terminal")
            .arg(&safe_path)
            .spawn()
            .map_err(|e| anyhow!("打开终端失败: {}", e))?;
        Ok(())
    }

    pub fn open_path_in_ide(&self, raw_path: &str) -> Result<()> {
        let safe_path = self.validate_authorized_path(raw_path)?;
        let ide_cmd = self
            .db
            .load_settings()
            .map(|s| s.ide_command)
            .unwrap_or_else(|_| "code".to_string());
        let (bin, extra_args) =
            parse_ide_command(&ide_cmd).map_err(|e| anyhow!(e))?;
        let res = std::process::Command::new(&bin)
            .args(&extra_args)
            .arg(&safe_path)
            .env("PATH", crate::worker::enriched_path_env())
            .spawn();
        if res.is_err() {
            std::process::Command::new("open")
                .arg(&safe_path)
                .spawn()
                .map_err(|e| anyhow!("打开目录失败: {}", e))?;
        }
        Ok(())
    }

    pub fn scan_local_repos(
        &self,
        root: Option<&str>,
        max_depth: usize,
    ) -> Result<Vec<serde_json::Value>> {
        let raw_root = root
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("~");
        let expanded = expand_tilde(raw_root);
        let root_path = std::fs::canonicalize(&expanded)
            .map_err(|_| anyhow!("扫描目录不存在或无权访问: {}", raw_root))?;
        if !root_path.is_dir() {
            return Err(anyhow!("目标不是文件夹: {}", raw_root));
        }

        let depth_limit = max_depth.clamp(1, 3);
        let existing_paths: HashSet<String> = self
            .db
            .list_projects()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| std::fs::canonicalize(&p.path).ok())
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        let skip_names: HashSet<&str> = [
            "node_modules",
            "target",
            "dist",
            "build",
            "Library",
            "Applications",
            "Pictures",
            "Movies",
            "Music",
            "Public",
            "Downloads",
            "Desktop",
            "Documents",
            "venv",
            ".venv",
            "__pycache__",
        ]
        .into_iter()
        .collect();

        let mut found: Vec<(i64, serde_json::Value)> = Vec::new();
        let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root_path, 0)];

        while let Some((dir, depth)) = stack.pop() {
            if found.len() >= 60 {
                break;
            }
            if dir.join(".git").exists() {
                let canon_str = dir.to_string_lossy().to_string();
                let name = dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| canon_str.clone());
                let branch = std::fs::read_to_string(dir.join(".git").join("HEAD"))
                    .ok()
                    .and_then(|s| {
                        s.trim()
                            .strip_prefix("ref: refs/heads/")
                            .map(|b| b.to_string())
                    })
                    .unwrap_or_default();
                let mtime = std::fs::metadata(&dir)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                found.push((
                    mtime,
                    serde_json::json!({
                        "name": name,
                        "path": canon_str,
                        "branch": branch,
                        "already_registered": existing_paths.contains(&canon_str),
                    }),
                ));
                continue;
            }

            if depth >= depth_limit {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if fname.starts_with('.') || skip_names.contains(fname) {
                    continue;
                }
                stack.push((path, depth + 1));
            }
        }

        found.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(found.into_iter().take(40).map(|(_, v)| v).collect())
    }

    pub fn save_attachment_bytes(&self, bytes: Vec<u8>, file_name: Option<String>) -> Result<Attachment> {
        let att = attachments::save_image_bytes(&bytes, file_name.as_deref())?;
        self.db.insert_attachment(&att)?;
        Ok(att)
    }

    pub fn save_attachment_path(&self, path: String) -> Result<Attachment> {
        let att = attachments::save_image_from_path(&path)?;
        self.db.insert_attachment(&att)?;
        Ok(att)
    }

    pub fn read_attachment_data_url(&self, attachment_id: &str) -> Result<String> {
        let att = self
            .db
            .get_attachment(attachment_id)?
            .ok_or_else(|| anyhow!("找不到附件: {}", attachment_id))?;
        attachments::read_attachment_data_url(&att)
    }

    pub fn register_project(
        &self,
        id: Option<String>,
        name: String,
        path: String,
        description: String,
        default_mode: String,
        init_script: Option<String>,
        default_instructions: String,
    ) -> Result<Project> {
        let expanded_path = expand_tilde(path.trim());
        if expanded_path.is_empty() || !Path::new(&expanded_path).is_dir() {
            return Err(anyhow!("项目目录不存在: {}", path.trim()));
        }
        let canonical = std::fs::canonicalize(&expanded_path)
            .map_err(|_| anyhow!("无法解析项目路径: {}", path.trim()))?;
        if canonical.parent().is_none() {
            return Err(anyhow!("安全限制：不能将系统根目录注册为项目"));
        }
        let app_data = data_dir();
        if canonical == app_data || canonical.starts_with(&app_data) {
            return Err(anyhow!("安全限制：不能将 Agent Teams 内部数据目录注册为项目"));
        }
        if let Some(home) = dirs::home_dir() {
            for forbidden in [".ssh", ".gnupg", ".aws"] {
                let fp = home.join(forbidden);
                if canonical == fp || canonical.starts_with(&fp) {
                    return Err(anyhow!("安全限制：不能将敏感凭据目录注册为项目"));
                }
            }
        }
        let inferred_name = if name.trim().is_empty() {
            canonical
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "project".to_string())
        } else {
            name.trim().to_string()
        };
        let proj = Project {
            id: id
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            name: inferred_name,
            path: canonical.to_string_lossy().to_string(),
            description: description.trim().to_string(),
            default_mode: normalize_mode(&default_mode).to_string(),
            init_script: init_script.and_then(|s| {
                let t = s.trim().to_string();
                if t.is_empty() {
                    None
                } else {
                    Some(t)
                }
            }),
            default_instructions: default_instructions.trim().to_string(),
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.upsert_project(&proj)?;
        self.emit_projects_changed();
        Ok(proj)
    }

    pub fn delete_project(&self, id: &str) -> Result<()> {
        let proj_opt = self.db.get_project(id)?;
        let tasks = self.db.list_tasks_for_project(id)?;
        let git_lock = self.project_git_lock(id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

        for t in &tasks {
            self.workers.detach_and_stop(&t.id);
            if t.isolation_type == "worktree" {
                if let Some(ref proj) = proj_opt {
                    let _ = git::cleanup_worktree(
                        &proj.path,
                        &t.workdir,
                        t.branch_name.as_deref(),
                        true,
                    );
                }
            }
        }

        self.db.delete_project(id)?;
        self.emit_projects_changed();
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn set_default_worker_mode(
        &self,
        mode: &str,
        apply_to_existing_projects: bool,
    ) -> Result<AppSettings> {
        let normalized = normalize_mode(mode).to_string();
        let mut settings = self.db.load_settings()?;
        settings.default_worker_mode = normalized.clone();
        self.db.save_settings(&settings)?;
        if apply_to_existing_projects {
            self.db.update_all_projects_default_mode(&normalized)?;
            self.emit_projects_changed();
        }
        let _ = self.app.emit("settings-updated", settings.clone());
        Ok(settings)
    }

    pub fn update_task_mode(&self, task_id: &str, mode: &str) -> Result<Task> {
        let normalized = normalize_mode(mode);
        self.db.update_task_mode(task_id, normalized)?;
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(task)
    }

    pub fn update_task_model(&self, task_id: &str, model: &str) -> Result<Task> {
        self.db.update_task_model(task_id, model.trim())?;
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        Ok(task)
    }

    pub async fn set_master_model(self: &Arc<Self>, model: &str) -> Result<AppSettings> {
        let mut settings = self.db.load_settings()?;
        settings.master_model = model.trim().to_string();
        self.db.save_settings(&settings)?;
        master::sync_master_model(self, &settings.master_model).await;
        let _ = self.app.emit("settings-updated", settings.clone());
        Ok(settings)
    }

    fn effective_provider_paths(&self, settings: &AppSettings) -> HashMap<String, String> {
        let mut custom_paths = settings.provider_paths.clone();
        if !settings.agy_path.trim().is_empty() && !custom_paths.contains_key("agy") {
            custom_paths.insert("agy".to_string(), settings.agy_path.clone());
        }
        custom_paths
    }

    pub fn detect_providers(&self) -> Vec<ProviderBinaryStatus> {
        let settings = self.db.load_settings().unwrap_or_default();
        let custom_paths = self.effective_provider_paths(&settings);
        self.provider_registry.detect_all_providers(&custom_paths)
    }

    pub fn list_models_for_provider(
        &self,
        provider_id: Option<&str>,
        force_refresh: bool,
    ) -> Vec<ModelInfo> {
        let settings = self.db.load_settings().unwrap_or_default();
        let custom_paths = self.effective_provider_paths(&settings);
        let canonical_id = provider_id
            .map(normalize_provider_id)
            .unwrap_or_else(|| "agy".to_string());

        if !force_refresh {
            if let Some(cached) = self
                .cached_models
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&canonical_id)
                .cloned()
            {
                if !cached.is_empty() {
                    return cached;
                }
            }
        }

        let provider = self
            .provider_registry
            .resolve_provider(Some(&canonical_id), &custom_paths);

        let models = match provider {
            Some(p) => {
                let bin_override = custom_paths
                    .get(p.id())
                    .map(|s| s.as_str())
                    .filter(|s| !s.trim().is_empty());
                p.list_models(bin_override)
            }
            None => vec![],
        };

        self.cached_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(canonical_id, models.clone());
        models
    }

    pub fn dispatch_task(&self, input: DispatchTaskInput) -> Result<Task> {
        let project = self
            .db
            .find_project_by_name_or_id(&input.project_id)?
            .ok_or_else(|| anyhow!("找不到项目: {}", input.project_id))?;

        let settings = self.db.load_settings().unwrap_or_default();
        let task_id = Uuid::new_v4().to_string();
        let req_iso = input.isolation.as_deref().unwrap_or("auto");
        let mode = input
            .mode
            .map(|m| normalize_mode(&m).to_string())
            .unwrap_or_else(|| normalize_mode(&settings.default_worker_mode).to_string());

        let resolved_attachments = self.db.get_attachments_by_ids(
            &input
                .attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        let model = input
            .model
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| settings.worker_model.clone());

        let provider = input
            .provider
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(normalize_provider_id)
            .unwrap_or_else(|| normalize_provider_id(&settings.default_worker_provider));

        // Hold per-project git lock across running_count check + worktree creation + task insert
        // to eliminate TOCTOU race where two concurrent dispatches both land in `direct` mode.
        let (task, init_warning) = {
            let git_lock = self.project_git_lock(&project.id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
            let running_count = self.db.count_running_tasks_for_project(&project.id)?;

            let prepared = git::prepare_workdir(
                &project.path,
                &project.name,
                &task_id,
                &input.title,
                req_iso,
                running_count,
                project.init_script.as_deref(),
            )?;

            let now = Utc::now().timestamp_millis();
            let task = Task {
                id: task_id.clone(),
                project_id: project.id.clone(),
                project_name: project.name.clone(),
                title: input.title.trim().to_string(),
                prompt: input.prompt.trim().to_string(),
                status: "running".to_string(),
                mode: mode.clone(),
                model,
                provider: provider.clone(),
                isolation_type: prepared.isolation_type,
                workdir: prepared.workdir.clone(),
                branch_name: prepared.branch_name,
                base_branch: prepared.base_branch,
                agy_conversation_id: None,
                latest_step_text: format!("正在启动 {} 子 Agent...", provider),
                final_summary: None,
                error_message: None,
                waiting_reason: None,
                total_tokens: 0,
                diff_files_count: 0,
                diff_additions: 0,
                diff_deletions: 0,
                last_activity_at: now,
                created_at: now,
                updated_at: now,
            };

            if let Err(e) = self.db.insert_task(&task) {
                if task.isolation_type == "worktree" {
                    let _ = git::cleanup_worktree(
                        &project.path,
                        &task.workdir,
                        task.branch_name.as_deref(),
                        true,
                    );
                }
                return Err(e);
            }
            (task, prepared.init_warning)
        };

        let _ = self.db.append_task_event_with_attachments(
            &task.id,
            "dispatch",
            None,
            Some("user_input"),
            &format!(
                "派发任务到 {} [{} | {}]\n指令：{}",
                task.workdir, task.isolation_type, task.mode, task.prompt
            ),
            &resolved_attachments,
        );
        if let Some(warn_msg) = init_warning {
            let _ = self.db.append_task_event(
                &task.id,
                "waiting_input",
                None,
                None,
                &format!("Worktree 初始化脚本警告：{}", warn_msg),
            );
        }
        self.emit_tasks_changed();

        let effective_prompt = if project.default_instructions.trim().is_empty() {
            task.prompt.clone()
        } else {
            format!(
                "{}\n\n[项目默认规范与约束]\n{}",
                task.prompt,
                project.default_instructions.trim()
            )
        };

        let att_paths: Vec<String> = resolved_attachments
            .iter()
            .map(|a| a.storage_path.clone())
            .collect();
        self.spawn_worker_run(&task, effective_prompt, false, att_paths)?;
        Ok(task)
    }

    pub fn send_to_task(
        &self,
        task_id: &str,
        message: String,
        override_mode: Option<String>,
        override_model: Option<String>,
        force_skip_permissions: bool,
        attachment_ids: Vec<String>,
    ) -> Result<Task> {
        let _ = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;

        let resolved_attachments = self.db.get_attachments_by_ids(
            &attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        self.stalled_notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task_id);

        // Persist updated mode into SQLite BEFORE spawning!
        if let Some(m) = override_mode {
            let normalized = normalize_mode(&m);
            self.db.update_task_mode(task_id, normalized)?;
        } else if force_skip_permissions {
            // Approving permissions upgrades the task to turbo cleanly so it won't stall again
            self.db.update_task_mode(task_id, "turbo")?;
        }

        if let Some(mdl) = override_model {
            self.db.update_task_model(task_id, mdl.trim())?;
        }

        let effective_msg = if message.trim().is_empty() && !resolved_attachments.is_empty() {
            "请查看我新附带的图片并结合上下文继续处理。".to_string()
        } else {
            message
        };

        self.db.update_task_status(
            task_id,
            "running",
            Some("收到新指令，继续执行中..."),
            None,
            None,
            None,
        )?;
        if let Ok(ev) = self.db.append_task_event_with_attachments(
            task_id,
            "followup",
            None,
            Some("user_input"),
            &format!("追问/批复：{}", effective_msg),
            &resolved_attachments,
        ) {
            let _ = self.app.emit("task-event", ev);
        }

        let refreshed = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        self.emit_tasks_changed();
        let att_paths: Vec<String> = resolved_attachments
            .iter()
            .map(|a| a.storage_path.clone())
            .collect();
        self.spawn_worker_run(&refreshed, effective_msg, force_skip_permissions, att_paths)?;
        Ok(refreshed)
    }

    fn spawn_worker_run(
        &self,
        task: &Task,
        prompt: String,
        force_skip_permissions: bool,
        attachment_paths: Vec<String>,
    ) -> Result<()> {
        let settings = self.db.load_settings().unwrap_or_default();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        // Allocates a fresh run_id and cancels any older run cleanly without race clobbering
        let run_id = self.workers.start_new_run(task.id.clone(), cancel_tx);

        let effective_model = if !task.model.trim().is_empty() {
            task.model.clone()
        } else {
            settings.worker_model.clone()
        };

        let provider_id = normalize_provider_id(&task.provider);
        let provider_kind = AgentCliKind::from_id(&provider_id);
        let custom_paths = self.effective_provider_paths(&settings);
        let tx = self.worker_event_tx.clone();
        let workers = Arc::clone(&self.workers);

        if provider_kind == AgentCliKind::Agy {
            let agy_bin = custom_paths
                .get("agy")
                .cloned()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(settings.agy_path);
            let opts = AgyRunOptions {
                agy_path: agy_bin,
                task_id: task.id.clone(),
                run_id,
                workdir: task.workdir.clone(),
                prompt,
                mode: task.mode.clone(),
                model: effective_model,
                conversation_id: task.agy_conversation_id.clone(),
                skip_permissions: force_skip_permissions || task.mode == "turbo",
                attachment_paths,
            };
            tauri::async_runtime::spawn(async move {
                run_agy_worker(opts, workers, tx, cancel_rx).await;
            });
        } else {
            let provider = self
                .provider_registry
                .resolve_provider(Some(&provider_id), &custom_paths)
                .ok_or_else(|| anyhow!("找不到已注册的 CLI Provider: {}", provider_id))?;
            let binary_override = custom_paths
                .get(provider.id())
                .cloned()
                .filter(|s| !s.trim().is_empty());
            let req = ProviderRunRequest {
                task_id: task.id.clone(),
                run_id,
                workdir: task.workdir.clone(),
                prompt,
                mode: task.mode.clone(),
                model: effective_model,
                session_id: task.agy_conversation_id.clone(),
                skip_permissions: force_skip_permissions || task.mode == "turbo",
                attachment_paths,
                mcp_url: None,
                extra_dirs: vec![],
                binary_override,
            };
            let tid = task.id.clone();
            tauri::async_runtime::spawn(async move {
                run_provider_worker(provider, req, tid, run_id, workers, tx, cancel_rx).await;
            });
        }
        Ok(())
    }

    pub fn stop_task(&self, task_id: &str) -> Result<()> {
        let stopped = self.workers.stop(task_id);
        self.stalled_notified.lock().unwrap_or_else(|e| e.into_inner()).remove(task_id);
        if !stopped {
            self.db.update_task_status(
                task_id,
                "stopped",
                Some("已手动停止"),
                None,
                None,
                None,
            )?;
            let _ = self
                .db
                .append_task_event(task_id, "stopped", None, None, "任务已手动停止");
            self.emit_tasks_changed();
        }
        Ok(())
    }

    pub fn archive_task(&self, task_id: &str) -> Result<()> {
        // Detach run BEFORE writing archived status so late WorkerEvent::Stopped cannot overwrite it
        self.workers.detach_and_stop(task_id);
        self.db
            .update_task_status(task_id, "archived", None, None, None, None)?;
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn unarchive_task(&self, task_id: &str) -> Result<()> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let target_status = if task
            .final_summary
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            "done"
        } else {
            "stopped"
        };
        self.db
            .update_task_status(task_id, target_status, None, None, None, None)?;
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn delete_task(&self, task_id: &str) -> Result<()> {
        self.workers.detach_and_stop(task_id);
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            if task.isolation_type == "worktree" {
                let git_lock = self.project_git_lock(&task.project_id);
                let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(Some(project)) = self.db.get_project(&task.project_id) {
                    let _ = git::cleanup_worktree(
                        &project.path,
                        &task.workdir,
                        task.branch_name.as_deref(),
                        true,
                    );
                }
            }
        }
        self.db.delete_task(task_id)?;
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn get_task_diff(&self, task_id: &str) -> Result<DiffResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        let diff = git::get_diff(
            &task.workdir,
            task.base_branch.as_deref(),
            &task.isolation_type,
        )?;
        let _ = self.db.update_task_diff_stats(
            task_id,
            diff.files.len() as i64,
            diff.total_additions,
            diff.total_deletions,
        );
        self.emit_task_updated(task_id);
        Ok(diff)
    }

    pub fn get_project_diff(
        &self,
        project_key: &str,
        scope: &str,
        commit_ref: Option<&str>,
    ) -> Result<ProjectDiffResponse> {
        let project = self
            .db
            .find_project_by_name_or_id(project_key)?
            .ok_or_else(|| anyhow!("找不到项目: {}", project_key))?;
        let (diff, resolved_scope, resolved_ref, commit_subject) =
            git::get_project_diff(&project.path, scope, commit_ref)?;
        Ok(ProjectDiffResponse {
            project_id: project.id,
            project_name: project.name,
            project_path: project.path,
            scope: resolved_scope,
            commit_ref: resolved_ref,
            commit_subject,
            diff,
        })
    }

    pub fn get_project_git_log(
        &self,
        project_key: &str,
        limit: usize,
    ) -> Result<ProjectGitLog> {
        let project = self
            .db
            .find_project_by_name_or_id(project_key)?
            .ok_or_else(|| anyhow!("找不到项目: {}", project_key))?;
        let (branch, is_git_repo, dirty_files_count, commits) =
            git::get_git_log(&project.path, limit)?;
        Ok(ProjectGitLog {
            project_id: project.id,
            project_name: project.name,
            project_path: project.path,
            branch,
            is_git_repo,
            dirty_files_count,
            commits,
        })
    }

    pub fn merge_task_worktree(&self, task_id: &str) -> Result<MergeResult> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.isolation_type != "worktree" {
            return Err(anyhow!("该任务直接在主目录运行，无需合并 worktree"));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;
        let branch = task
            .branch_name
            .as_deref()
            .ok_or_else(|| anyhow!("任务没有记录分支名"))?;
        let base = task.base_branch.as_deref().unwrap_or("main");

        let git_lock = self.project_git_lock(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
        let res = git::merge_worktree(&project.path, &task.workdir, branch, base, &task.title)?;
        let _ = self
            .db
            .append_task_event(task_id, "merge", None, None, &res.message);
        self.emit_task_updated(task_id);
        Ok(res)
    }

    pub fn cleanup_task_worktree(&self, task_id: &str, delete_branch: bool) -> Result<String> {
        let task = self
            .db
            .get_task(task_id)?
            .ok_or_else(|| anyhow!("找不到任务: {}", task_id))?;
        if task.isolation_type != "worktree" {
            return Err(anyhow!("该任务不是 worktree 隔离任务"));
        }
        let project = self
            .db
            .get_project(&task.project_id)?
            .ok_or_else(|| anyhow!("找不到所属项目"))?;

        self.workers.detach_and_stop(task_id);
        let git_lock = self.project_git_lock(&task.project_id);
        let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
        let msg = git::cleanup_worktree(
            &project.path,
            &task.workdir,
            task.branch_name.as_deref(),
            delete_branch,
        )?;
        let _ = self.db.update_task_workdir_and_isolation(
            task_id,
            "direct",
            &project.path,
            task.base_branch.as_deref(),
        );
        let _ = self.db.update_task_status(
            task_id,
            "archived",
            Some("已清理 Worktree 并归档"),
            None,
            None,
            None,
        );
        let _ = self
            .db
            .append_task_event(task_id, "cleanup", None, None, &msg);
        self.emit_tasks_changed();
        Ok(msg)
    }

    pub async fn send_master_user_message(
        self: &Arc<Self>,
        content: String,
        attachment_ids: Vec<String>,
    ) -> Result<MasterMessage> {
        let resolved_attachments = self.db.get_attachments_by_ids(
            &attachment_ids
                .into_iter()
                .take(attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .collect::<Vec<_>>(),
        )?;

        let trimmed = content.trim().to_string();
        if trimmed.is_empty() && resolved_attachments.is_empty() {
            return Err(anyhow!("消息不能为空"));
        }
        let display_text = if trimmed.is_empty() {
            "请查看附带的图片".to_string()
        } else {
            trimmed
        };

        let user_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "user".to_string(),
            content: display_text.clone(),
            related_task_ids: vec![],
            attachments: resolved_attachments.clone(),
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.append_master_message(&user_msg)?;
        self.emit_master_messages_changed();

        let _guard = self.master_lock.lock().await;
        self.clear_turn_touched_tasks();
        self.clear_turn_ui_cards();
        self.emit_master_busy(true, "总控大管家正在调度...");

        let reply_res =
            master::run_master_turn(self, &display_text, &resolved_attachments, false).await;

        let reply_text = match reply_res {
            Ok(text) => text,
            Err(e) => format!("总控执行出错：{}", e),
        };

        let touched_task_ids = self.take_turn_touched_tasks();
        let turn_cards = self.take_turn_ui_cards();
        let final_reply_text = merge_turn_ui_cards(&reply_text, turn_cards);
        let assistant_msg = MasterMessage {
            id: Uuid::new_v4().to_string(),
            role: "assistant".to_string(),
            content: final_reply_text,
            related_task_ids: touched_task_ids,
            attachments: vec![],
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.append_master_message(&assistant_msg)?;
        // Emit persisted message FIRST, then clear stream, trace & busy to prevent UI height-collapse flash
        self.emit_master_messages_changed();
        let _ = self.app.emit(
            "master-stream",
            MasterStreamEvent {
                active: false,
                role: "assistant".to_string(),
                text: String::new(),
            },
        );
        let _ = self.app.emit(
            "master-trace",
            MasterTraceEvent {
                active: false,
                steps: vec![],
            },
        );
        self.emit_master_busy(false, "");
        self.emit_tasks_changed();
        self.emit_projects_changed();
        Ok(assistant_msg)
    }

    pub async fn reset_master_context(self: &Arc<Self>) -> Result<()> {
        let _guard = self.master_lock.lock().await;
        let mut settings = self.db.load_settings()?;
        settings.master_conversation_id = None;
        self.db.save_settings(&settings)?;
        let _ = master::reset_warm_master(self).await;
        self.db.clear_master_messages()?;
        self.emit_master_messages_changed();
        Ok(())
    }

    pub fn update_settings(&self, mut settings: AppSettings) -> Result<AppSettings> {
        if settings.master_conversation_id.is_none() {
            if let Ok(cur) = self.db.load_settings() {
                settings.master_conversation_id = cur.master_conversation_id;
            }
        }
        settings.default_worker_mode = normalize_mode(&settings.default_worker_mode).to_string();
        settings.language = i18n::normalize_locale(&settings.language).as_code().to_string();
        settings.default_worker_provider = normalize_provider_id(&settings.default_worker_provider);
        settings.master_provider = normalize_provider_id(&settings.master_provider);
        self.db.save_settings(&settings)?;
        let _ = self.app.emit("settings-updated", settings.clone());
        Ok(settings)
    }

    // ---------- Background Loops ----------

    async fn run_worker_event_loop(
        self: Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<WorkerEvent>,
    ) {
        while let Some(evt) = rx.recv().await {
            match evt {
                WorkerEvent::Init {
                    task_id,
                    run_id,
                    conversation_id,
                    model,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    let _ = self
                        .db
                        .update_task_conversation_id(&task_id, &conversation_id);
                    if let Some(ref m) = model {
                        if !m.trim().is_empty() {
                            let _ = self.db.update_task_model(&task_id, m.trim());
                        }
                    }
                    let model_note = model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|m| format!(" · 模型: {}", m))
                        .unwrap_or_default();
                    let _ = self.db.append_task_event(
                        &task_id,
                        "init",
                        None,
                        None,
                        &format!("会话已建立 ({}){}", conversation_id, model_note),
                    );
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::Preview {
                    task_id,
                    run_id,
                    summary_text,
                    total_tokens,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self
                        .db
                        .update_task_progress(&task_id, &summary_text, total_tokens);
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::Stream {
                    task_id,
                    run_id,
                    active,
                    text,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id,
                            active,
                            text,
                        },
                    );
                }
                WorkerEvent::Step {
                    task_id,
                    run_id,
                    step_index,
                    step_type,
                    summary_text,
                    raw_content,
                    total_tokens,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);
                    let _ = self
                        .db
                        .update_task_progress(&task_id, &summary_text, total_tokens);
                    if let Ok(ev) = self.db.append_task_event(
                        &task_id,
                        "step",
                        step_index,
                        Some(&step_type),
                        &raw_content,
                    ) {
                        let _ = self.app.emit("task-event", ev);
                    }
                    self.emit_task_updated(&task_id);
                }
                WorkerEvent::Done {
                    task_id,
                    run_id,
                    response,
                    total_tokens,
                    denied_actions,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.workers.finish_run(&task_id, run_id);
                    self.stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&task_id);

                    let task_opt = self.db.get_task(&task_id).ok().flatten();
                    let mode = task_opt
                        .as_ref()
                        .map(|t| t.mode.as_str())
                        .unwrap_or("turbo");

                    if let Some(tok) = total_tokens {
                        let _ = self.db.update_task_progress(&task_id, "处理完成", Some(tok));
                    }

                    // Run git diff on blocking pool so worker event loop stays responsive
                    if let Some(ref t) = task_opt {
                        let workdir = t.workdir.clone();
                        let base_branch = t.base_branch.clone();
                        let isolation_type = t.isolation_type.clone();
                        if let Ok(Ok(diff)) = tokio::task::spawn_blocking(move || {
                            git::get_diff(&workdir, base_branch.as_deref(), &isolation_type)
                        })
                        .await
                        {
                            let _ = self.db.update_task_diff_stats(
                                &task_id,
                                diff.files.len() as i64,
                                diff.total_additions,
                                diff.total_deletions,
                            );
                        }
                    }

                    let short_summary: String = response.trim().chars().take(1800).collect();

                    let (new_status, step_text, waiting_reason, cb_kind) =
                        if !denied_actions.is_empty() {
                            let reason = format!(
                                "触发权限拦截（可一键切 Turbo 继续）：{}",
                                denied_actions.join("、")
                            );
                            ("waiting_input", "等待权限确认", Some(reason), "waiting_input")
                        } else if mode == "plan" {
                            (
                                "waiting_input",
                                "方案已生成，等你确认后执行",
                                Some(
                                    "当前为 Plan 模式，方案已输出，确认后可切 Turbo 模式实施。"
                                        .to_string(),
                                ),
                                "waiting_input",
                            )
                        } else {
                            ("done", "已完成，待验收", None, "done")
                        };

                    let _ = self.db.update_task_status(
                        &task_id,
                        new_status,
                        Some(step_text),
                        Some(&short_summary),
                        None,
                        waiting_reason.as_deref(),
                    );
                    if let Ok(ev) = self.db.append_task_event(
                        &task_id,
                        cb_kind,
                        None,
                        Some("agent_response"),
                        if response.trim().is_empty() {
                            waiting_reason.as_deref().unwrap_or("执行结束")
                        } else {
                            &response
                        },
                    ) {
                        let _ = self.app.emit("task-event", ev);
                    }
                    // Clear stream AFTER persisting done event to prevent UI collapse flash
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    self.emit_tasks_changed();

                    if let Some(t) = self.db.get_task(&task_id).ok().flatten() {
                        let loc = i18n::normalize_locale(
                            &self.db.load_settings().map(|s| s.language).unwrap_or_default(),
                        );
                        let diff_detail = match loc {
                            i18n::Locale::ZhCn => format!(
                                "改 {} 文件 +{} -{}",
                                t.diff_files_count, t.diff_additions, t.diff_deletions
                            ),
                            i18n::Locale::EnUs => format!(
                                "{} files +{} -{}",
                                t.diff_files_count, t.diff_additions, t.diff_deletions
                            ),
                        };
                        let notif = i18n::notification_text_with_detail(
                            cb_kind,
                            &t.project_name,
                            &t.title,
                            Some(&diff_detail),
                            loc,
                        );
                        self.send_native_notification(&notif.title, &notif.body);

                        let _ = self.system_callback_tx.send(SystemCallbackEvent {
                            task_id: t.id,
                            project_name: t.project_name,
                            task_title: t.title,
                            kind: cb_kind.to_string(),
                            detail: format!(
                                "状态: {}\n权限模式: {}\n变更: {} 个文件 (+{} -{})\n等待原因: {}\n子 Agent 输出摘要:\n{}",
                                cb_kind,
                                t.mode,
                                t.diff_files_count,
                                t.diff_additions,
                                t.diff_deletions,
                                waiting_reason.unwrap_or_else(|| "无".to_string()),
                                short_summary
                            ),
                        });
                    }
                }
                WorkerEvent::Error {
                    task_id,
                    run_id,
                    message,
                } => {
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.workers.finish_run(&task_id, run_id);
                    self.stalled_notified.lock().unwrap_or_else(|e| e.into_inner()).remove(&task_id);
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    let _ = self.db.update_task_status(
                        &task_id,
                        "error",
                        Some("执行出错，请查看详情"),
                        None,
                        Some(&message),
                        None,
                    );
                    if let Ok(ev) =
                        self.db
                            .append_task_event(&task_id, "error", None, None, &message)
                    {
                        let _ = self.app.emit("task-event", ev);
                    }
                    self.emit_tasks_changed();

                    if let Some(t) = self.db.get_task(&task_id).ok().flatten() {
                        let loc = i18n::normalize_locale(
                            &self.db.load_settings().map(|s| s.language).unwrap_or_default(),
                        );
                        let short_err: String = message.chars().take(80).collect();
                        let notif = i18n::notification_text_with_detail(
                            "error",
                            &t.project_name,
                            &t.title,
                            Some(&short_err),
                            loc,
                        );
                        self.send_native_notification(&notif.title, &notif.body);
                        let _ = self.system_callback_tx.send(SystemCallbackEvent {
                            task_id: t.id,
                            project_name: t.project_name,
                            task_title: t.title,
                            kind: "error".to_string(),
                            detail: message,
                        });
                    }
                }
                WorkerEvent::Stopped { task_id, run_id } => {
                    // Crucial: ignore Stopped emitted by an old run superseded by send_to_task!
                    if !self.workers.is_current_run(&task_id, run_id) {
                        continue;
                    }
                    self.workers.finish_run(&task_id, run_id);
                    self.stalled_notified.lock().unwrap_or_else(|e| e.into_inner()).remove(&task_id);
                    let _ = self.app.emit(
                        "task-stream",
                        TaskStreamEvent {
                            task_id: task_id.clone(),
                            active: false,
                            text: String::new(),
                        },
                    );
                    let _ = self.db.update_task_status(
                        &task_id,
                        "stopped",
                        Some("已停止（可随时续跑）"),
                        None,
                        None,
                        None,
                    );
                    let _ = self
                        .db
                        .append_task_event(&task_id, "stopped", None, None, "进程已中止");
                    self.emit_tasks_changed();
                }
            }
        }
    }

    async fn run_system_callback_loop(
        self: Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<SystemCallbackEvent>,
    ) {
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            while let Ok(more) = rx.try_recv() {
                batch.push(more);
            }

            let related_ids: Vec<String> = batch.iter().map(|e| e.task_id.clone()).collect();
            let mut prompt = String::from(
                "[系统事件自动回调 — 请直接向用户做精炼汇报（无需调用任何工具），每个事件用 2~3 句说清：哪个项目/任务、干了什么或卡在哪、建议下一步动作；并在末尾附上 <next_actions>[...]</next_actions> 给出 2~3 个一键下一步快捷动作]\n\n",
            );
            for (idx, ev) in batch.iter().enumerate() {
                prompt.push_str(&format!(
                    "{}. [{}] 任务《{}》(task_id: {}) — 事件类型: {}\n{}\n\n",
                    idx + 1,
                    ev.project_name,
                    ev.task_title,
                    ev.task_id,
                    ev.kind,
                    ev.detail
                ));
            }

            let _guard = self.master_lock.lock().await;
            self.emit_master_busy(true, "总控正在汇总子 Agent 进展...");
            let summary = match master::run_master_turn(&self, &prompt, &[], true).await {
                Ok(text) if !text.trim().is_empty() => text,
                _ => batch
                    .iter()
                    .map(|e| {
                        format!(
                            "• [{}] 《{}》({})：{}",
                            e.project_name,
                            e.task_title,
                            e.kind,
                            e.detail.lines().next().unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };

            let msg = MasterMessage {
                id: Uuid::new_v4().to_string(),
                role: "system_event".to_string(),
                content: summary,
                related_task_ids: related_ids,
                attachments: vec![],
                created_at: Utc::now().timestamp_millis(),
            };
            let _ = self.db.append_master_message(&msg);
            self.emit_master_messages_changed();
            let _ = self.app.emit(
                "master-stream",
                MasterStreamEvent {
                    active: false,
                    role: "system_event".to_string(),
                    text: String::new(),
                },
            );
            let _ = self.app.emit(
                "master-trace",
                MasterTraceEvent {
                    active: false,
                    steps: vec![],
                },
            );
            self.emit_master_busy(false, "");
        }
    }

    async fn run_stall_watchdog(self: Arc<Self>) {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            let timeout_mins = self
                .db
                .load_settings()
                .map(|s| s.stall_timeout_minutes)
                .unwrap_or(8)
                .max(1);
            let threshold_ms = timeout_mins * 60 * 1000;
            let now = Utc::now().timestamp_millis();

            if let Ok(tasks) = self.db.list_tasks(false) {
                let mut to_notify = Vec::new();
                {
                    let mut notified = self.stalled_notified.lock().unwrap_or_else(|e| e.into_inner());
                    let active_ids: HashSet<String> = tasks
                        .iter()
                        .filter(|t| t.status == "running")
                        .map(|t| t.id.clone())
                        .collect();
                    notified.retain(|id| active_ids.contains(id));

                    for t in tasks {
                        if t.status == "running"
                            && now - t.last_activity_at >= threshold_ms
                            && !notified.contains(&t.id)
                        {
                            notified.insert(t.id.clone());
                            to_notify.push(t);
                        }
                    }
                }

                for t in to_notify {
                    let mins = (now - t.last_activity_at) / 60_000;
                    let detail = format!(
                        "该任务已连续 {} 分钟没有新步骤输出（最后状态：{}），可能卡在长命令或外部依赖上。",
                        mins, t.latest_step_text
                    );
                    let loc = i18n::normalize_locale(
                        &self.db.load_settings().map(|s| s.language).unwrap_or_default(),
                    );
                    let stall_detail = match loc {
                        i18n::Locale::ZhCn => format!("已 {} 分钟无新进展", mins),
                        i18n::Locale::EnUs => format!("No output for {}m", mins),
                    };
                    let notif = i18n::notification_text_with_detail(
                        "stalled",
                        &t.project_name,
                        &t.title,
                        Some(&stall_detail),
                        loc,
                    );
                    self.send_native_notification(&notif.title, &notif.body);
                    let _ = self.system_callback_tx.send(SystemCallbackEvent {
                        task_id: t.id,
                        project_name: t.project_name,
                        task_title: t.title,
                        kind: "stalled".to_string(),
                        detail,
                    });
                }
            }
        }
    }

    pub fn get_task_events(&self, task_id: &str) -> Result<Vec<TaskEvent>> {
        self.db.list_task_events(task_id, 500)
    }

    pub fn project_summary_map(&self) -> HashMap<String, i64> {
        let mut map = HashMap::new();
        if let Ok(tasks) = self.db.list_tasks(false) {
            for t in tasks {
                if t.status == "running" || t.status == "waiting_input" {
                    *map.entry(t.project_id).or_insert(0) += 1;
                }
            }
        }
        map
    }
}

pub fn expand_tilde(raw: &str) -> String {
    if raw == "~" {
        return dirs::home_dir()
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_else(|| raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    raw.to_string()
}

pub fn parse_ide_command(raw: &str) -> std::result::Result<(String, Vec<String>), String> {
    let parts: Vec<String> = raw
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let bin = parts
        .first()
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "外部 IDE 命令不能为空".to_string())?;
    if bin
        .chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\n' | '\r'))
    {
        return Err("外部 IDE 命令包含非法字符".to_string());
    }
    let extra_args = parts.into_iter().skip(1).collect();
    Ok((bin, extra_args))
}

fn extract_existing_ui_card_types(text: &str) -> HashSet<String> {
    let mut existing = HashSet::new();
    let lower = text.to_ascii_lowercase();
    let open_tag = "<ui_cards>";
    let close_tag = "</ui_cards>";
    let mut search_from = 0usize;

    while let Some(rel_start) = lower[search_from..].find(open_tag) {
        let content_start = search_from + rel_start + open_tag.len();
        let Some(rel_end) = lower[content_start..].find(close_tag) else {
            break;
        };
        let content_end = content_start + rel_end;
        let json_slice = text[content_start..content_end].trim();
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(json_slice) {
            if let Some(arr) = parsed.as_array() {
                for item in arr {
                    if let Some(t) = item.get("type").and_then(|v| v.as_str()) {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            existing.insert(trimmed.to_string());
                        }
                    }
                }
            } else if let Some(t) = parsed.get("type").and_then(|v| v.as_str()) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    existing.insert(trimmed.to_string());
                }
            }
        }
        search_from = content_end + close_tag.len();
    }
    existing
}

/// Safely merges backend-recorded structured UI cards into the master assistant's reply text
/// as `\n<ui_cards>[...]</ui_cards>`, skipping any card type that the LLM already included
/// in its own `<ui_cards>` block.
pub fn merge_turn_ui_cards(reply_text: &str, auto_cards: Vec<serde_json::Value>) -> String {
    if auto_cards.is_empty() {
        return reply_text.to_string();
    }
    let existing_types = extract_existing_ui_card_types(reply_text);
    let filtered: Vec<serde_json::Value> = auto_cards
        .into_iter()
        .filter(|card| {
            card.get("type")
                .and_then(|v| v.as_str())
                .map(|t| !t.trim().is_empty() && !existing_types.contains(t.trim()))
                .unwrap_or(false)
        })
        .collect();

    if filtered.is_empty() {
        return reply_text.to_string();
    }

    match serde_json::to_string(&filtered) {
        Ok(json_str) => format!("{}\n<ui_cards>{}</ui_cards>", reply_text.trim_end(), json_str),
        Err(_) => reply_text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_merge_turn_ui_cards_appends_when_absent() {
        let out = merge_turn_ui_cards("已打开最新 Diff。", vec![json!({ "type": "diff", "projectName": "demo" })]);
        assert_eq!(
            out,
            "已打开最新 Diff。\n<ui_cards>[{\"projectName\":\"demo\",\"type\":\"diff\"}]</ui_cards>"
        );
    }

    #[test]
    fn test_merge_turn_ui_cards_skips_duplicate_types_from_llm() {
        let reply = "当前配置如下：\n<ui_cards>[{\"type\":\"settings\"}]</ui_cards>";
        let out = merge_turn_ui_cards(
            reply,
            vec![
                json!({ "type": "settings" }),
                json!({ "type": "diff", "projectName": "demo" }),
            ],
        );
        assert!(out.starts_with(reply));
        // Only the non-duplicate `diff` card should be appended
        assert!(out.ends_with("\n<ui_cards>[{\"projectName\":\"demo\",\"type\":\"diff\"}]</ui_cards>"));
    }

    #[test]
    fn test_merge_turn_ui_cards_all_duplicated_returns_original() {
        let reply = "任务状态：\n<UI_CARDS>[{\"type\":\"tasks\",\"filter\":\"active\"}]</UI_CARDS>";
        let out = merge_turn_ui_cards(reply, vec![json!({ "type": "tasks" })]);
        assert_eq!(out, reply);
    }

    #[test]
    fn test_merge_turn_ui_cards_handles_malformed_existing_json() {
        let reply = "内容\n<ui_cards>{broken json</ui_cards>";
        let out = merge_turn_ui_cards(reply, vec![json!({ "type": "projects" })]);
        assert!(out.ends_with("\n<ui_cards>[{\"type\":\"projects\"}]</ui_cards>"));
    }

    #[test]
    fn test_merge_turn_ui_cards_empty_auto_cards() {
        let reply = "纯文本回复";
        assert_eq!(merge_turn_ui_cards(reply, vec![]), reply);
    }
}
