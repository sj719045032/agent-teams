use crate::attachments;
use crate::git;
use crate::models::{
    data_dir, is_builtin_workspace_id, normalize_mode, Attachment, Project, PROJECT_KIND_USER,
};
use crate::orchestrator::Orchestrator;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

impl Orchestrator {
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

        found.sort_by(|a, b| b.0.cmp(&a.0));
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
            created_at: Utc::now().timestamp_millis(),
        };
        self.db.upsert_project(&proj)?;
        self.emit_projects_changed();
        Ok(proj)
    }

    pub fn delete_project(&self, id: &str) -> Result<()> {
        if is_builtin_workspace_id(id) {
            return Err(anyhow!("内置通用工作区不可删除"));
        }
        let proj_opt = self.db.get_project(id)?;
        let mut promoted_other_projects: Vec<String> = Vec::new();
        let mut seen_promoted: HashSet<String> = HashSet::new();

        {
            let git_lock = self.project_git_lock(id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            let tasks = self.db.list_tasks_for_project(id)?;

            // Protect unmerged/uncommitted worktree changes BEFORE stopping or deleting anything.
            let mut dirty_branches: Vec<String> = Vec::new();
            for t in &tasks {
                if t.isolation_type == "worktree"
                    && git::worktree_has_unmerged_changes(&t.workdir, t.base_branch.as_deref())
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
                    "该项目仍有未合并或未提交的 Worktree 代码改动（{}），请先合并或显式清理对应任务 Worktree 后再删除项目。",
                    dirty_branches.join("、")
                ));
            }

            for t in &tasks {
                self.cancel_task_approvals(&t.id);
                self.detach_and_stop_task_worker(&t.id);
                self.queued_launches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&t.id);
                self.task_started_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&t.id);
                self.stalled_notified
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&t.id);

                let cancel_res = self.scheduler.cancel(&t.id);
                for promoted in cancel_res.promoted {
                    if promoted.project_id != id && seen_promoted.insert(promoted.task_id.clone()) {
                        promoted_other_projects.push(promoted.task_id);
                    }
                }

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
        }

        for task_id in promoted_other_projects {
            self.launch_promoted_task(&task_id);
        }

        self.emit_projects_changed();
        self.emit_tasks_changed();
        Ok(())
    }

    pub fn project_summary_map(&self) -> HashMap<String, i64> {
        let mut map = HashMap::new();
        if let Ok(tasks) = self.db.list_tasks(false) {
            for t in tasks {
                if t.status == "running" || t.status == "queued" || t.status == "waiting_input" {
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
