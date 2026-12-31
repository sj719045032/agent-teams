//! Workspace write lock & cross-directory write protection (`AGENTS.md §1.5`).
//!
//! Single source of truth enforcing two non-negotiable workspace safety boundaries across
//! all three CLI engines (`agy`, `claude`, `codex`) and all permission modes (`auto` / `turbo`):
//! 1. **Main-repository write lock (`ReadOnlyLocked`)**: `direct`-mode tasks on Git repositories
//!    (and `shared` members pointing at a main repo, or `worktree_cleaned` tasks) are strictly
//!    read-only locked so they can NEVER mutate the main repository in-place.
//! 2. **Cross-directory write protection (`ScopedToWorkdir`)**: unbound General-workspace tasks
//!    and isolated Git worktree tasks may only mutate paths strictly inside their assigned
//!    `allowed_write_root`; any file edit or mutating shell command targeting a registered main
//!    repository (`protected_repo_roots`) or any directory outside `allowed_write_root`
//!    (including via `..`, symlinks, `cd <dir> && ...`, `git -C <dir>`, or shell redirection)
//!    is unconditionally blocked even in `Turbo` mode.

use crate::git;
use crate::guardrails::{
    basename_lower, expand_shell_wrappers, find_git_subcommand, normalize_lexical,
    split_command_segments, strip_command_prefixes, tokenize_shell,
};
use crate::models::{
    is_builtin_workspace_id, Project, Task, ISOLATION_DIRECT, ISOLATION_MAIN_BRANCH,
    ISOLATION_WORKTREE, ISOLATION_WORKTREE_CLEANED,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Enforcement mode for workspace write locking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceWriteMode {
    /// Writes are confined strictly to `allowed_write_root`. Cross-directory writes into
    /// `protected_repo_roots` or outside `allowed_write_root` are unconditionally blocked.
    ScopedToWorkdir,
    /// Strictly read-only workspace lock: all file writes and mutating shell commands are blocked.
    ReadOnlyLocked { reason: String },
}

/// Structured violation returned when a tool call or shell command breaches the write lock
/// or cross-directory protection boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteLockViolation {
    pub rule_id: &'static str,
    pub reason: String,
    pub target: Option<String>,
}

/// Authoritative per-run workspace write boundary carried by `InteractiveWorkerRequest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceWritePolicy {
    pub mode: WorkspaceWriteMode,
    /// Primary task working directory (canonicalized when present, otherwise lexically normalized).
    pub allowed_write_root: PathBuf,
    /// Registered user project main repository roots protected from cross-directory mutation.
    pub protected_repo_roots: Vec<PathBuf>,
    /// True when the task belongs to the built-in General workspace (`__workspace__`).
    pub is_unbound_workspace: bool,
    /// True when CLI launch must disable bypass / danger-full-access flags so write locks
    /// and cross-directory sandboxing cannot be skipped in `Turbo` mode.
    pub enforce_cli_sandbox: bool,
}

impl WorkspaceWritePolicy {
    /// Derives the authoritative [`WorkspaceWritePolicy`] for a worker task from its
    /// isolation mode, bound project, and all registered user repositories.
    pub fn for_task(
        task: &Task,
        project: Option<&Project>,
        registered_user_projects: &[Project],
    ) -> Self {
        let workdir_norm = resolve_path_best_effort(Path::new(&task.workdir));
        let all_user_repo_roots: Vec<PathBuf> = registered_user_projects
            .iter()
            .filter(|p| !p.is_builtin_workspace() && !p.path.trim().is_empty())
            .map(|p| resolve_path_best_effort(Path::new(p.path.trim())))
            .collect();

        let is_unbound = is_builtin_workspace_id(&task.project_id)
            || project.is_some_and(Project::is_builtin_workspace);

        // 0. Explicit read-only role (`access_mode == WorkspaceAccessMode::ReadOnly`):
        //    unconditionally enforce ReadOnlyLocked + CLI sandbox across ALL modes (including Turbo)
        //    so cross-repo and shared-worktree reviewers can never mutate any mounted directory.
        if task.access_mode.is_read_only() {
            return Self {
                mode: WorkspaceWriteMode::ReadOnlyLocked {
                    reason: "该成员被配置为只读角色（read_only），已强制锁定写权限，禁止修改任何仓库或工作区文件"
                        .to_string(),
                },
                allowed_write_root: workdir_norm,
                protected_repo_roots: all_user_repo_roots,
                is_unbound_workspace: false,
                enforce_cli_sandbox: true,
            };
        }

        // 1. Unbound / General workspace task: may only write inside its dedicated workspace
        //    subfolder; ALL registered user repositories & outside paths are write-protected
        //    and CLI sandbox/approval callbacks MUST stay active even in Turbo mode.
        if is_unbound {
            return Self {
                mode: WorkspaceWriteMode::ScopedToWorkdir,
                allowed_write_root: workdir_norm,
                protected_repo_roots: all_user_repo_roots,
                is_unbound_workspace: true,
                enforce_cli_sandbox: true,
            };
        }

        // 2. Cleaned worktree task: Fail-Closed read-only lock so it never falls back to mutating main repo.
        if task.isolation_type == ISOLATION_WORKTREE_CLEANED {
            return Self {
                mode: WorkspaceWriteMode::ReadOnlyLocked {
                    reason: "该任务的隔离 Worktree 已清理，工作区处于只读锁定状态，禁止直接修改主仓库"
                        .to_string(),
                },
                allowed_write_root: workdir_norm,
                protected_repo_roots: all_user_repo_roots,
                is_unbound_workspace: false,
                enforce_cli_sandbox: true,
            };
        }

        // 3. Detect whether this task is pointing directly at a Git main repository WITHOUT an
        //    allocated feature branch (legacy `direct` mode on a Git repo, OR `shared` pointing at
        //    a Git main repo root without a dedicated feature branch).
        //    Writable `worktree` and `main_branch` tasks (and `read_write` `shared` peers on a
        //    dedicated feature branch) are `ScopedToWorkdir` rather than `ReadOnlyLocked`.
        let has_dedicated_feature_branch = task
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|br| task.base_branch.as_deref().map(str::trim) != Some(br));
        let points_to_main_git_repo = if matches!(
            task.isolation_type.as_str(),
            ISOLATION_WORKTREE | ISOLATION_MAIN_BRANCH
        ) {
            false
        } else if task.isolation_type == ISOLATION_DIRECT {
            let probe_path = project
                .map(|p| p.path.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(task.workdir.trim());
            is_git_repo_fast(probe_path)
        } else if has_dedicated_feature_branch {
            false
        } else {
            let bound_matches_main = project
                .map(|p| p.path.trim())
                .filter(|s| !s.is_empty())
                .is_some_and(|pp| {
                    resolve_path_best_effort(Path::new(pp)) == workdir_norm
                        && is_git_repo_fast(pp)
                });
            let any_registered_matches_main = !bound_matches_main
                && registered_user_projects.iter().any(|p| {
                    !p.is_builtin_workspace()
                        && !p.path.trim().is_empty()
                        && resolve_path_best_effort(Path::new(p.path.trim())) == workdir_norm
                        && is_git_repo_fast(p.path.trim())
                });
            bound_matches_main || any_registered_matches_main
        };

        if points_to_main_git_repo {
            return Self {
                mode: WorkspaceWriteMode::ReadOnlyLocked {
                    reason: "direct 模式任务已启用主仓库写锁定（仅允许只读分析，禁止直接修改主仓库；如需改动代码请使用 worktree 隔离模式）"
                        .to_string(),
                },
                allowed_write_root: workdir_norm,
                protected_repo_roots: all_user_repo_roots,
                is_unbound_workspace: false,
                enforce_cli_sandbox: true,
            };
        }

        // 4. Isolated Git worktree (or shared worktree) OR non-Git folder project:
        //    writes are strictly confined to `allowed_write_root`, while every other registered
        //    repository (including the bound project's main repo for worktree tasks) is protected.
        let protected: Vec<PathBuf> = all_user_repo_roots
            .into_iter()
            .filter(|root| *root != workdir_norm)
            .collect();

        Self {
            mode: WorkspaceWriteMode::ScopedToWorkdir,
            allowed_write_root: workdir_norm,
            protected_repo_roots: protected,
            is_unbound_workspace: false,
            enforce_cli_sandbox: false,
        }
    }

    /// Convenience constructor for scoped workdir enforcement (primarily tests & isolated runs).
    pub fn scoped_to_workdir(
        workdir: impl AsRef<Path>,
        protected_repo_roots: Vec<PathBuf>,
    ) -> Self {
        let root = resolve_path_best_effort(workdir.as_ref());
        let protected = protected_repo_roots
            .into_iter()
            .map(|p| resolve_path_best_effort(&p))
            .filter(|p| *p != root)
            .collect();
        Self {
            mode: WorkspaceWriteMode::ScopedToWorkdir,
            allowed_write_root: root,
            protected_repo_roots: protected,
            is_unbound_workspace: false,
            enforce_cli_sandbox: false,
        }
    }

    /// Convenience constructor for an unbound General-workspace policy.
    pub fn unbound_workspace(
        workdir: impl AsRef<Path>,
        protected_repo_roots: Vec<PathBuf>,
    ) -> Self {
        let mut policy = Self::scoped_to_workdir(workdir, protected_repo_roots);
        policy.is_unbound_workspace = true;
        policy.enforce_cli_sandbox = true;
        policy
    }

    /// Convenience constructor for a strict read-only locked policy (e.g. `direct` Git repo).
    pub fn read_only_locked(
        workdir: impl AsRef<Path>,
        protected_repo_roots: Vec<PathBuf>,
        reason: impl Into<String>,
    ) -> Self {
        let root = resolve_path_best_effort(workdir.as_ref());
        let protected = protected_repo_roots
            .into_iter()
            .map(|p| resolve_path_best_effort(&p))
            .collect();
        Self {
            mode: WorkspaceWriteMode::ReadOnlyLocked {
                reason: reason.into(),
            },
            allowed_write_root: root,
            protected_repo_roots: protected,
            is_unbound_workspace: false,
            enforce_cli_sandbox: true,
        }
    }

    pub fn is_read_only_locked(&self) -> bool {
        matches!(self.mode, WorkspaceWriteMode::ReadOnlyLocked { .. })
    }

    /// Explicitly marks an additional mounted directory (such as read-only upstream task
    /// artifacts under `task-outputs/`) as write-protected so workers can read it via
    /// `--add-dir` while any file-write or shell redirection targeting it is unconditionally
    /// rejected (even when running under `/tmp` or `Turbo` mode).
    pub fn protect_read_only_dir(&mut self, dir: impl AsRef<Path>) {
        let resolved = resolve_path_best_effort(dir.as_ref());
        if !resolved.as_os_str().is_empty()
            && resolved != self.allowed_write_root
            && !self.protected_repo_roots.contains(&resolved)
        {
            self.protected_repo_roots.push(resolved);
        }
    }

    /// Updates `allowed_write_root` after async Git worktree materialization finalizes the
    /// directory on disk (ensuring canonicalized path matching).
    ///
    /// Fail-Closed guard: if `new_workdir` resolves to a protected Git main repository root
    /// (e.g. a shared workdir whose owner unexpectedly landed in a main repo), upgrades the
    /// policy to `ReadOnlyLocked` + `enforce_cli_sandbox = true` and preserves protection.
    pub fn update_workdir(&mut self, new_workdir: impl AsRef<Path>) {
        let next = resolve_path_best_effort(new_workdir.as_ref());
        self.allowed_write_root = next.clone();
        if self.is_read_only_locked() || self.is_unbound_workspace {
            return;
        }
        let hits_protected_git_main = self
            .protected_repo_roots
            .iter()
            .any(|p| *p == next && is_git_repo_fast(&p.to_string_lossy()));
        if hits_protected_git_main {
            self.mode = WorkspaceWriteMode::ReadOnlyLocked {
                reason: "共享工作区解析指向受保护的 Git 主仓库目录，已按安全底线升级为只读锁定"
                    .to_string(),
            };
            self.enforce_cli_sandbox = true;
            return;
        }
        self.protected_repo_roots.retain(|p| *p != next);
    }

    /// Evaluates a `ToolTrustTier::WorkspaceWrite` invocation against the write lock and
    /// cross-directory write boundary.
    pub fn check_file_write(
        &self,
        raw_input: Option<&Value>,
        fallback_path_hint: Option<&str>,
    ) -> Result<(), WriteLockViolation> {
        let extracted = extract_write_target_paths(raw_input, fallback_path_hint);

        if let WorkspaceWriteMode::ReadOnlyLocked { ref reason } = self.mode {
            return Err(WriteLockViolation {
                rule_id: "workspace_read_only_lock",
                reason: reason.clone(),
                target: extracted.first().cloned(),
            });
        }

        if extracted.is_empty() {
            if self.is_unbound_workspace {
                return Err(WriteLockViolation {
                    rule_id: "unbound_workspace_unknown_write_target",
                    reason: format!(
                        "未绑定具体项目的通用工作区任务无法核验写入目标路径，按安全底线拒绝（仅允许写入 {}）",
                        self.allowed_write_root.display()
                    ),
                    target: None,
                });
            }
            return Ok(());
        }

        for raw_target in extracted {
            self.check_target_path_writable(
                &raw_target,
                &self.allowed_write_root,
                !self.is_unbound_workspace,
            )?;
        }
        Ok(())
    }

    /// Evaluates a `ToolTrustTier::ShellExec` command against the write lock and cross-directory
    /// write protection rules, using `allowed_write_root` as the initial working directory.
    pub fn check_shell_command(&self, command: &str) -> Result<(), WriteLockViolation> {
        self.check_shell_command_in_cwd(command, None)
    }

    /// Evaluates a `ToolTrustTier::ShellExec` command executed in an optional explicit
    /// `command_cwd` (e.g. Codex `item/commandExecution/requestApproval` `params.cwd`).
    pub fn check_shell_command_in_cwd(
        &self,
        command: &str,
        command_cwd: Option<&str>,
    ) -> Result<(), WriteLockViolation> {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        let initial_cwd = command_cwd
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|c| resolve_against_base(c, &self.allowed_write_root))
            .unwrap_or_else(|| self.allowed_write_root.clone());

        let expanded_commands = expand_shell_wrappers(trimmed);
        for cmd_str in &expanded_commands {
            let mut effective_cwd = initial_cwd.clone();

            for seg in split_command_segments(cmd_str) {
                let seg_trim = strip_subshell_enclosure(seg.trim());
                if seg_trim.is_empty() {
                    continue;
                }

                // 1. Check shell output redirections (`>`, `>>`, `>|`, `1>`, `2>`, `&>`, `>& file`, `<>`).
                let redirect_targets = extract_shell_redirection_targets(seg_trim);
                if !redirect_targets.is_empty() {
                    if let WorkspaceWriteMode::ReadOnlyLocked { ref reason } = self.mode {
                        return Err(WriteLockViolation {
                            rule_id: "workspace_read_only_lock",
                            reason: format!("{}（拦截到重定向写入: {}）", reason, redirect_targets[0]),
                            target: Some(redirect_targets[0].clone()),
                        });
                    }
                    for target in &redirect_targets {
                        self.check_target_path_writable(target, &effective_cwd, true)?;
                    }
                }

                let raw_tokens = tokenize_shell(seg_trim);
                let tokens = clean_subshell_tokens(raw_tokens);
                let stripped = strip_command_prefixes(&tokens);
                let Some(first) = stripped.first() else {
                    continue;
                };
                let exe = basename_lower(first);
                let args = &stripped[1..];

                // 2. Track `cd` / `pushd` across chained segments (`cd /other/repo && ...`).
                if matches!(exe.as_str(), "cd" | "pushd") {
                    if let Some(dir_arg) = args.iter().find(|a| !a.starts_with('-') || *a == "-") {
                        if dir_arg != "-" {
                            effective_cwd = resolve_against_base(dir_arg, &effective_cwd);
                        }
                    } else if let Some(home) = dirs::home_dir() {
                        effective_cwd = resolve_path_best_effort(&home);
                    }
                    continue;
                }

                // 3. Git commands: detect mutating git subcommands and `-C` / `--work-tree` / `--git-dir`.
                if exe == "git" {
                    self.check_git_segment(args, &effective_cwd)?;
                    continue;
                }

                // 4. Filesystem-mutating commands.
                if let Some(mutated_targets) = extract_mutating_fs_targets(&exe, args) {
                    if let WorkspaceWriteMode::ReadOnlyLocked { ref reason } = self.mode {
                        return Err(WriteLockViolation {
                            rule_id: "workspace_read_only_lock",
                            reason: format!("{}（拦截到写命令: {}）", reason, exe),
                            target: mutated_targets.first().cloned(),
                        });
                    }
                    if mutated_targets.is_empty() {
                        // Command mutates current directory (e.g. `patch < diff`, `tar -xf ...`).
                        self.check_dir_writable(&effective_cwd, true)?;
                    } else {
                        for target in mutated_targets {
                            self.check_target_path_writable(&target, &effective_cwd, true)?;
                        }
                    }
                    continue;
                }

                // 5. Inline script writers (`python -c`, `node -e`, `ruby -e`, `perl -e`, `sqlite3`).
                if is_inline_script_mutator(&exe, args, seg_trim) {
                    if let WorkspaceWriteMode::ReadOnlyLocked { ref reason } = self.mode {
                        return Err(WriteLockViolation {
                            rule_id: "workspace_read_only_lock",
                            reason: format!("{}（拦截到脚本写入操作: {}）", reason, exe),
                            target: None,
                        });
                    }
                    // In ScopedToWorkdir mode, reject if effective_cwd is outside allowed root OR
                    // if the command text directly references any protected main repository root.
                    self.check_dir_writable(&effective_cwd, true)?;
                    if let Some(hit_repo) = self.find_referenced_protected_repo(seg_trim) {
                        return Err(WriteLockViolation {
                            rule_id: "cross_directory_repo_write_blocked",
                            reason: format!(
                                "禁止通过 {} 跨目录修改受保护的主仓库 {}",
                                exe,
                                hit_repo.display()
                            ),
                            target: Some(hit_repo.to_string_lossy().to_string()),
                        });
                    }
                }
            }
        }

        Ok(())
    }

    /// Returns a concise transient runtime prompt notice injected ONLY at CLI launch time
    /// (NEVER persisted to `tasks.prompt` or `task_events` per `AGENTS.md §1.3`).
    pub fn transient_runtime_guidance(&self) -> Option<String> {
        match &self.mode {
            WorkspaceWriteMode::ReadOnlyLocked { reason } => Some(format!(
                "[工作区写锁定 · 只读保护]\n\
                 - {}\n\
                 - 当前目录 `{}` 处于只读锁定状态，仅允许执行只读检索、代码阅读与只读 Git 查询；任何文件修改或写命令都将被系统强制拦截。",
                reason,
                self.allowed_write_root.display()
            )),
            WorkspaceWriteMode::ScopedToWorkdir if self.is_unbound_workspace => Some(format!(
                "[通用工作区写边界保护]\n\
                 - 当前任务未绑定具体代码仓库，仅允许在专属工作目录 `{}` 内创建或修改文件。\n\
                 - 严禁跨目录修改任何本地已接入代码仓库或主分支文件，越界写操作将被系统强制拦截。",
                self.allowed_write_root.display()
            )),
            WorkspaceWriteMode::ScopedToWorkdir if !self.protected_repo_roots.is_empty() => {
                Some(format!(
                    "[工作区写边界保护]\n\
                     - 所有代码修改与写入必须严格限定在当前工作区 `{}` 内；严禁跨目录修改主仓库或其他项目目录。",
                    self.allowed_write_root.display()
                ))
            }
            WorkspaceWriteMode::ScopedToWorkdir => None,
        }
    }

    fn check_git_segment(&self, args: &[String], effective_cwd: &Path) -> Result<(), WriteLockViolation> {
        let Some((subcmd, rest_start)) = find_git_subcommand(args) else {
            return Ok(());
        };
        let rest = &args[rest_start..];
        if !is_mutating_git_subcommand(subcmd, rest) {
            return Ok(());
        }

        // Resolve effective repo directory honoring `-C`, `--work-tree`, and `--git-dir` flags.
        let mut target_dir = effective_cwd.to_path_buf();
        let mut explicit_git_dirs: Vec<PathBuf> = Vec::new();
        let mut i = 0usize;
        while i < rest_start && i < args.len() {
            let a = args[i].as_str();
            if a == "-C" && i + 1 < args.len() {
                target_dir = resolve_against_base(&args[i + 1], &target_dir);
                i += 2;
                continue;
            }
            if let Some(dir) = a.strip_prefix("-C") {
                if !dir.is_empty() {
                    target_dir = resolve_against_base(dir, &target_dir);
                }
                i += 1;
                continue;
            }
            if a == "--work-tree" && i + 1 < args.len() {
                target_dir = resolve_against_base(&args[i + 1], &target_dir);
                i += 2;
                continue;
            }
            if let Some(dir) = a.strip_prefix("--work-tree=") {
                if !dir.is_empty() {
                    target_dir = resolve_against_base(dir, &target_dir);
                }
                i += 1;
                continue;
            }
            if a == "--git-dir" && i + 1 < args.len() {
                let gd = resolve_against_base(&args[i + 1], &target_dir);
                explicit_git_dirs.push(gd);
                i += 2;
                continue;
            }
            if let Some(dir) = a.strip_prefix("--git-dir=") {
                if !dir.is_empty() {
                    let gd = resolve_against_base(dir, &target_dir);
                    explicit_git_dirs.push(gd);
                }
            }
            i += 1;
        }

        if let WorkspaceWriteMode::ReadOnlyLocked { ref reason } = self.mode {
            return Err(WriteLockViolation {
                rule_id: "workspace_read_only_lock",
                reason: format!("{}（拦截到写操作 git {}）", reason, subcmd),
                target: Some(target_dir.to_string_lossy().to_string()),
            });
        }

        for gd in &explicit_git_dirs {
            let check_target = if gd.file_name().and_then(|n| n.to_str()) == Some(".git") {
                gd.parent().unwrap_or(gd.as_path())
            } else {
                gd.as_path()
            };
            self.check_dir_writable(check_target, false)?;
        }
        self.check_dir_writable(&target_dir, false)
    }

    fn check_dir_writable(
        &self,
        dir: &Path,
        allow_ephemeral_tmp: bool,
    ) -> Result<(), WriteLockViolation> {
        self.check_resolved_path_writable(dir, allow_ephemeral_tmp)
    }

    fn check_target_path_writable(
        &self,
        raw_target: &str,
        base_dir: &Path,
        allow_ephemeral_tmp: bool,
    ) -> Result<(), WriteLockViolation> {
        let cleaned = raw_target.trim();
        if cleaned.is_empty() || cleaned == "/dev/null" {
            return Ok(());
        }
        let resolved = resolve_against_base(cleaned, base_dir);
        self.check_resolved_path_writable(&resolved, allow_ephemeral_tmp)
    }

    fn check_resolved_path_writable(
        &self,
        resolved: &Path,
        allow_ephemeral_tmp: bool,
    ) -> Result<(), WriteLockViolation> {
        if let WorkspaceWriteMode::ReadOnlyLocked { ref reason } = self.mode {
            return Err(WriteLockViolation {
                rule_id: "workspace_read_only_lock",
                reason: reason.clone(),
                target: Some(resolved.to_string_lossy().to_string()),
            });
        }

        // 1. Strictly reject any write into a protected main repository root.
        for repo_root in &self.protected_repo_roots {
            if *repo_root != self.allowed_write_root
                && (*resolved == *repo_root || resolved.starts_with(repo_root))
            {
                return Err(WriteLockViolation {
                    rule_id: "cross_directory_repo_write_blocked",
                    reason: format!(
                        "禁止跨目录修改受保护的主仓库目录 {}（当前任务仅允许写入 {}）",
                        repo_root.display(),
                        self.allowed_write_root.display()
                    ),
                    target: Some(resolved.to_string_lossy().to_string()),
                });
            }
        }

        // 2. Allowed if strictly inside `allowed_write_root`.
        if *resolved == self.allowed_write_root || resolved.starts_with(&self.allowed_write_root) {
            return Ok(());
        }

        // 3. For shell commands, permit harmless ephemeral scratch under `/tmp` / `$TMPDIR`
        //    (provided it wasn't already matched as a protected repository above).
        if allow_ephemeral_tmp && is_ephemeral_tmp_path(resolved) {
            return Ok(());
        }

        Err(WriteLockViolation {
            rule_id: "cross_directory_write_blocked",
            reason: format!(
                "禁止跨目录写入工作区边界之外的路径 {}（当前任务仅允许写入 {}）",
                resolved.display(),
                self.allowed_write_root.display()
            ),
            target: Some(resolved.to_string_lossy().to_string()),
        })
    }

    fn find_referenced_protected_repo(&self, text: &str) -> Option<&PathBuf> {
        let home_str = dirs::home_dir().map(|h| h.to_string_lossy().trim_end_matches('/').to_string());
        for repo_root in &self.protected_repo_roots {
            if *repo_root == self.allowed_write_root {
                continue;
            }
            let repo_str = repo_root.to_string_lossy();
            if !repo_str.is_empty() && text.contains(repo_str.as_ref()) {
                return Some(repo_root);
            }
            // Handle macOS `/private/var/...` and `/private/tmp/...` canonical aliases.
            if let Some(unprefixed) = repo_str.strip_prefix("/private") {
                if unprefixed.starts_with('/') && text.contains(unprefixed) {
                    return Some(repo_root);
                }
            }
            if let Some(ref home) = home_str {
                if let Some(rest) = repo_str.strip_prefix(home.as_str()) {
                    if rest.starts_with('/') && text.contains(&format!("~{}", rest)) {
                        return Some(repo_root);
                    }
                }
            }
        }
        None
    }
}

fn is_git_repo_fast(dir: &str) -> bool {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return false;
    }
    let p = Path::new(trimmed);
    if !p.exists() {
        return false;
    }
    if p.join(".git").exists() {
        return true;
    }
    git::is_git_repo(trimmed)
}

/// Resolves a path by canonicalizing the deepest existing ancestor (defeating symlink and `..`
/// traversal escapes) and appending any non-existent trailing components lexically.
pub(crate) fn resolve_path_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let normalized = normalize_lexical(path);
    let mut existing = normalized.as_path();
    let mut missing_parts: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return normalized;
        };
        missing_parts.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            return normalized;
        };
        if parent == existing {
            return normalized;
        }
        existing = parent;
    }
    let mut base = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    for part in missing_parts.into_iter().rev() {
        base.push(part);
    }
    normalize_lexical(&base)
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    if let Some(rest) = trimmed
        .strip_prefix("$HOME/")
        .or_else(|| trimmed.strip_prefix("${HOME}/"))
    {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn resolve_against_base(raw: &str, base_dir: &Path) -> PathBuf {
    let expanded = expand_tilde(raw);
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        base_dir.join(expanded)
    };
    resolve_path_best_effort(&joined)
}

fn is_ephemeral_tmp_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s == "/tmp"
        || s.starts_with("/tmp/")
        || s == "/private/tmp"
        || s.starts_with("/private/tmp/")
    {
        return true;
    }
    if let Ok(tmpdir) = std::env::var("TMPDIR") {
        let t = tmpdir.trim();
        if !t.is_empty() {
            let t_norm = resolve_path_best_effort(Path::new(t));
            if path == t_norm || path.starts_with(&t_norm) {
                return true;
            }
        }
    }
    false
}

fn push_unique_path(paths: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if !trimmed.is_empty() && !paths.iter().any(|p| p == trimmed) {
        paths.push(trimmed.to_string());
    }
}

fn extract_write_target_paths(raw_input: Option<&Value>, fallback_hint: Option<&str>) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();

    if let Some(inp) = raw_input {
        for key in [
            "Path",
            "path",
            "AbsolutePath",
            "TargetFile",
            "file_path",
            "filePath",
            "notebook_path",
            "notebookPath",
            "grantRoot",
            "target_path",
            "destination",
            "DestinationPath",
            "TargetDirectory",
        ] {
            if let Some(s) = inp.get(key).and_then(|v| v.as_str()) {
                push_unique_path(&mut paths, s);
            }
        }

        // Codex `item/permissions/requestApproval` structured filesystem write requests.
        if let Some(fs) = inp
            .get("permissions")
            .and_then(|p| p.get("fileSystem"))
            .and_then(|v| v.as_object())
        {
            if let Some(arr) = fs.get("write").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        push_unique_path(&mut paths, s);
                    }
                }
            }
            if let Some(entries) = fs.get("entries").and_then(|v| v.as_array()) {
                for entry in entries {
                    let access = entry.get("access").and_then(|v| v.as_str()).unwrap_or("");
                    if access.eq_ignore_ascii_case("write") {
                        if let Some(p) = entry.get("path").and_then(|v| {
                            v.as_str()
                                .or_else(|| v.get("path").and_then(|inner| inner.as_str()))
                        }) {
                            push_unique_path(&mut paths, p);
                        }
                    }
                }
            }
        }

        // Codex `fileChange` / `applyPatch` (`changes` or `fileChanges`) map or array.
        for changes_key in ["changes", "fileChanges"] {
            if let Some(changes) = inp.get(changes_key) {
                if let Some(obj) = changes.as_object() {
                    for key in obj.keys() {
                        push_unique_path(&mut paths, key);
                    }
                } else if let Some(arr) = changes.as_array() {
                    for item in arr {
                        if let Some(p) = item
                            .get("path")
                            .or_else(|| item.get("file_path"))
                            .and_then(|v| v.as_str())
                        {
                            push_unique_path(&mut paths, p);
                        }
                    }
                }
            }
        }
    }

    if paths.is_empty() {
        if let Some(hint) = fallback_hint.map(str::trim).filter(|s| !s.is_empty()) {
            let first_line = hint.lines().next().unwrap_or("").trim();
            if first_line.starts_with('/')
                || first_line.starts_with("~/")
                || first_line.starts_with("./")
                || first_line.starts_with("../")
            {
                push_unique_path(&mut paths, first_line);
            }
        }
    }

    paths
}

fn is_mutating_git_subcommand(subcmd: &str, rest: &[String]) -> bool {
    match subcmd {
        "add" | "commit" | "checkout" | "switch" | "reset" | "clean" | "rm" | "mv" | "merge"
        | "rebase" | "cherry-pick" | "revert" | "apply" | "am" | "pull" | "push" | "restore"
        | "bisect" | "notes" | "init" | "clone" => true,
        "worktree" => rest
            .first()
            .map(|s| !matches!(s.as_str(), "list"))
            .unwrap_or(false),
        "stash" => rest
            .first()
            .map(|s| !matches!(s.as_str(), "list" | "show"))
            .unwrap_or(true),
        "branch" => rest.iter().any(|a| {
            matches!(
                a.as_str(),
                "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "--delete" | "--move" | "--copy"
                    | "--set-upstream-to" | "-u" | "--unset-upstream"
            ) || (!a.starts_with('-')
                && !rest.iter().any(|f| {
                    matches!(
                        f.as_str(),
                        "--list" | "-l" | "-a" | "--all" | "-r" | "--remotes" | "--show-current"
                            | "--contains" | "--merged" | "--no-merged"
                    )
                }))
        }),
        "tag" => rest.iter().any(|a| {
            matches!(a.as_str(), "-d" | "--delete" | "-a" | "-s" | "-f")
                || (!a.starts_with('-')
                    && !rest
                        .iter()
                        .any(|f| matches!(f.as_str(), "-l" | "--list" | "-v" | "--verify")))
        }),
        "config" => !rest.iter().any(|a| {
            matches!(
                a.as_str(),
                "--get" | "--get-all" | "--get-regexp" | "--list" | "-l" | "--show-origin"
            )
        }),
        _ => false,
    }
}

/// Strips outer subshell / command-group delimiters (`( ... )`, `{ ... }`) at segment edges
/// so constructs like `(cd /main/repo && touch hacked)` are tracked cleanly.
fn strip_subshell_enclosure(seg: &str) -> &str {
    seg.trim()
        .trim_start_matches(|c: char| matches!(c, '(' | '{') || c.is_whitespace())
        .trim_end_matches(|c: char| matches!(c, ')' | '}') || c.is_whitespace())
}

fn clean_subshell_tokens(tokens: Vec<String>) -> Vec<String> {
    tokens
        .into_iter()
        .filter_map(|tok| {
            let trimmed = tok
                .trim_start_matches(['(', '{'])
                .trim_end_matches([')', '}'])
                .to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
        .collect()
}

/// Extracts output redirection targets (`>`, `>>`, `>|`, `1>`, `2>`, `&>`, `>& file`, `<>`)
/// outside quotes, ignoring `/dev/null` and true fd duplications (`2>&1`, `>&2`, `>&-`).
fn extract_shell_redirection_targets(segment: &str) -> Vec<String> {
    let chars: Vec<char> = segment.chars().collect();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut targets = Vec::new();

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !in_single && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if !in_single && !in_double && ch == '>' {
            let mut j = i + 1;
            if j < chars.len() && matches!(chars[j], '>' | '|') {
                j += 1;
            }
            // Handle `>&`: only skip true fd duplications (`>&1`, `>&2`, `>&-`), NOT zsh/bash
            // combined file redirections like `echo x >& /main/repo/README.md`!
            let mut saw_amp = false;
            if j < chars.len() && chars[j] == '&' {
                saw_amp = true;
                j += 1;
            }
            let ws_before_tok = j < chars.len() && chars[j].is_whitespace();
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let mut tok = String::new();
            let mut t_single = false;
            let mut t_double = false;
            while j < chars.len() {
                let c = chars[j];
                if c == '\\' && !t_single && j + 1 < chars.len() {
                    tok.push(chars[j + 1]);
                    j += 2;
                    continue;
                }
                if c == '\'' && !t_double {
                    t_single = !t_single;
                    j += 1;
                    continue;
                }
                if c == '"' && !t_single {
                    t_double = !t_double;
                    j += 1;
                    continue;
                }
                if !t_single
                    && !t_double
                    && (c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | '}'))
                {
                    break;
                }
                tok.push(c);
                j += 1;
            }
            let trimmed = tok.trim();
            let is_fd_dup = saw_amp
                && !ws_before_tok
                && (trimmed == "-"
                    || (!trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit())));
            if !is_fd_dup && !trimmed.is_empty() && trimmed != "/dev/null" {
                targets.push(trimmed.to_string());
            }
            i = j;
            continue;
        }
        i += 1;
    }

    targets
}

/// Extracts `-t <dir>`, `-t<dir>`, `--target-directory <dir>`, and `--target-directory=<dir>`
/// destination arguments used by `mv`, `cp`, `install`, and `ln`.
fn extract_target_directory_args(args: &[String]) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut i = 0usize;
    let mut after_dd = false;
    while i < args.len() {
        let a = args[i].as_str();
        if !after_dd && a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if after_dd {
            break;
        }
        if a == "-t" || a == "--target-directory" {
            if let Some(dir) = args.get(i + 1) {
                if !dir.trim().is_empty() {
                    dirs.push(dir.clone());
                }
            }
            i += 2;
            continue;
        }
        if let Some(dir) = a.strip_prefix("--target-directory=") {
            if !dir.trim().is_empty() {
                dirs.push(dir.to_string());
            }
            i += 1;
            continue;
        }
        if let Some(dir) = a.strip_prefix("-t") {
            if !dir.is_empty() && !dir.starts_with('-') {
                dirs.push(dir.to_string());
            }
        }
        i += 1;
    }
    dirs
}

/// Returns `Some(target_paths)` when `(exe, args)` is a filesystem-mutating command
/// (an empty Vec means it mutates the effective working directory in-place), or `None`
/// for non-mutating commands.
fn extract_mutating_fs_targets(exe: &str, args: &[String]) -> Option<Vec<String>> {
    let positional = |skip_flag_values: &[&str]| -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0usize;
        let mut after_dd = false;
        while i < args.len() {
            let a = args[i].as_str();
            if !after_dd && a == "--" {
                after_dd = true;
                i += 1;
                continue;
            }
            if !after_dd && a.starts_with('-') && a.len() > 1 {
                if skip_flag_values.contains(&a) {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            out.push(args[i].clone());
            i += 1;
        }
        out
    };

    match exe {
        "rm" | "rmdir" | "unlink" => Some(positional(&[])),
        "mkdir" => Some(positional(&["-m"])),
        "touch" => Some(positional(&["-t", "-d", "-r"])),
        "truncate" => Some(positional(&["-s", "-r"])),
        "shred" => Some(positional(&["-n", "-s"])),
        "mv" => {
            // `mv` mutates BOTH source (removes it) and destination (including `-t`/`--target-directory`).
            let mut targets = extract_target_directory_args(args);
            targets.extend(positional(&["-t", "--target-directory", "-S"]));
            Some(targets)
        }
        "cp" | "install" => {
            // `cp` / `install` only mutates its destination (`-t`/`--target-directory` or last positional arg).
            let target_dirs = extract_target_directory_args(args);
            if !target_dirs.is_empty() {
                return Some(target_dirs);
            }
            let pos = positional(&["-m", "-o", "-g", "-S", "-t", "--target-directory"]);
            Some(pos.last().cloned().into_iter().collect())
        }
        "ln" => {
            let target_dirs = extract_target_directory_args(args);
            if !target_dirs.is_empty() {
                return Some(target_dirs);
            }
            let pos = positional(&["-S", "-t", "--target-directory"]);
            Some(pos.last().cloned().into_iter().collect())
        }
        "tee" => Some(positional(&[])),
        "chmod" | "chown" | "chgrp" => {
            let pos = positional(&["--reference"]);
            // First positional arg is mode/owner; remaining args are mutated paths.
            Some(pos.into_iter().skip(1).collect())
        }
        "dd" => {
            let mut targets = Vec::new();
            for a in args {
                if let Some(of) = a.strip_prefix("of=") {
                    if !of.trim().is_empty() && of.trim() != "/dev/null" {
                        targets.push(of.trim().to_string());
                    }
                }
            }
            Some(targets)
        }
        "tar" => {
            let mut is_extract = false;
            let mut is_create = false;
            let mut dirs = Vec::new();
            let mut archives = Vec::new();
            let mut i = 0usize;
            while i < args.len() {
                let a = args[i].as_str();
                if a == "-C" || a == "--directory" {
                    if let Some(d) = args.get(i + 1) {
                        dirs.push(d.clone());
                    }
                    i += 2;
                    continue;
                }
                if let Some(d) = a.strip_prefix("--directory=") {
                    if !d.is_empty() {
                        dirs.push(d.to_string());
                    }
                    i += 1;
                    continue;
                }
                if a == "-f" || a == "--file" {
                    if let Some(f) = args.get(i + 1) {
                        archives.push(f.clone());
                    }
                    i += 2;
                    continue;
                }
                if let Some(f) = a.strip_prefix("--file=") {
                    if !f.is_empty() {
                        archives.push(f.to_string());
                    }
                    i += 1;
                    continue;
                }
                if a == "--extract" || a == "--get" {
                    is_extract = true;
                } else if a == "--create" {
                    is_create = true;
                } else if i == 0 || (a.starts_with('-') && !a.starts_with("--")) {
                    let flags = a.trim_start_matches('-');
                    if flags.contains('x') {
                        is_extract = true;
                    }
                    if flags.contains('c') {
                        is_create = true;
                    }
                    if flags.ends_with('f') && i + 1 < args.len() {
                        archives.push(args[i + 1].clone());
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
            if is_extract {
                Some(dirs)
            } else if is_create {
                Some(archives)
            } else {
                None
            }
        }
        "curl" => {
            let mut targets = Vec::new();
            let mut writes_cwd = false;
            let mut i = 0usize;
            while i < args.len() {
                let a = args[i].as_str();
                if a == "-o" || a == "--output" {
                    if let Some(f) = args.get(i + 1) {
                        if f.trim() != "/dev/null" && f.trim() != "-" {
                            targets.push(f.clone());
                        }
                    }
                    i += 2;
                    continue;
                }
                if let Some(f) = a.strip_prefix("--output=") {
                    if f.trim() != "/dev/null" && f.trim() != "-" && !f.trim().is_empty() {
                        targets.push(f.to_string());
                    }
                } else if let Some(f) = a.strip_prefix("-o") {
                    if !f.is_empty() && f != "/dev/null" && f != "-" {
                        targets.push(f.to_string());
                    }
                } else if a == "-O" || a == "--remote-name" || a == "--remote-name-all" {
                    writes_cwd = true;
                }
                i += 1;
            }
            if !targets.is_empty() || writes_cwd {
                Some(targets)
            } else {
                None
            }
        }
        "wget" => {
            let mut targets = Vec::new();
            let mut stdout_only = false;
            let mut i = 0usize;
            while i < args.len() {
                let a = args[i].as_str();
                if a == "-O" || a == "--output-document" {
                    if let Some(f) = args.get(i + 1) {
                        if f.trim() == "-" {
                            stdout_only = true;
                        } else if f.trim() != "/dev/null" {
                            targets.push(f.clone());
                        }
                    }
                    i += 2;
                    continue;
                }
                if let Some(f) = a.strip_prefix("--output-document=") {
                    if f.trim() == "-" {
                        stdout_only = true;
                    } else if f.trim() != "/dev/null" && !f.trim().is_empty() {
                        targets.push(f.to_string());
                    }
                } else if let Some(f) = a.strip_prefix("-O") {
                    if f == "-" {
                        stdout_only = true;
                    } else if !f.is_empty() && f != "/dev/null" {
                        targets.push(f.to_string());
                    }
                } else if a == "-P" || a == "--directory-prefix" {
                    if let Some(d) = args.get(i + 1) {
                        targets.push(d.clone());
                    }
                    i += 2;
                    continue;
                } else if let Some(d) = a.strip_prefix("--directory-prefix=") {
                    if !d.trim().is_empty() {
                        targets.push(d.to_string());
                    }
                }
                i += 1;
            }
            if stdout_only && targets.is_empty() {
                None
            } else {
                Some(targets)
            }
        }
        "sed" => {
            let in_place = args.iter().any(|a| {
                a == "-i"
                    || a.starts_with("-i")
                    || a == "--in-place"
                    || a.starts_with("--in-place=")
            });
            if !in_place {
                return None;
            }
            // Collect non-flag path args (best-effort: skip `-e <expr>` / `-f <file>` and the first script arg if no `-e`/`-f`).
            let has_explicit_script = args
                .iter()
                .any(|a| matches!(a.as_str(), "-e" | "-f" | "--expression" | "--file"));
            let mut out = Vec::new();
            let mut i = 0usize;
            let mut skipped_inline_script = has_explicit_script;
            while i < args.len() {
                let a = args[i].as_str();
                if matches!(a, "-e" | "-f" | "--expression" | "--file") {
                    i += 2;
                    continue;
                }
                if a == "-i" {
                    // BSD `sed -i '' 's/a/b/' file` passes backup suffix as next arg.
                    if args
                        .get(i + 1)
                        .is_some_and(|next| next.is_empty() || next.starts_with('.'))
                    {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if a.starts_with('-') {
                    i += 1;
                    continue;
                }
                if !skipped_inline_script {
                    skipped_inline_script = true;
                    i += 1;
                    continue;
                }
                out.push(args[i].clone());
                i += 1;
            }
            Some(out)
        }
        "perl" | "ruby" => {
            let in_place = args
                .iter()
                .any(|a| a == "-i" || a.starts_with("-i") || a.starts_with("-pi"));
            if !in_place {
                return None;
            }
            Some(positional(&["-e", "-E", "-I", "-M"]))
        }
        "patch" | "apply_patch" => {
            let mut targets = Vec::new();
            let mut i = 0usize;
            while i < args.len() {
                let a = args[i].as_str();
                if (a == "-d" || a == "--directory") && i + 1 < args.len() {
                    targets.push(args[i + 1].clone());
                    i += 2;
                    continue;
                }
                if a == "-i" || a == "-p" || a == "-o" {
                    i += 2;
                    continue;
                }
                if !a.starts_with('-') {
                    targets.push(args[i].clone());
                }
                i += 1;
            }
            Some(targets)
        }
        "rsync" | "scp" => {
            let pos = positional(&["-e", "-i", "-P", "-F", "-o"]);
            Some(pos.last().cloned().into_iter().collect())
        }
        "find" => {
            let mutating = args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir"
                )
            });
            if mutating {
                // Skip leading GNU/BSD `find` flags (`-H`, `-L`, `-P`, `-O*`, `-D <opts>`) before search paths.
                let mut i = 0usize;
                while i < args.len() {
                    let a = args[i].as_str();
                    if matches!(a, "-H" | "-L" | "-P") || a.starts_with("-O") {
                        i += 1;
                    } else if a == "-D" {
                        i += 2;
                    } else {
                        break;
                    }
                }
                let mut roots = Vec::new();
                while i < args.len() {
                    let a = args[i].as_str();
                    if a.starts_with('-') || matches!(a, "(" | "!" | ",") {
                        break;
                    }
                    roots.push(args[i].clone());
                    i += 1;
                }
                Some(roots)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_inline_script_mutator(exe: &str, args: &[String], raw_segment: &str) -> bool {
    if exe == "sqlite3" {
        let upper = raw_segment.to_ascii_uppercase();
        return upper.contains("INSERT ")
            || upper.contains("UPDATE ")
            || upper.contains("DELETE ")
            || upper.contains("DROP ")
            || upper.contains("ALTER ")
            || upper.contains("CREATE ");
    }
    if !matches!(
        exe,
        "python" | "python3" | "node" | "bun" | "deno" | "perl" | "ruby"
    ) {
        return false;
    }
    let is_inline = args.iter().any(|a| matches!(a.as_str(), "-c" | "-e" | "-E" | "eval"));
    if !is_inline {
        return false;
    }
    let lower = raw_segment.to_ascii_lowercase();
    [
        "write_text",
        "write_bytes",
        "writefile",
        "appendfile",
        "unlink",
        "rmtree",
        "rmsync",
        "mkdir",
        "rename",
        "shutil.",
        "fs.write",
        "fs.rm",
        "fs.unlink",
        "fs.append",
        "fs.copy",
        "fs.rename",
        "open(",
        "file.write",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DeliveryPolicy, BUILTIN_WORKSPACE_PROJECT_ID};
    use serde_json::json;
    use std::process::Command;
    use uuid::Uuid;

    fn init_git_dir(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["init", "-b", "main"])
            .output()
            .unwrap();
        assert!(out.status.success());
    }

    fn make_project(id: &str, name: &str, path: &Path) -> Project {
        Project {
            id: id.into(),
            name: name.into(),
            path: path.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        }
    }

    fn make_task(project_id: &str, isolation_type: &str, workdir: &Path) -> Task {
        Task {
            id: "t-lock".into(),
            project_id: project_id.into(),
            project_name: "demo".into(),
            title: "test".into(),
            prompt: "test".into(),
            status: "running".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: isolation_type.into(),
            workdir: workdir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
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
            last_activity_at: 1,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn test_direct_mode_on_git_repo_enforces_read_only_lock() {
        let root = std::env::temp_dir().join(format!("baton-lock-direct-{}", Uuid::new_v4()));
        let main_repo = root.join("main-repo");
        init_git_dir(&main_repo);
        let proj = make_project("p1", "main-repo", &main_repo);
        let task = make_task("p1", "direct", &main_repo);

        let policy = WorkspaceWritePolicy::for_task(&task, Some(&proj), std::slice::from_ref(&proj));
        assert!(policy.is_read_only_locked());
        assert!(policy.enforce_cli_sandbox);
        assert!(policy.transient_runtime_guidance().is_some());

        // Any file write is unconditionally blocked.
        let edit_err = policy
            .check_file_write(Some(&json!({ "file_path": "README.md" })), None)
            .unwrap_err();
        assert_eq!(edit_err.rule_id, "workspace_read_only_lock");

        // Mutating shell commands are unconditionally blocked.
        for bad_cmd in [
            "echo bad > README.md",
            "rm README.md",
            "sed -i '' 's/a/b/' README.md",
            "git add -A && git commit -m 'unauthorized'",
            "git checkout -b hack",
            "python3 -c \"open('README.md', 'w').write('x')\"",
        ] {
            let err = policy.check_shell_command(bad_cmd).unwrap_err();
            assert_eq!(
                err.rule_id, "workspace_read_only_lock",
                "expected read-only lock block for {:?}",
                bad_cmd
            );
        }

        // Pure read-only shell commands remain allowed.
        for ok_cmd in [
            "git status",
            "git diff HEAD",
            "git log -n 5 --oneline",
            "ls -la",
            "cat README.md",
            "rg TODO src/",
            "git status 2>/dev/null",
        ] {
            assert!(
                policy.check_shell_command(ok_cmd).is_ok(),
                "expected read-only command {:?} to be allowed",
                ok_cmd
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_unbound_general_workspace_blocks_cross_dir_writes_to_registered_main_repo() {
        let root = std::env::temp_dir().join(format!("baton-lock-gen-{}", Uuid::new_v4()));
        let main_repo = root.join("agent-teams");
        let gen_subdir = root.join("workspace").join("task-1234");
        init_git_dir(&main_repo);
        std::fs::create_dir_all(&gen_subdir).unwrap();

        let proj = make_project("p1", "agent-teams", &main_repo);
        let task = make_task(BUILTIN_WORKSPACE_PROJECT_ID, "direct", &gen_subdir);
        let policy = WorkspaceWritePolicy::for_task(&task, None, &[proj]);

        assert!(!policy.is_read_only_locked());
        assert!(policy.is_unbound_workspace);
        assert!(policy.enforce_cli_sandbox);

        // Writing inside its own workspace subfolder is allowed.
        assert!(policy
            .check_file_write(Some(&json!({ "Path": gen_subdir.join("report.md") })), None)
            .is_ok());
        assert!(policy
            .check_file_write(Some(&json!({ "Path": "notes.md" })), None)
            .is_ok());
        assert!(policy.check_shell_command("echo '# Report' > report.md").is_ok());

        // Writing to registered main repo (direct path, relative `..`, cd, git -C, redirection) -> BLOCKED!
        let repo_file = main_repo.join("Cargo.toml");
        let err = policy
            .check_file_write(Some(&json!({ "Path": repo_file })), None)
            .unwrap_err();
        assert_eq!(err.rule_id, "cross_directory_repo_write_blocked");

        let rel_escape = "../../agent-teams/Cargo.toml";
        let err_rel = policy
            .check_file_write(Some(&json!({ "file_path": rel_escape })), None)
            .unwrap_err();
        assert_eq!(err_rel.rule_id, "cross_directory_repo_write_blocked");

        // Unknown write target in unbound workspace fails closed.
        let err_unknown = policy.check_file_write(Some(&json!({})), None).unwrap_err();
        assert_eq!(err_unknown.rule_id, "unbound_workspace_unknown_write_target");

        let main_str = main_repo.to_string_lossy();
        for bad_cmd in [
            format!("echo hacked > {}/README.md", main_str),
            format!("cd {} && touch hacked.txt", main_str),
            format!("git -C {} checkout -b hack", main_str),
            format!("cp report.md {}/report.md", main_str),
            format!("rm {}/README.md", main_str),
            format!("sed -i '' 's/a/b/' {}/README.md", main_str),
            format!(
                "python3 -c \"open('{}/x.txt','w').write('bad')\"",
                main_str
            ),
        ] {
            let err = policy.check_shell_command(&bad_cmd).unwrap_err();
            assert_eq!(
                err.rule_id, "cross_directory_repo_write_blocked",
                "expected cross-dir block for {:?}",
                bad_cmd
            );
        }

        // Read-only inspection of the main repo from General workspace remains allowed.
        assert!(policy
            .check_shell_command(&format!("git -C {} status", main_str))
            .is_ok());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_worktree_task_allows_own_worktree_and_blocks_main_repo_and_symlink_escape() {
        let root = std::env::temp_dir().join(format!("baton-lock-wt-{}", Uuid::new_v4()));
        let main_repo = root.join("main-repo");
        let worktree_dir = root.join("worktrees").join("main-repo").join("abc12345");
        init_git_dir(&main_repo);
        std::fs::create_dir_all(&worktree_dir).unwrap();

        let proj = make_project("p1", "main-repo", &main_repo);
        let task = make_task("p1", "worktree", &worktree_dir);
        let policy = WorkspaceWritePolicy::for_task(&task, Some(&proj), std::slice::from_ref(&proj));

        assert!(!policy.is_read_only_locked());
        assert!(!policy.enforce_cli_sandbox);

        // Writes inside worktree succeed.
        assert!(policy
            .check_file_write(Some(&json!({ "file_path": "src/lib.rs" })), None)
            .is_ok());
        assert!(policy
            .check_shell_command("git add -A && git commit -m 'feat: safe worktree commit'")
            .is_ok());

        // Cross-directory write into main repo is blocked!
        assert_eq!(
            policy
                .check_file_write(
                    Some(&json!({ "file_path": main_repo.join("src/lib.rs") })),
                    None,
                )
                .unwrap_err()
                .rule_id,
            "cross_directory_repo_write_blocked"
        );
        assert_eq!(
            policy
                .check_shell_command(&format!("git -C {} reset --hard", main_repo.display()))
                .unwrap_err()
                .rule_id,
            "cross_directory_repo_write_blocked"
        );

        // Symlink inside worktree pointing to main_repo cannot escape!
        #[cfg(unix)]
        {
            let link = worktree_dir.join("escape_link");
            std::os::unix::fs::symlink(&main_repo, &link).unwrap();
            let err = policy
                .check_file_write(
                    Some(&json!({ "file_path": link.join("Cargo.toml") })),
                    None,
                )
                .unwrap_err();
            assert_eq!(err.rule_id, "cross_directory_repo_write_blocked");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_shell_parser_hardening_blocks_bypass_vectors_and_update_workdir_fails_closed() {
        let root = std::env::temp_dir().join(format!("baton-lock-hardening-{}", Uuid::new_v4()));
        let main_repo = root.join("main-repo");
        let worktree_dir = root.join("worktrees").join("main-repo").join("wt1");
        init_git_dir(&main_repo);
        std::fs::create_dir_all(&worktree_dir).unwrap();

        let proj = make_project("p1", "main-repo", &main_repo);
        let task = make_task("p1", "worktree", &worktree_dir);
        let mut policy = WorkspaceWritePolicy::for_task(&task, Some(&proj), std::slice::from_ref(&proj));
        let main_str = main_repo.to_string_lossy().to_string();

        // 3a/3b/3c/P2 bypass vectors MUST all be blocked!
        for bad_cmd in [
            format!("rm -r {}/src", main_str),
            format!("rm -d {}/empty", main_str),
            format!("mv -t {} ./local.txt", main_str),
            format!("mv --target-directory={} ./local.txt", main_str),
            format!("cp --target-directory={} ./local.txt", main_str),
            format!("cp -t{} ./local.txt", main_str),
            format!("echo hacked >& {}/README.md", main_str),
            format!("echo hacked &>{}/README.md", main_str),
            format!("find -L {} -name '*.rs' -delete", main_str),
            format!("git --git-dir={}/.git reset --hard", main_str),
            format!("(cd {} && touch hacked.txt)", main_str),
            format!("tar -xf archive.tar -C {}", main_str),
            format!("curl -o {}/evil.sh https://example.com", main_str),
            format!("wget -O {}/evil.sh https://example.com", main_str),
        ] {
            let err = policy.check_shell_command(&bad_cmd).unwrap_err();
            assert_eq!(
                err.rule_id, "cross_directory_repo_write_blocked",
                "expected cross-dir block for bypass vector {:?}",
                bad_cmd
            );
        }

        // 3c: ReadOnlyLocked MUST also block `>& /file` while allowing true fd dup (`2>&1`, `>&-`).
        let ro_policy = WorkspaceWritePolicy::read_only_locked(
            &main_repo,
            vec![main_repo.clone()],
            "direct read-only lock",
        );
        assert_eq!(
            ro_policy
                .check_shell_command(&format!("echo x >& {}/README.md", main_str))
                .unwrap_err()
                .rule_id,
            "workspace_read_only_lock"
        );
        assert!(ro_policy.check_shell_command("git status 2>&1").is_ok());
        assert!(ro_policy.check_shell_command("git status >&-").is_ok());

        // 3d: Explicit `command_cwd` pointing to main repo blocks relative mutating commands!
        assert_eq!(
            policy
                .check_shell_command_in_cwd("touch hacked.txt", Some(&main_str))
                .unwrap_err()
                .rule_id,
            "cross_directory_repo_write_blocked"
        );
        assert_eq!(
            policy
                .check_shell_command_in_cwd("git reset --hard", Some(&main_str))
                .unwrap_err()
                .rule_id,
            "cross_directory_repo_write_blocked"
        );
        assert!(policy
            .check_shell_command_in_cwd("git status", Some(&main_str))
            .is_ok());

        // P2: Codex `fileChanges` key is extracted and checked cleanly.
        let file_changes_input = json!({
            "fileChanges": {
                format!("{}/Cargo.toml", main_str): { "type": "update" }
            }
        });
        assert_eq!(
            policy
                .check_file_write(Some(&file_changes_input), None)
                .unwrap_err()
                .rule_id,
            "cross_directory_repo_write_blocked"
        );

        // P2: `update_workdir` pointing at a protected Git main repo MUST Fail-Closed to ReadOnlyLocked
        // and preserve `protected_repo_roots`.
        policy.update_workdir(&main_repo);
        assert!(policy.is_read_only_locked());
        assert!(policy.enforce_cli_sandbox);
        assert!(policy
            .protected_repo_roots
            .contains(&resolve_path_best_effort(&main_repo)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_read_only_access_mode_enforces_hard_lock_even_in_turbo_and_worktree() {
        let root = std::env::temp_dir().join(format!("agent-teams-ro-lock-{}", uuid::Uuid::new_v4()));
        let wt_dir = root.join("wt-dev");
        std::fs::create_dir_all(&wt_dir).unwrap();

        let mut task = make_task("proj-ro", "shared", &wt_dir);
        task.mode = "turbo".to_string();
        task.access_mode = crate::models::WorkspaceAccessMode::ReadOnly;

        let policy = WorkspaceWritePolicy::for_task(&task, None, &[]);
        assert!(policy.is_read_only_locked());
        assert!(policy.enforce_cli_sandbox);

        // Blocks both file writes and mutating shell commands inside the mounted worktree
        let write_input = json!({ "file_path": wt_dir.join("src/app.ts").to_string_lossy() });
        assert_eq!(
            policy.check_file_write(Some(&write_input), None).unwrap_err().rule_id,
            "workspace_read_only_lock"
        );
        assert_eq!(
            policy.check_shell_command("touch hack.txt").unwrap_err().rule_id,
            "workspace_read_only_lock"
        );
        assert!(policy.check_shell_command("git diff HEAD~1").is_ok());

        // Codex app-server policy MUST downgrade to `read-only` sandbox even under Turbo!
        let (approval, sandbox, _) = crate::worker::permission::PermissionPolicy::codex_app_server_policy_for_policy(
            crate::worker::permission::PermissionMode::Turbo,
            &policy,
        );
        assert_eq!(approval, "on-request");
        assert_eq!(sandbox, "read-only");

        let _ = std::fs::remove_dir_all(&root);
    }
}
