use crate::attachments;
use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{
    data_dir, is_builtin_workspace_id, normalize_mode, Attachment, AutonomyLevel, DeliveryPolicy,
    Project, PROJECT_KIND_USER,
};
use crate::scheduler::TaskScheduler;
use crate::services::backlog_service::BacklogService;
use crate::services::task_service::TaskService;
use crate::services::KeyedLockMap;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

pub struct ProjectService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    scheduler: Arc<TaskScheduler>,
    backlog_service: Arc<BacklogService>,
    task_service: Arc<TaskService>,
    project_git_locks: Arc<KeyedLockMap>,
}

impl ProjectService {
    pub fn new(
        db: Arc<Database>,
        host: Arc<dyn HostBridge>,
        scheduler: Arc<TaskScheduler>,
        backlog_service: Arc<BacklogService>,
        task_service: Arc<TaskService>,
        project_git_locks: Arc<KeyedLockMap>,
    ) -> Self {
        Self {
            db,
            host,
            scheduler,
            backlog_service,
            task_service,
            project_git_locks,
        }
    }

    fn emit_projects_changed(&self) {
        if let Ok(projects) = self.db.list_projects() {
            emit_serialized(self.host.as_ref(), "projects-updated", &projects);
        }
    }

    pub fn validate_authorized_path(&self, raw_path: &str) -> Result<std::path::PathBuf> {
        let expanded = expand_tilde(raw_path.trim());
        let target = std::fs::canonicalize(&expanded)
            .map_err(|_| anyhow!("目标路径不存在或无权访问: {}", raw_path))?;
        if crate::services::file_preview::is_blocked_sensitive_path(&target) {
            return Err(anyhow!("出于安全保护，不支持打开敏感凭证文件"));
        }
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
        if let Ok(ws_root) = std::fs::canonicalize(self.db.workspace_root()) {
            if target == ws_root || target.starts_with(&ws_root) {
                return Ok(target);
            }
        }
        // Also authorize known agent plan / artifact / diagnostics directories
        // so Markdown reports (e.g. ~/.claude/plans/*.md, ~/.gemini/antigravity*/brain/*)
        // can be opened directly in the user's IDE.
        if let Some(home) = dirs::home_dir() {
            let artifact_roots = [
                home.join(".claude").join("plans"),
                home.join(".gemini").join("antigravity").join("brain"),
                home.join(".gemini").join("antigravity-cli").join("brain"),
                data_dir().join("attachments"),
                data_dir().join("diagnostics"),
            ];
            for root in artifact_roots {
                if let Ok(base) = std::fs::canonicalize(&root) {
                    if target == base || target.starts_with(&base) {
                        return Ok(target);
                    }
                }
            }
        }
        Err(anyhow!("安全拦截：路径不在任何已登记项目、任务工作区或 Agent 产物目录内"))
    }

    /// Reads a local file preview after authorizing the resolved target path via `validate_authorized_path`.
    pub fn read_authorized_file_preview(
        &self,
        raw_ref: &str,
        base_dir: Option<&str>,
    ) -> Result<crate::services::file_preview::LocalFilePreview> {
        crate::services::file_preview::read_authorized_local_file_preview(
            raw_ref,
            base_dir,
            |target| self.validate_authorized_path(&target.to_string_lossy()),
        )
    }

    /// Reads a local image as a `data:<mime>;base64,...` URL after authorizing the target path
    /// via `validate_authorized_path`.
    pub fn read_authorized_image_data_url(
        &self,
        raw_ref: &str,
        base_dir: Option<&str>,
    ) -> Result<String> {
        crate::services::file_preview::read_authorized_local_image_data_url(
            raw_ref,
            base_dir,
            |target| self.validate_authorized_path(&target.to_string_lossy()),
        )
    }

    pub fn open_path_in_terminal(&self, raw_path: &str) -> Result<()> {
        let safe_path = self.validate_authorized_path(raw_path)?;
        let target_dir = if safe_path.is_file() {
            safe_path.parent().unwrap_or(&safe_path)
        } else {
            &safe_path
        };
        let terminal_cmd = self
            .db
            .load_settings()
            .map(|s| s.terminal_command)
            .unwrap_or_else(|_| crate::models::default_terminal_command_val());
        let (program, args) =
            build_terminal_open_command(&terminal_cmd, target_dir).map_err(|e| anyhow!(e))?;

        let mut cmd = std::process::Command::new(&program);
        cmd.args(&args)
            .current_dir(target_dir)
            .env("PATH", crate::worker::enriched_path_env());

        #[cfg(target_os = "macos")]
        if program == "open" {
            let output = cmd
                .output()
                .map_err(|e| anyhow!("打开终端 ({}) 失败: {}", terminal_cmd.trim(), e))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let detail = if stderr.is_empty() {
                    format!("exit {:?}", output.status.code())
                } else {
                    stderr
                };
                return Err(anyhow!(
                    "打开终端 ({}) 失败: {}",
                    if terminal_cmd.trim().is_empty() {
                        "Terminal"
                    } else {
                        terminal_cmd.trim()
                    },
                    detail
                ));
            }
            return Ok(());
        }

        cmd.spawn()
            .map_err(|e| anyhow!("打开终端 ({}) 失败: {}", terminal_cmd.trim(), e))?;
        Ok(())
    }

    pub fn open_path_in_ide(&self, raw_path: &str) -> Result<()> {
        let safe_path = self.validate_authorized_path(raw_path)?;
        let ide_cmd = self
            .db
            .load_settings()
            .map(|s| s.ide_command)
            .unwrap_or_else(|_| "code".to_string());
        let (bin, extra_args) = parse_ide_command(&ide_cmd).map_err(|e| anyhow!(e))?;
        let res = std::process::Command::new(&bin)
            .args(&extra_args)
            .arg(&safe_path)
            .env("PATH", crate::worker::enriched_path_env())
            .spawn();
        if res.is_err() {
            if safe_path.is_file() {
                std::process::Command::new("open")
                    .arg("-R")
                    .arg(&safe_path)
                    .spawn()
                    .map_err(|e| anyhow!("无法启动 IDE ({}) 且在 Finder 中显示文件失败: {}", ide_cmd, e))?;
            } else {
                std::process::Command::new("open")
                    .arg(&safe_path)
                    .spawn()
                    .map_err(|e| anyhow!("打开目录失败: {}", e))?;
            }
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
            ".Trash",
            "venv",
            ".venv",
            "__pycache__",
        ]
        .into_iter()
        .collect();

        let mut found: Vec<(i64, serde_json::Value)> = Vec::new();
        let mut queue: std::collections::VecDeque<(std::path::PathBuf, usize)> =
            std::collections::VecDeque::new();
        queue.push_back((root_path, 0));

        while let Some((dir, depth)) = queue.pop_front() {
            if found.len() >= 200 {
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
                queue.push_back((path, depth + 1));
            }
        }

        found.sort_by_key(|a| std::cmp::Reverse(a.0));
        Ok(found.into_iter().take(80).map(|(_, v)| v).collect())
    }

    pub fn save_attachment_bytes(
        &self,
        bytes: Vec<u8>,
        file_name: Option<String>,
    ) -> Result<Attachment> {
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
        if id.as_deref().map(is_builtin_workspace_id).unwrap_or(false) {
            return Err(anyhow!("内置通用工作区不可修改"));
        }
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
        let legacy_data = crate::models::legacy_data_dir();
        if canonical == app_data
            || canonical.starts_with(&app_data)
            || canonical == legacy_data
            || canonical.starts_with(&legacy_data)
        {
            return Err(anyhow!("安全限制：不能将 Baton 内部数据目录注册为项目"));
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
        let existing_project = id
            .as_deref()
            .filter(|s| !s.is_empty())
            .and_then(|pid| self.db.get_project(pid).ok().flatten());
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
            kind: PROJECT_KIND_USER.to_string(),
            // Preserve user-configured autonomy / verification settings across non-autonomy updates
            // (e.g. Master MCP `update_project`) to maintain strict control-plane isolation.
            verify_command: existing_project
                .as_ref()
                .and_then(|p| p.verify_command.clone()),
            delivery_policy: existing_project
                .as_ref()
                .map(|p| p.delivery_policy)
                .unwrap_or_default(),
            autonomy_override: existing_project
                .as_ref()
                .and_then(|p| p.autonomy_override),
            created_at: existing_project
                .as_ref()
                .map(|p| p.created_at)
                .unwrap_or_else(|| Utc::now().timestamp_millis()),
        };
        self.db.upsert_project(&proj)?;
        self.emit_projects_changed();
        Ok(proj)
    }

    /// Control-plane (User UI only) updater for project verification gate, delivery policy,
    /// and per-project autonomy level override. Never exposed to Master or Worker MCP.
    pub fn update_project_autonomy_settings(
        &self,
        project_id: &str,
        verify_command: Option<String>,
        delivery_policy: DeliveryPolicy,
        autonomy_override: Option<AutonomyLevel>,
    ) -> Result<Project> {
        if is_builtin_workspace_id(project_id) {
            return Err(anyhow!("内置通用工作区不可配置交付与自治门禁"));
        }
        let cleaned_verify = verify_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let updated = self.db.update_project_autonomy_config(
            project_id,
            cleaned_verify,
            delivery_policy,
            autonomy_override,
        )?;
        if !updated {
            return Err(anyhow!("找不到项目: {}", project_id));
        }
        let proj = self
            .db
            .get_project(project_id)?
            .ok_or_else(|| anyhow!("找不到项目: {}", project_id))?;
        self.emit_projects_changed();
        Ok(proj)
    }

    /// Proposes a sensible deterministic `verify_command` by inspecting repository files
    /// (`AGENTS.md`, `package.json`, `Cargo.toml`, `pyproject.toml`, `Makefile`).
    pub fn detect_project_verify_command(&self, repo_path: &str) -> Option<String> {
        let expanded = expand_tilde(repo_path.trim());
        detect_verify_command(Path::new(&expanded))
    }

    /// Proposes a sensible deterministic `verify_command` for a registered project by `project_id`.
    pub fn detect_verify_command_for_project(&self, project_id: &str) -> Result<Option<String>> {
        if is_builtin_workspace_id(project_id) {
            return Ok(None);
        }
        let project = self
            .db
            .get_project(project_id)?
            .ok_or_else(|| anyhow!("找不到项目: {}", project_id))?;
        Ok(self.detect_project_verify_command(&project.path))
    }

    pub fn delete_project(&self, id: &str) -> Result<()> {
        if is_builtin_workspace_id(id) {
            return Err(anyhow!("内置通用工作区不可删除"));
        }
        let proj_opt = self.db.get_project(id)?;
        let mut promoted_other_projects: Vec<String> = Vec::new();
        let mut seen_promoted: HashSet<String> = HashSet::new();

        {
            let git_lock = self.project_git_locks.get(id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            let tasks = self.db.list_tasks_for_project(id)?;

            // Protect unmerged/uncommitted feature-branch workspace changes BEFORE stopping or deleting anything.
            let mut dirty_branches: Vec<String> = Vec::new();
            for t in &tasks {
                if t.owns_feature_branch_workspace()
                    && !git::is_workspace_safe_to_clean_local(
                        &t.isolation_type,
                        &t.workdir,
                        t.branch_name.as_deref(),
                        t.base_branch.as_deref(),
                        t.merged_pr_head_sha.as_deref(),
                    )
                {
                    let label = t
                        .branch_name
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&t.title)
                        .to_string();
                    if !dirty_branches.contains(&label) {
                        dirty_branches.push(label);
                    }
                }
            }
            if !dirty_branches.is_empty() {
                return Err(anyhow!(
                    "该项目仍有未合并或未提交的代码改动（{}），请先合并或显式清理对应工作空间后再删除项目。",
                    dirty_branches.join("、")
                ));
            }

            for t in &tasks {
                self.task_service.cleanup_task_runtime_for_removal(&t.id);

                let cancel_res = self.scheduler.cancel(&t.id);
                for promoted in cancel_res.promoted {
                    if promoted.project_id != id && seen_promoted.insert(promoted.task_id.clone()) {
                        promoted_other_projects.push(promoted.task_id);
                    }
                }

                if t.owns_feature_branch_workspace() {
                    if let Some(ref proj) = proj_opt {
                        if t.is_main_branch_workspace() {
                            let _ = git::cleanup_main_branch_workspace(
                                &proj.path,
                                t.branch_name.as_deref(),
                                t.base_branch.as_deref(),
                                true,
                            );
                        } else {
                            let _ = git::cleanup_worktree(
                                &proj.path,
                                &t.workdir,
                                t.branch_name.as_deref(),
                                true,
                            );
                        }
                    }
                }
            }

            self.db.delete_project(id)?;

            if let Some(ref proj) = proj_opt {
                let deleted_key = git::normalize_workdir_key(&proj.path);
                let still_referenced = self
                    .db
                    .list_projects()
                    .unwrap_or_default()
                    .into_iter()
                    .any(|other| {
                        !other.is_builtin_workspace()
                            && git::normalize_workdir_key(&other.path) == deleted_key
                    });
                if !still_referenced && !proj.path.trim().is_empty() {
                    if let Err(e) = git::cleanup_project_build_cache(
                        self.db.caches_root(),
                        Path::new(&proj.path),
                    ) {
                        crate::logging::warn(
                            "worktree-cache",
                            &format!("删除项目 {} 的共享编译缓存失败: {}", proj.name, e),
                        );
                    }
                }
            }
        }

        for task_id in promoted_other_projects {
            self.task_service.launch_promoted_task(&task_id);
        }

        self.emit_projects_changed();
        self.task_service.emit_tasks_changed();
        self.backlog_service.emit_backlog_changed();
        Ok(())
    }

    pub fn project_summary_map(&self) -> HashMap<String, i64> {
        let mut map = HashMap::new();
        if let Ok(tasks) = self.db.list_tasks(false) {
            for t in tasks {
                if t.is_live() {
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

fn extract_agents_md_verify_command(repo_path: &Path) -> Option<String> {
    let agents_path = repo_path.join("AGENTS.md");
    let content = std::fs::read_to_string(&agents_path).ok()?;

    let mut in_verify_section = false;
    let mut in_code_fence = false;
    let mut commands: Vec<String> = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.starts_with('#') && !in_code_fence {
            if !commands.is_empty() {
                break;
            }
            let lower = line.to_ascii_lowercase();
            in_verify_section = lower.contains("verification gate")
                || lower.contains("verification")
                || lower.contains("verify")
                || line.contains("验证门禁")
                || line.contains("提交前");
            continue;
        }
        if !in_verify_section {
            continue;
        }
        if line.starts_with("```") {
            if in_code_fence {
                if !commands.is_empty() {
                    break;
                }
                in_code_fence = false;
            } else {
                let lang = line.trim_start_matches('`').trim().to_ascii_lowercase();
                if lang.is_empty() || matches!(lang.as_str(), "bash" | "sh" | "zsh" | "shell") {
                    in_code_fence = true;
                }
            }
            continue;
        }
        if in_code_fence {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cleaned = line.strip_prefix("$ ").unwrap_or(line).trim();
            if !cleaned.is_empty() {
                commands.push(cleaned.to_string());
            }
        }
    }

    if commands.is_empty() {
        None
    } else {
        Some(commands.join(" && "))
    }
}

fn detect_node_verify_command(repo_path: &Path) -> Option<String> {
    let pkg_path = repo_path.join("package.json");
    let raw = std::fs::read_to_string(&pkg_path).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let scripts = parsed.get("scripts").and_then(|v| v.as_object());

    let pm = if repo_path.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if repo_path.join("yarn.lock").exists() {
        "yarn"
    } else if repo_path.join("bun.lockb").exists() || repo_path.join("bun.lock").exists() {
        "bun"
    } else {
        "npm"
    };

    let mut parts: Vec<String> = Vec::new();
    let has_script = |name: &str| -> Option<&str> {
        scripts
            .and_then(|m| m.get(name))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };

    if has_script("typecheck").is_some() {
        parts.push(format!("{} run typecheck", pm));
    } else if repo_path.join("tsconfig.json").exists() {
        match pm {
            "pnpm" => parts.push("pnpm exec tsc --noEmit".to_string()),
            "yarn" => parts.push("yarn tsc --noEmit".to_string()),
            "bun" => parts.push("bunx tsc --noEmit".to_string()),
            _ => parts.push("npx tsc --noEmit".to_string()),
        }
    }

    if let Some(test_script) = has_script("test") {
        let lower = test_script.to_ascii_lowercase();
        if !lower.contains("no test specified") {
            match pm {
                "npm" => parts.push("npm test".to_string()),
                "pnpm" => parts.push("pnpm test".to_string()),
                "yarn" => parts.push("yarn test".to_string()),
                "bun" => parts.push("bun test".to_string()),
                _ => parts.push(format!("{} test", pm)),
            }
        }
    }

    if parts.is_empty() && has_script("lint").is_some() {
        parts.push(format!("{} run lint", pm));
    }
    if parts.is_empty() && has_script("build").is_some() {
        parts.push(format!("{} run build", pm));
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" && "))
    }
}

fn detect_rust_verify_command(repo_path: &Path) -> Option<String> {
    let cargo_toml = repo_path.join("Cargo.toml");
    let raw = std::fs::read_to_string(&cargo_toml).ok()?;
    if raw.contains("[workspace]") {
        Some("cargo test --workspace".to_string())
    } else {
        Some("cargo test".to_string())
    }
}

fn detect_python_verify_command(repo_path: &Path) -> Option<String> {
    let pyproject = repo_path.join("pyproject.toml");
    if !pyproject.is_file() {
        return None;
    }
    if repo_path.join("uv.lock").exists() {
        Some("uv run pytest".to_string())
    } else if repo_path.join("poetry.lock").exists() {
        Some("poetry run pytest".to_string())
    } else {
        Some("pytest".to_string())
    }
}

fn detect_makefile_verify_command(repo_path: &Path) -> Option<String> {
    let makefile = repo_path.join("Makefile");
    let raw = std::fs::read_to_string(&makefile).ok()?;
    let mut targets: HashSet<String> = HashSet::new();
    for line in raw.lines() {
        if line.starts_with('\t') || line.starts_with(' ') || line.starts_with('#') {
            continue;
        }
        if let Some((lhs, _)) = line.split_once(':') {
            let target = lhs.trim();
            if !target.is_empty()
                && !target.starts_with('.')
                && target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                targets.insert(target.to_string());
            }
        }
    }
    for preferred in ["verify", "check", "test"] {
        if targets.contains(preferred) {
            return Some(format!("make {}", preferred));
        }
    }
    None
}

/// Inspects `AGENTS.md`, `package.json`, `Cargo.toml`, `pyproject.toml`, and `Makefile`
/// inside `repo_path` to propose a sensible default deterministic verification command.
pub fn detect_verify_command(repo_path: &Path) -> Option<String> {
    if !repo_path.is_dir() {
        return None;
    }
    if let Some(from_agents) = extract_agents_md_verify_command(repo_path) {
        return Some(from_agents);
    }

    let mut combined: Vec<String> = Vec::new();
    if let Some(node_cmd) = detect_node_verify_command(repo_path) {
        combined.push(node_cmd);
    }
    if let Some(rust_cmd) = detect_rust_verify_command(repo_path) {
        combined.push(rust_cmd);
    }
    if !combined.is_empty() {
        return Some(combined.join(" && "));
    }

    if let Some(py_cmd) = detect_python_verify_command(repo_path) {
        return Some(py_cmd);
    }
    if let Some(make_cmd) = detect_makefile_verify_command(repo_path) {
        return Some(make_cmd);
    }
    None
}

pub fn parse_ide_command(raw: &str) -> std::result::Result<(String, Vec<String>), String> {
    let parts: Vec<String> = raw.split_whitespace().map(|s| s.to_string()).collect();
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

fn contains_dangerous_shell_chars(raw: &str) -> bool {
    raw.chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\n' | '\r'))
}

fn split_command_tokens(raw: &str) -> std::result::Result<Vec<String>, String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in raw.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            },
        }
    }

    if quote.is_some() {
        return Err("外置终端命令存在未闭合的引号".to_string());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

#[cfg(target_os = "macos")]
fn is_installed_macos_app(name: &str) -> bool {
    let trimmed = name.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return false;
    }
    let bundle = if trimmed.to_ascii_lowercase().ends_with(".app") {
        trimmed.to_string()
    } else {
        format!("{}.app", trimmed)
    };
    let mut roots = vec![
        std::path::PathBuf::from("/Applications"),
        std::path::PathBuf::from("/System/Applications"),
        std::path::PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }
    roots.into_iter().any(|root| root.join(&bundle).exists())
}

/// Resolves the configured `terminal_command` into an executable program + argument vector
/// that opens `target_dir` in the user's chosen external terminal.
///
/// Supports:
/// - Empty / `"Terminal"` (default macOS Terminal.app behavior)
/// - Common terminal presets: `Terminal`, `iTerm` / `iTerm2`, `Warp`, `Ghostty`, `Alacritty`, `Kitty`, `WezTerm`
/// - macOS `.app` bundle names or paths (e.g. `Hyper.app`, `/Applications/Tabby.app`)
/// - Custom CLI commands with optional `{dir}` / `{path}` placeholder (e.g. `wezterm start --cwd {dir}`)
pub fn build_terminal_open_command(
    raw: &str,
    target_dir: &Path,
) -> std::result::Result<(String, Vec<String>), String> {
    if contains_dangerous_shell_chars(raw) {
        return Err("外置终端命令包含非法字符".to_string());
    }

    let trimmed = raw.trim();
    let effective = if trimmed.is_empty() {
        "Terminal"
    } else {
        trimmed
    };
    let dir_str = target_dir.to_string_lossy().to_string();

    #[cfg(target_os = "macos")]
    {
        let unquoted = effective.trim_matches('"').trim_matches('\'').trim();
        let preset_key = unquoted.to_ascii_lowercase();
        let stripped = preset_key.strip_suffix(".app").unwrap_or(&preset_key);

        match stripped {
            "terminal" => {
                return Ok((
                    "open".to_string(),
                    vec!["-a".to_string(), "Terminal".to_string(), dir_str],
                ));
            }
            "iterm" | "iterm2" => {
                return Ok((
                    "open".to_string(),
                    vec!["-a".to_string(), "iTerm".to_string(), dir_str],
                ));
            }
            "warp" => {
                return Ok((
                    "open".to_string(),
                    vec!["-a".to_string(), "Warp".to_string(), dir_str],
                ));
            }
            "ghostty" => {
                return Ok((
                    "open".to_string(),
                    vec![
                        "-na".to_string(),
                        "Ghostty".to_string(),
                        "--args".to_string(),
                        format!("--working-directory={}", dir_str),
                    ],
                ));
            }
            "alacritty" => {
                return Ok((
                    "open".to_string(),
                    vec![
                        "-na".to_string(),
                        "Alacritty".to_string(),
                        "--args".to_string(),
                        "--working-directory".to_string(),
                        dir_str,
                    ],
                ));
            }
            "kitty" => {
                return Ok((
                    "open".to_string(),
                    vec![
                        "-na".to_string(),
                        "kitty".to_string(),
                        "--args".to_string(),
                        "--directory".to_string(),
                        dir_str,
                    ],
                ));
            }
            "wezterm" => {
                return Ok((
                    "open".to_string(),
                    vec!["-a".to_string(), "WezTerm".to_string(), dir_str],
                ));
            }
            _ => {}
        }

        if unquoted.to_ascii_lowercase().ends_with(".app") {
            let expanded = expand_tilde(unquoted);
            return Ok((
                "open".to_string(),
                vec!["-a".to_string(), expanded, dir_str],
            ));
        }

        if is_installed_macos_app(unquoted) {
            return Ok((
                "open".to_string(),
                vec!["-a".to_string(), unquoted.to_string(), dir_str],
            ));
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        if effective.eq_ignore_ascii_case("terminal") {
            #[cfg(target_os = "windows")]
            return Ok((
                "cmd".to_string(),
                vec![
                    "/C".to_string(),
                    "start".to_string(),
                    "cmd".to_string(),
                    "/K".to_string(),
                    "cd".to_string(),
                    "/D".to_string(),
                    dir_str,
                ],
            ));
            #[cfg(all(unix, not(target_os = "macos")))]
            return Ok((
                "x-terminal-emulator".to_string(),
                vec!["--working-directory".to_string(), dir_str],
            ));
        }
    }

    let tokens = split_command_tokens(effective)?;
    let bin = tokens
        .first()
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "外置终端命令不能为空".to_string())?;
    let mut args: Vec<String> = Vec::with_capacity(tokens.len());
    let mut replaced_placeholder = false;
    for tok in tokens.into_iter().skip(1) {
        if tok.contains("{dir}") || tok.contains("{path}") {
            replaced_placeholder = true;
            args.push(tok.replace("{dir}", &dir_str).replace("{path}", &dir_str));
        } else {
            args.push(tok);
        }
    }
    if !replaced_placeholder {
        args.push(dir_str);
    }
    Ok((bin, args))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_build_terminal_open_command_presets_and_custom() {
        let dir = PathBuf::from("/tmp/my-repo");

        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                build_terminal_open_command("", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "Terminal".to_string(), "/tmp/my-repo".to_string()]
                )
            );
            assert_eq!(
                build_terminal_open_command("Terminal", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "Terminal".to_string(), "/tmp/my-repo".to_string()]
                )
            );
            assert_eq!(
                build_terminal_open_command("iTerm2", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "iTerm".to_string(), "/tmp/my-repo".to_string()]
                )
            );
            assert_eq!(
                build_terminal_open_command("iterm", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "iTerm".to_string(), "/tmp/my-repo".to_string()]
                )
            );
            assert_eq!(
                build_terminal_open_command("Warp", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "Warp".to_string(), "/tmp/my-repo".to_string()]
                )
            );
            assert_eq!(
                build_terminal_open_command("Ghostty", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec![
                        "-na".to_string(),
                        "Ghostty".to_string(),
                        "--args".to_string(),
                        "--working-directory=/tmp/my-repo".to_string(),
                    ]
                )
            );
            assert_eq!(
                build_terminal_open_command("Alacritty", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec![
                        "-na".to_string(),
                        "Alacritty".to_string(),
                        "--args".to_string(),
                        "--working-directory".to_string(),
                        "/tmp/my-repo".to_string(),
                    ]
                )
            );
            assert_eq!(
                build_terminal_open_command("Kitty", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec![
                        "-na".to_string(),
                        "kitty".to_string(),
                        "--args".to_string(),
                        "--directory".to_string(),
                        "/tmp/my-repo".to_string(),
                    ]
                )
            );
            assert_eq!(
                build_terminal_open_command("/Applications/Tabby.app", &dir).unwrap(),
                (
                    "open".to_string(),
                    vec![
                        "-a".to_string(),
                        "/Applications/Tabby.app".to_string(),
                        "/tmp/my-repo".to_string(),
                    ]
                )
            );
        }

        // Custom command with {dir} placeholder
        assert_eq!(
            build_terminal_open_command("wezterm start --cwd {dir}", &dir).unwrap(),
            (
                "wezterm".to_string(),
                vec![
                    "start".to_string(),
                    "--cwd".to_string(),
                    "/tmp/my-repo".to_string(),
                ]
            )
        );

        // Custom command without placeholder appends target dir
        assert_eq!(
            build_terminal_open_command("open -a \"My Term\"", &dir).unwrap(),
            (
                "open".to_string(),
                vec![
                    "-a".to_string(),
                    "My Term".to_string(),
                    "/tmp/my-repo".to_string(),
                ]
            )
        );
    }

    #[test]
    fn test_build_terminal_open_command_blocks_shell_injection_and_bad_quotes() {
        let dir = PathBuf::from("/tmp/my-repo");
        for bad in [
            "Terminal; rm -rf /",
            "iTerm && whoami",
            "Warp | cat",
            "$(whoami)",
            "`id`",
            "Ghostty > /tmp/out",
            "Kitty\nwhoami",
            "open -a \"Unclosed",
        ] {
            assert!(
                build_terminal_open_command(bad, &dir).is_err(),
                "expected {:?} to be rejected",
                bad
            );
        }
    }

    #[test]
    fn test_detect_verify_command_across_repo_ecosystems() {
        let root = std::env::temp_dir().join(format!(
            "agent-teams-detect-verify-{}",
            Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();

        // 1. Empty directory -> None
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(detect_verify_command(&empty), None);

        // 2. AGENTS.md verification gate takes highest priority
        let agents_repo = root.join("agents-repo");
        std::fs::create_dir_all(&agents_repo).unwrap();
        std::fs::write(
            agents_repo.join("AGENTS.md"),
            "# Rules\n\n## Verification Gate\n```bash\npnpm exec tsc --noEmit\npnpm test\ncargo test --workspace\n```\n",
        )
        .unwrap();
        std::fs::write(agents_repo.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        assert_eq!(
            detect_verify_command(&agents_repo).as_deref(),
            Some("pnpm exec tsc --noEmit && pnpm test && cargo test --workspace")
        );

        // 3. pnpm + package.json (typecheck + test)
        let pnpm_repo = root.join("pnpm-repo");
        std::fs::create_dir_all(&pnpm_repo).unwrap();
        std::fs::write(pnpm_repo.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            pnpm_repo.join("package.json"),
            r#"{"scripts":{"typecheck":"tsc --noEmit","test":"vitest run"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect_verify_command(&pnpm_repo).as_deref(),
            Some("pnpm run typecheck && pnpm test")
        );

        // 4. npm + tsconfig + Cargo workspace hybrid
        let hybrid = root.join("hybrid");
        std::fs::create_dir_all(&hybrid).unwrap();
        std::fs::write(hybrid.join("tsconfig.json"), "{}").unwrap();
        std::fs::write(
            hybrid.join("package.json"),
            r#"{"scripts":{"test":"jest"}}"#,
        )
        .unwrap();
        std::fs::write(hybrid.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        assert_eq!(
            detect_verify_command(&hybrid).as_deref(),
            Some("npx tsc --noEmit && npm test && cargo test --workspace")
        );

        // 5. Pure single-crate Rust repo
        let rust_repo = root.join("rust-crate");
        std::fs::create_dir_all(&rust_repo).unwrap();
        std::fs::write(rust_repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        assert_eq!(detect_verify_command(&rust_repo).as_deref(), Some("cargo test"));

        // 6. Python repos (plain, uv, poetry)
        let py_uv = root.join("py-uv");
        std::fs::create_dir_all(&py_uv).unwrap();
        std::fs::write(py_uv.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        std::fs::write(py_uv.join("uv.lock"), "").unwrap();
        assert_eq!(detect_verify_command(&py_uv).as_deref(), Some("uv run pytest"));

        let py_plain = root.join("py-plain");
        std::fs::create_dir_all(&py_plain).unwrap();
        std::fs::write(py_plain.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        assert_eq!(detect_verify_command(&py_plain).as_deref(), Some("pytest"));

        // 7. Makefile prioritizes verify > check > test
        let mk_repo = root.join("makefile-repo");
        std::fs::create_dir_all(&mk_repo).unwrap();
        std::fs::write(
            mk_repo.join("Makefile"),
            ".PHONY: test check\ntest:\n\techo test\ncheck:\n\techo check\n",
        )
        .unwrap();
        assert_eq!(detect_verify_command(&mk_repo).as_deref(), Some("make check"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn test_register_project_preserves_autonomy_config_and_control_plane_updater_works() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::orchestrator::Orchestrator;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let root = std::env::temp_dir().join(format!(
            "agent-teams-proj-autonomy-{}",
            Uuid::new_v4()
        ));
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let created = orch
            .register_project(
                None,
                "demo".to_string(),
                repo_dir.to_string_lossy().to_string(),
                "initial".to_string(),
                "auto".to_string(),
                None,
                String::new(),
            )
            .unwrap();
        assert_eq!(created.verify_command, None);
        assert_eq!(created.delivery_policy, DeliveryPolicy::KeepWorktreeForReview);
        assert_eq!(created.autonomy_override, None);

        // User UI updates autonomy config
        let updated = orch
            .update_project_autonomy_settings(
                &created.id,
                Some("cargo test".to_string()),
                DeliveryPolicy::CreateReadyPr,
                Some(AutonomyLevel::HandsFree),
            )
            .unwrap();
        assert_eq!(updated.verify_command.as_deref(), Some("cargo test"));
        assert_eq!(updated.delivery_policy, DeliveryPolicy::CreateReadyPr);
        assert_eq!(updated.autonomy_override, Some(AutonomyLevel::HandsFree));

        // Non-autonomy project update (like Master MCP `update_project`) MUST NOT clobber autonomy fields
        let renamed = orch
            .register_project(
                Some(created.id.clone()),
                "demo-renamed".to_string(),
                repo_dir.to_string_lossy().to_string(),
                "new desc".to_string(),
                "auto".to_string(),
                None,
                String::new(),
            )
            .unwrap();
        assert_eq!(renamed.name, "demo-renamed");
        assert_eq!(renamed.verify_command.as_deref(), Some("cargo test"));
        assert_eq!(renamed.delivery_policy, DeliveryPolicy::CreateReadyPr);
        assert_eq!(renamed.autonomy_override, Some(AutonomyLevel::HandsFree));

        // Verify project-ID-based verify command auto-detection
        std::fs::write(
            repo_dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        assert_eq!(
            orch.detect_verify_command_for_project(&created.id)
                .unwrap()
                .as_deref(),
            Some("cargo test")
        );
        assert_eq!(
            orch.detect_verify_command_for_project(crate::models::BUILTIN_WORKSPACE_PROJECT_ID)
                .unwrap(),
            None
        );
        assert!(orch
            .detect_verify_command_for_project("non-existent-project-id")
            .is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
