use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::logging;
use crate::models::{
    CreateTeamInput, DispatchTaskInput, Task, TaskStatus, Team, TeamDetail, TeamMessage,
    TeamStatus,
};
use crate::scheduler::TaskScheduler;
use crate::services::approval_service::ApprovalService;
use crate::services::continuation_service::{ContinuationService, MasterContinuationEngine};
use crate::services::delivery_service::DeliveryRuntime;
use crate::services::git_service::GitService;
use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use crate::services::task_service::TaskService;
use crate::services::{send_native_notification_if_enabled, KeyedLockMap};
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use uuid::Uuid;

pub const DEFAULT_MAX_HANDOFF_ROUNDS: i64 = 8;
pub const MAX_MEMBERS_PER_TEAM: usize = 8;

/// Normalizes a team member roster name into a clean lowercase slug (`a-z0-9-_`).
pub fn sanitize_member_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace()
            && !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "member".to_string()
    } else {
        trimmed.chars().take(28).collect()
    }
}

/// Extracts canonical `@mentions` from `content` merged with `explicit_mentions`,
/// matching against `valid_members` (case-insensitively) plus `@all`, `@user`, `@master`.
pub fn extract_mentions(
    content: &str,
    explicit_mentions: &[String],
    valid_members: &[String],
) -> Vec<String> {
    let mut member_lookup: HashMap<String, String> = HashMap::new();
    for m in valid_members {
        let norm = m.trim().to_ascii_lowercase();
        if !norm.is_empty() {
            member_lookup.insert(norm, m.clone());
        }
    }

    let mut result: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_token = |raw_tok: &str| {
        let cleaned = raw_tok
            .trim()
            .trim_start_matches('@')
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .to_ascii_lowercase();
        if cleaned.is_empty() {
            return;
        }
        let canonical = if matches!(cleaned.as_str(), "all" | "user" | "master") {
            Some(cleaned)
        } else {
            member_lookup.get(&cleaned).cloned()
        };
        if let Some(canon) = canonical {
            let key = canon.to_ascii_lowercase();
            if seen.insert(key) {
                result.push(canon);
            }
        }
    };

    for m in explicit_mentions {
        push_token(m);
    }

    // Scan `@token` occurrences in content (ignoring email addresses where char before `@` is alphanumeric)
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let prev_is_ident = i > 0
                && (bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'.');
            if !prev_is_ident {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'-'
                        || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start {
                    if let Ok(tok) = std::str::from_utf8(&bytes[start..end]) {
                        push_token(tok);
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }

    result
}

/// Derives the isolated Worker Team MCP endpoint URL bound cryptographically to
/// `(team_signing_secret, team_id, task_id)`:
/// `http://127.0.0.1:<port>/mcp/<master_token>` ->
/// `http://127.0.0.1:<port>/mcp/team/<hmac_worker_token>/<team_id>/<task_id>`.
/// The master secret is stripped and never exposed to workers.
pub fn derive_team_mcp_url(
    master_mcp_url: &str,
    team_signing_secret: &str,
    team_id: &str,
    task_id: &str,
) -> Option<String> {
    let trimmed = master_mcp_url.trim().trim_end_matches('/');
    let (prefix, master_token) = trimmed.rsplit_once("/mcp/")?;
    let secret = team_signing_secret.trim();
    let tid = team_id.trim();
    let wid = task_id.trim();
    if prefix.is_empty()
        || master_token.is_empty()
        || secret.is_empty()
        || tid.is_empty()
        || wid.is_empty()
    {
        return None;
    }
    let worker_token = crate::mcp::derive_team_worker_token(secret, tid, wid);
    Some(format!("{}/mcp/team/{}/{}/{}", prefix, worker_token, tid, wid))
}

pub(crate) fn list_team_details_for_db(db: &Database) -> Result<Vec<TeamDetail>> {
    let teams = db.list_teams(24)?;
    let mut out = Vec::with_capacity(teams.len());
    for team in teams {
        let members = db.list_tasks_for_team(&team.id)?;
        let messages = db.list_team_messages(&team.id, None, 120)?;
        out.push(TeamDetail {
            team,
            members,
            messages,
        });
    }
    Ok(out)
}

pub(crate) fn emit_teams_changed_for_db(db: &Database, host: &dyn HostBridge) {
    if let Ok(details) = list_team_details_for_db(db) {
        emit_serialized(host, "teams-updated", &details);
    }
}

pub(crate) fn build_team_peer_extra_dirs_for_db(
    db: &Database,
    team_id: &str,
    self_task_id: &str,
    self_workdir: &str,
) -> Vec<String> {
    let Ok(members) = db.list_tasks_for_team(team_id) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let self_trimmed = self_workdir.trim();
    if !self_trimmed.is_empty() {
        seen.insert(git::normalize_workdir_key(self_trimmed));
    }
    let mut dirs = Vec::new();
    for m in members {
        if m.id == self_task_id {
            continue;
        }
        let wd = m.workdir.trim();
        let resolved = if !wd.is_empty() && Path::new(wd).exists() {
            Some(wd.to_string())
        } else {
            db.get_project(&m.project_id)
                .ok()
                .flatten()
                .map(|p| p.path.trim().to_string())
                .filter(|p| !p.is_empty() && Path::new(p).exists())
        };
        if let Some(dir) = resolved {
            let key = git::normalize_workdir_key(&dir);
            if !key.is_empty() && seen.insert(key) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

pub(crate) fn build_team_member_preamble_for_db(
    db: &Database,
    team_id: &str,
    self_task_id: &str,
    member_name: &str,
) -> String {
    let Ok(Some(team)) = db.get_team(team_id) else {
        return String::new();
    };
    let members = db.list_tasks_for_team(team_id).unwrap_or_default();
    let mut roster_lines = Vec::new();
    for m in &members {
        let role_tag = if m.id == self_task_id { " (你)" } else { "" };
        let name = if m.member_name.is_empty() {
            m.id.chars().take(8).collect::<String>()
        } else {
            m.member_name.clone()
        };
        roster_lines.push(format!(
            "- @{}{} | 引擎: {} | 权限: {} | 项目: {} | 目录: {} | 状态: {}",
            name, role_tag, m.provider, m.mode, m.project_name, m.workdir, m.status
        ));
    }

    format!(
        "<TEAM_COLLABORATION_CONTEXT>\n\
你正在 Baton 协作小队「{}」中工作（你的角色名：@{}）。\n\
小队总目标：{}\n\
当前小队花名册：\n{}\n\n\
协作协议（通过已挂载的 MCP Server `agent-teams-board` 调用）：\n\
1. 需要查看队友进度/目录时调用 `team_roster`；需要读取最新留言时调用 `team_read`。\n\
2. 完成关键节点、交接代码给审查者、或需要跨仓库队友配合时，调用 `team_post` 并在内容里用 `@角色名`（如 `@reviewer-claude`）明确点名对方——系统会自动唤醒休眠中的队友！提交代码审查时请传 `include_diff: true`。\n\
3. 保持精炼、就事论事；若无待办事项无需反复互相回复，完成职责后汇报结论即可。\n\
</TEAM_COLLABORATION_CONTEXT>",
        team.title,
        member_name,
        if team.goal.trim().is_empty() {
            team.title.as_str()
        } else {
            team.goal.as_str()
        },
        roster_lines.join("\n")
    )
}

/// Explicit dependency bundle for constructing [`TeamService`].
pub struct TeamServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub scheduler: Arc<TaskScheduler>,
    pub continuation: Arc<MasterContinuationEngine>,
    pub stalled_notified: Arc<Mutex<HashSet<String>>>,
    pub mcp_url: Arc<Mutex<String>>,
    pub team_mcp_secret: Arc<Mutex<String>>,
    pub project_git_locks: Arc<KeyedLockMap>,
    pub team_locks: Arc<KeyedLockMap>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub approval_service: Arc<ApprovalService>,
    pub task_service: Arc<TaskService>,
    pub git_service: Arc<GitService>,
    pub continuation_service: Arc<ContinuationService>,
}

/// Multi-agent team collaboration bus, `@mention` wakeup, lifecycle convergence, and safe
/// disbandment service (`TeamService`).
pub struct TeamService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    scheduler: Arc<TaskScheduler>,
    continuation: Arc<MasterContinuationEngine>,
    stalled_notified: Arc<Mutex<HashSet<String>>>,
    mcp_url: Arc<Mutex<String>>,
    team_mcp_secret: Arc<Mutex<String>>,
    project_git_locks: Arc<KeyedLockMap>,
    team_locks: Arc<KeyedLockMap>,
    system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    approval_service: Arc<ApprovalService>,
    task_service: Arc<TaskService>,
    git_service: Arc<GitService>,
    continuation_service: Arc<ContinuationService>,
}

impl TeamService {
    pub fn new(deps: TeamServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            scheduler: deps.scheduler,
            continuation: deps.continuation,
            stalled_notified: deps.stalled_notified,
            mcp_url: deps.mcp_url,
            team_mcp_secret: deps.team_mcp_secret,
            project_git_locks: deps.project_git_locks,
            team_locks: deps.team_locks,
            system_callback_tx: deps.system_callback_tx,
            approval_service: deps.approval_service,
            task_service: deps.task_service,
            git_service: deps.git_service,
            continuation_service: deps.continuation_service,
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

    pub fn create_team(&self, input: CreateTeamInput) -> Result<TeamDetail> {
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(anyhow!("小队标题不能为空"));
        }
        if input.members.is_empty() {
            return Err(anyhow!("协作小队至少需要 1 名成员"));
        }
        if input.members.len() > MAX_MEMBERS_PER_TEAM {
            return Err(anyhow!(
                "单个协作小队最多支持 {} 名成员",
                MAX_MEMBERS_PER_TEAM
            ));
        }

        // Deduplicate member names while preserving order
        let mut used_names: HashSet<String> = HashSet::new();
        let mut normalized_names: Vec<String> = Vec::with_capacity(input.members.len());
        for m in &input.members {
            let base = sanitize_member_name(&m.member_name);
            let mut candidate = base.clone();
            let mut suffix = 2usize;
            while !used_names.insert(candidate.clone()) {
                candidate = format!("{}-{}", base, suffix);
                suffix += 1;
            }
            normalized_names.push(candidate);
        }

        // Pre-validate ALL members BEFORE inserting the team or dispatching any worker
        // so invalid projects / empty prompts / invalid references fail fast with zero partial state.
        let mut seen_prior_names: HashSet<String> = HashSet::new();
        for (idx, (m, norm_name)) in input.members.iter().zip(normalized_names.iter()).enumerate() {
            if m.prompt.trim().is_empty() {
                return Err(anyhow!(
                    "成员 @{} (第 {} 位) 的任务指令不能为空",
                    norm_name,
                    idx + 1
                ));
            }
            let project = self
                .db
                .resolve_project_or_workspace(&m.project)?
                .ok_or_else(|| {
                    anyhow!(
                        "成员 @{} 指定的项目不存在: {}",
                        norm_name,
                        m.project
                    )
                })?;
            if !std::path::Path::new(&project.path).exists() {
                return Err(anyhow!(
                    "成员 @{} 指定的项目目录不存在: {}",
                    norm_name,
                    project.path
                ));
            }
            if let Some(target) = m
                .share_workdir_with
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let key = sanitize_member_name(target);
                if !seen_prior_names.contains(&key) {
                    return Err(anyhow!(
                        "成员 @{} 的 share_workdir_with 引用的前置成员 '{}' 不存在或排序在其后",
                        norm_name,
                        target
                    ));
                }
            }
            for dep in &m.depends_on_members {
                let dep_trim = dep.trim();
                if dep_trim.is_empty() {
                    continue;
                }
                let key = sanitize_member_name(dep_trim);
                if !seen_prior_names.contains(&key) {
                    return Err(anyhow!(
                        "成员 @{} 的 depends_on_members 引用的前置成员 '{}' 不存在或排序在其后",
                        norm_name,
                        dep_trim
                    ));
                }
            }
            seen_prior_names.insert(norm_name.clone());
        }

        let now = Utc::now().timestamp_millis();
        let team = Team {
            id: Uuid::new_v4().to_string(),
            title: title.clone(),
            goal: input.goal.trim().to_string(),
            status: TeamStatus::Active.as_str().to_string(),
            max_handoff_rounds: input
                .max_handoff_rounds
                .unwrap_or(DEFAULT_MAX_HANDOFF_ROUNDS)
                .clamp(1, 30),
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        };
        self.db.insert_team(&team)?;

        let roster_summary: Vec<String> = input
            .members
            .iter()
            .zip(normalized_names.iter())
            .map(|(m, name)| {
                let prov = m
                    .provider
                    .as_deref()
                    .unwrap_or("default");
                format!("@{} ({})", name, prov)
            })
            .collect();
        let _ = self.db.append_team_message(
            &team.id,
            None,
            "system",
            &[],
            &format!(
                "小队「{}」已成立（互唤上限 {} 轮）\n成员：{}\n目标：{}",
                team.title,
                team.max_handoff_rounds,
                roster_summary.join("、"),
                if team.goal.is_empty() {
                    &team.title
                } else {
                    &team.goal
                }
            ),
            "",
        );

        let mut name_to_task_id: HashMap<String, String> = HashMap::new();
        let mut created_tasks: Vec<Task> = Vec::with_capacity(input.members.len());

        for (member, norm_name) in input.members.into_iter().zip(normalized_names) {
            let share_task_id = member.share_workdir_with.as_deref().and_then(|target| {
                let key = sanitize_member_name(target);
                name_to_task_id.get(&key).cloned()
            });
            let mut dep_ids = Vec::new();
            for dep_name in &member.depends_on_members {
                let key = sanitize_member_name(dep_name);
                if let Some(tid) = name_to_task_id.get(&key) {
                    dep_ids.push(tid.clone());
                }
            }

            let task_title = member
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| title.clone());

            match self.task_service.dispatch_task(DispatchTaskInput {
                project_id: member.project,
                title: task_title,
                prompt: member.prompt,
                isolation: member.isolation,
                mode: None,
                model: member.model,
                provider: member.provider,
                attachment_ids: vec![],
                depends_on: dep_ids,
                allow_mode_escalation: false,
                native_team: member.native_team,
                team_id: Some(team.id.clone()),
                member_name: Some(norm_name.clone()),
                share_workdir_from_task_id: share_task_id,
                extra_dirs: vec![],
                start_immediately: member.start_immediately,
            }) {
                Ok(task) => {
                    name_to_task_id.insert(norm_name, task.id.clone());
                    created_tasks.push(task);
                }
                Err(e) => {
                    // Rollback all already-created member tasks & the team row so no orphan state remains,
                    // while promoting any unrelated queued tasks that acquired freed scheduler slots.
                    let created_ids: HashSet<String> =
                        created_tasks.iter().map(|t| t.id.clone()).collect();
                    let mut promoted_other: Vec<String> = Vec::new();
                    let mut seen_promoted: HashSet<String> = HashSet::new();

                    for created in created_tasks.iter().rev() {
                        self.approval_service.cancel_for_task(&created.id);
                        self.task_service.detach_and_stop_task_worker(&created.id);
                        self.task_service.remove_queued_launch(&created.id);
                        let cancel_res = self.scheduler.cancel(&created.id);
                        for promoted in cancel_res.promoted {
                            if !created_ids.contains(&promoted.task_id)
                                && seen_promoted.insert(promoted.task_id.clone())
                            {
                                promoted_other.push(promoted.task_id);
                            }
                        }
                        if created.isolation_type == "worktree" {
                            let git_lock = self.project_git_locks.get(&created.project_id);
                            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
                            if let Ok(Some(proj)) = self.db.get_project(&created.project_id) {
                                let _ = git::cleanup_worktree(
                                    &proj.path,
                                    &created.workdir,
                                    created.branch_name.as_deref(),
                                    true,
                                );
                            }
                        }
                        let _ = self.db.delete_task(&created.id);
                    }
                    let _ = self.db.delete_team(&team.id);
                    for promoted_id in promoted_other {
                        self.task_service.launch_promoted_task(&promoted_id);
                    }
                    self.task_service.emit_tasks_changed();
                    self.emit_teams_changed();
                    return Err(anyhow!("创建协作小队失败（已回滚已建成员）: {}", e));
                }
            }
        }

        self.emit_teams_changed();
        let messages = self.db.list_team_messages(&team.id, None, 200)?;
        Ok(TeamDetail {
            team,
            members: created_tasks,
            messages,
        })
    }

    pub fn post_team_message(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        explicit_mentions: &[String],
        content: &str,
        include_diff: bool,
        attachment_ids: &[String],
    ) -> Result<TeamMessage> {
        let resolved_attachments = if attachment_ids.is_empty() {
            Vec::new()
        } else {
            let limited: Vec<String> = attachment_ids
                .iter()
                .take(crate::attachments::MAX_ATTACHMENTS_PER_MESSAGE)
                .cloned()
                .collect();
            self.db.get_attachments_by_ids(&limited)?
        };

        let trimmed = content.trim();
        if trimmed.is_empty() && resolved_attachments.is_empty() {
            return Err(anyhow!("团队留言内容不能为空"));
        }
        let effective_content = if trimmed.is_empty() && !resolved_attachments.is_empty() {
            let is_en = self
                .db
                .load_settings()
                .map(|s| crate::i18n::normalize_locale(&s.language) == crate::i18n::Locale::EnUs)
                .unwrap_or(false);
            if is_en {
                "(Attached image)".to_string()
            } else {
                "（附带图片）".to_string()
            }
        } else {
            trimmed.to_string()
        };

        // Compute optional diff snapshot outside team_lock to avoid holding the team mutex during git diff.
        let artifact_summary = if include_diff {
            if let Some(tid) = sender_task_id {
                match self.git_service.get_task_diff(tid) {
                    Ok(diff) if !diff.files.is_empty() => {
                        let file_list = diff
                            .files
                            .iter()
                            .take(20)
                            .map(|f| format!("{} (+{} -{})", f.path, f.additions, f.deletions))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let preview: String = diff.raw_diff.chars().take(2400).collect();
                        format!(
                            "分支: {} | 变更 {} 文件 (+{} -{}): {}\n{}",
                            diff.branch,
                            diff.files.len(),
                            diff.total_additions,
                            diff.total_deletions,
                            file_list,
                            preview
                        )
                    }
                    _ => String::new(),
                }
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let (msg, wake_targets, fuse_tripped_title) = {
            let t_lock = self.team_locks.get(team_id);
            let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

            let team = self
                .db
                .get_team(team_id)?
                .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
            if team.is_disbanded() {
                return Err(anyhow!("该协作小队已解散，无法继续发言"));
            }

            let members = self.db.list_tasks_for_team(team_id)?;
            let valid_names: Vec<String> = members
                .iter()
                .filter(|m| !m.member_name.is_empty())
                .map(|m| m.member_name.clone())
                .collect();
            let mentions = extract_mentions(&effective_content, explicit_mentions, &valid_names);

            // User or Master intervention with @mentions automatically resumes a
            // settled (`completed` | `paused`) team back to `active` and resets
            // the handoff fuse for the new round (AGENTS.md §1.2).
            let mut effective_status = team.status_enum();
            if matches!(sender_name, "user" | "master")
                && team.is_resumable()
                && !mentions.is_empty()
            {
                let _ = self.db.reset_team_handoff_rounds(team_id);
                effective_status = Some(TeamStatus::Active);
            }

            let msg = self.db.append_team_message_with_attachments(
                team_id,
                sender_task_id,
                sender_name,
                &mentions,
                &effective_content,
                &artifact_summary,
                &resolved_attachments,
            )?;
            if let Some(tid) = sender_task_id {
                let _ = self.db.update_task_last_read_team_seq(tid, msg.seq);
            }

            let mut wake_targets: Vec<Task> = Vec::new();
            let mut fuse_tripped_title: Option<String> = None;

            if !msg.mentions.is_empty() && effective_status == Some(TeamStatus::Active) {
                let mention_all = msg
                    .mentions
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case("all"));
                let candidates: Vec<Task> = members
                    .into_iter()
                    .filter(|m| {
                        if msg.sender_task_id.as_deref() == Some(m.id.as_str()) {
                            return false;
                        }
                        if m.member_name.eq_ignore_ascii_case(&msg.sender_name) {
                            return false;
                        }
                        let matched = mention_all
                            || msg
                                .mentions
                                .iter()
                                .any(|x| x.eq_ignore_ascii_case(&m.member_name));
                        matched
                            && m.status_enum()
                                .is_some_and(TaskStatus::is_wakeable_team_member)
                    })
                    .collect();

                if !candidates.is_empty() {
                    let is_human_or_master = matches!(msg.sender_name.as_str(), "user" | "master");
                    if is_human_or_master {
                        wake_targets = candidates;
                    } else {
                        match self.db.try_increment_team_handoff_rounds(team_id) {
                            Ok(Some(_)) => {
                                wake_targets = candidates;
                            }
                            Ok(None) => {
                                if self
                                    .db
                                    .update_team_status_if(
                                        team_id,
                                        TeamStatus::Active.as_str(),
                                        TeamStatus::Paused.as_str(),
                                    )
                                    .unwrap_or(false)
                                {
                                    let _ = self.db.append_team_message(
                                        team_id,
                                        None,
                                        "system",
                                        &["user".to_string()],
                                        &format!(
                                            "已达到小队自动互唤轮次上限（{}/{}），已触发熔断暂停以防循环消耗额度。请在团队留言板检查进展，发送任意指令即可恢复。",
                                            team.max_handoff_rounds, team.max_handoff_rounds
                                        ),
                                        "",
                                    );
                                    fuse_tripped_title = Some(team.title.clone());
                                }
                            }
                            Err(e) => {
                                logging::warn(
                                    "team",
                                    &format!("递增小队 {} 互唤轮次失败: {}", team_id, e),
                                );
                            }
                        }
                    }
                }
            }

            (msg, wake_targets, fuse_tripped_title)
        };

        if let Some(title) = fuse_tripped_title {
            send_native_notification_if_enabled(
                &self.db,
                self.host.as_ref(),
                &format!("小队触发轮次熔断 · {}", title),
                "已达到自动互唤上限并暂停，请打开团队留言板确认。",
            );
        }
        for target in wake_targets {
            self.wake_team_member_with_unread(team_id, &target);
        }
        self.emit_teams_changed();
        Ok(msg)
    }

    /// Disbands a collaboration team safely in two phases (see `docs/ARCHITECTURE.md` §4.2):
    /// - Phase 1: Stops & detaches ALL active members (`running | queued | waiting_input`) first
    ///   so no worker can still be executing inside any shared worktree.
    /// - Phase 2: Deduplicates worktree paths (when multiple members share one worktree via
    ///   `share_workdir_with`), checks uncommitted/unmerged changes, and ONLY auto-cleans clean
    ///   worktrees once no member or external task is using them; strictly preserves dirty/unmerged
    ///   worktrees and notifies the user.
    /// - Finally archives non-error members cleanly while retaining error members for inspection.
    pub fn disband_team(&self, team_id: &str) -> Result<Team> {
        let t_lock = self.team_locks.get(team_id);
        let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

        let _ = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        let members = self.db.list_tasks_for_team(team_id)?;
        let team_member_ids: HashSet<String> = members.iter().map(|m| m.id.clone()).collect();
        let error_member_ids: HashSet<String> = members
            .iter()
            .filter(|m| m.has_status(TaskStatus::Error))
            .map(|m| m.id.clone())
            .collect();

        // Phase 1: Stop & detach ALL active members BEFORE inspecting or cleaning any worktree.
        for m in &members {
            self.task_service.clear_worktree_tracking(&m.id);
            if m.is_live() {
                self.approval_service.cancel_for_task(&m.id);
                self.stalled_notified
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&m.id);
                self.task_service.remove_queued_launch(&m.id);
                self.task_service.detach_and_stop_task_worker(&m.id);
                let _ = self.db.update_task_status_if(
                    &m.id,
                    TaskStatus::LIVE_STATUS_STRS,
                    TaskStatus::Stopped.as_str(),
                    Some("小队解散，已停止成员"),
                    None,
                    None,
                    None,
                );
                let _ = self.db.append_task_event(
                    &m.id,
                    TaskStatus::Stopped.as_str(),
                    None,
                    None,
                    "小队解散，进程已中止",
                );
                self.task_service.on_task_terminal_state(
                    Some(m),
                    &m.id,
                    TaskStatus::Stopped.as_str(),
                    None,
                    true,
                );
            }
        }

        // Phase 2: Deduplicate worktree paths across members (including `share_workdir_with` peers),
        // check uncommitted/unmerged changes, and only auto-clean clean worktrees with no active users.
        struct WorktreeGroup {
            project_id: String,
            workdir: String,
            branch_name: Option<String>,
            base_branch: Option<String>,
            pr_url: Option<String>,
            has_worktree_owner: bool,
            owner_task_ids: HashSet<String>,
            member_ids: Vec<String>,
            member_labels: Vec<String>,
        }

        let mut worktree_groups: Vec<WorktreeGroup> = Vec::new();
        let mut group_idx_by_key: HashMap<String, usize> = HashMap::new();

        for m in &members {
            if !matches!(m.isolation_type.as_str(), "worktree" | "shared") {
                continue;
            }
            let key = git::normalize_workdir_key(&m.workdir);
            if key.is_empty() {
                continue;
            }
            let label = if m.member_name.is_empty() {
                m.title.clone()
            } else {
                format!("@{}", m.member_name)
            };
            if let Some(&idx) = group_idx_by_key.get(&key) {
                let g = &mut worktree_groups[idx];
                if m.isolation_type == "worktree" {
                    g.has_worktree_owner = true;
                    g.owner_task_ids.insert(m.id.clone());
                    if g.branch_name.is_none() {
                        g.branch_name = m.branch_name.clone();
                    }
                    if g.base_branch.is_none() {
                        g.base_branch = m.base_branch.clone();
                    }
                }
                if g.pr_url.is_none() {
                    g.pr_url = m.pr_url.clone();
                }
                g.member_ids.push(m.id.clone());
                g.member_labels.push(label);
            } else {
                let idx = worktree_groups.len();
                group_idx_by_key.insert(key, idx);
                let mut owner_task_ids = HashSet::new();
                if m.isolation_type == "worktree" {
                    owner_task_ids.insert(m.id.clone());
                }
                worktree_groups.push(WorktreeGroup {
                    project_id: m.project_id.clone(),
                    workdir: m.workdir.clone(),
                    branch_name: m.branch_name.clone(),
                    base_branch: m.base_branch.clone(),
                    pr_url: m.pr_url.clone(),
                    has_worktree_owner: m.isolation_type == "worktree",
                    owner_task_ids,
                    member_ids: vec![m.id.clone()],
                    member_labels: vec![label],
                });
            }
        }

        let mut cleaned_members: Vec<String> = Vec::new();
        let mut preserved_members: Vec<String> = Vec::new();
        let mut cleaned_task_ids: HashSet<String> = HashSet::new();

        for group in worktree_groups {
            if !group.has_worktree_owner {
                // Only `shared` references to an externally-owned worktree; never clean it here.
                continue;
            }
            let group_key = git::normalize_workdir_key(&group.workdir);
            let group_label = group.member_labels.join("、");
            let branch_hint = group.branch_name.as_deref().unwrap_or("worktree");

            let Ok(Some(project)) = self.db.get_project(&group.project_id) else {
                preserved_members.push(format!("{} ({})", group_label, branch_hint));
                continue;
            };

            // Pre-evaluate cleanup safety (including optional remote PR merge check) OUTSIDE
            // `project_git_lock` so network `gh` calls never stall concurrent git operations.
            let prechecked_safety = git::evaluate_worktree_cleanup_safety(
                &project.path,
                &group.workdir,
                group.branch_name.as_deref(),
                group.base_branch.as_deref(),
                group.pr_url.as_deref(),
                false,
            );

            // Hold project_git_lock across active-ref check, TOCTOU safety re-check, and cleanup
            // so no concurrent task dispatch/edit can race with worktree removal.
            let git_lock = self.project_git_locks.get(&group.project_id);
            let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());

            let project_tasks = self
                .db
                .list_tasks_for_project(&group.project_id)
                .unwrap_or_default();
            let any_active_in_wt = project_tasks
                .iter()
                .any(|t| git::normalize_workdir_key(&t.workdir) == group_key && t.is_live());
            let any_external_ref = project_tasks.iter().any(|t| {
                !team_member_ids.contains(&t.id)
                    && git::normalize_workdir_key(&t.workdir) == group_key
            });

            if any_active_in_wt || any_external_ref {
                preserved_members.push(format!("{} ({})", group_label, branch_hint));
                continue;
            }

            let locally_unmerged =
                git::worktree_has_unmerged_changes(&group.workdir, group.base_branch.as_deref());
            let safe_via_merged_pr = if locally_unmerged {
                prechecked_safety.safe
                    && prechecked_safety.safe_reason
                        == Some(crate::models::WorktreeCleanupSafeReason::PrMerged)
                    && !git::is_dirty(&group.workdir)
                    && prechecked_safety
                        .verified_head_sha
                        .as_deref()
                        .is_some_and(|expected_head| {
                            git::head_commit_sha(std::path::Path::new(&group.workdir))
                                .ok()
                                .as_deref()
                                == Some(expected_head)
                        })
            } else {
                true
            };
            if locally_unmerged && !safe_via_merged_pr {
                preserved_members.push(format!("{} ({})", group_label, branch_hint));
                continue;
            }

            match git::cleanup_worktree(
                &project.path,
                &group.workdir,
                group.branch_name.as_deref(),
                true,
            ) {
                Ok(msg) => {
                    for tid in &group.member_ids {
                        let next_iso = if group.owner_task_ids.contains(tid) {
                            crate::models::ISOLATION_WORKTREE_CLEANED
                        } else {
                            crate::models::ISOLATION_DIRECT
                        };
                        let _ = self.db.update_task_workdir_and_isolation(
                            tid,
                            next_iso,
                            &project.path,
                            group.base_branch.as_deref(),
                        );
                        let _ = self.db.clear_task_conversation_id(tid);
                        if group.owner_task_ids.contains(tid) {
                            let _ = self.db.update_task_diff_stats(tid, 0, 0, 0);
                        }
                        let _ = self
                            .db
                            .append_task_event(tid, "cleanup", None, None, &msg);
                        cleaned_task_ids.insert(tid.clone());
                    }
                    cleaned_members.push(group_label);
                }
                Err(e) => {
                    logging::warn(
                        "team-disband",
                        &format!("解散小队自动清理 Worktree {} 失败: {}", group.workdir, e),
                    );
                    preserved_members.push(format!("{} ({})", group_label, branch_hint));
                }
            }
        }

        // Archive non-error members cleanly while retaining error members for inspection.
        for m in &members {
            if !error_member_ids.contains(&m.id) && !m.has_status(TaskStatus::Archived) {
                let step = if cleaned_task_ids.contains(&m.id) {
                    "已清理 Worktree 并归档"
                } else {
                    "小队已解散并归档"
                };
                let _ = self.db.update_task_status_if(
                    &m.id,
                    TaskStatus::DISBAND_ARCHIVE_STATUS_STRS,
                    TaskStatus::Archived.as_str(),
                    Some(step),
                    None,
                    None,
                    None,
                );
            }
        }

        self.db
            .update_team_status(team_id, TeamStatus::Disbanded.as_str())?;

        let mut note_parts = vec!["小队已解散，所有活跃成员已停止。".to_string()];
        if !cleaned_members.is_empty() {
            note_parts.push(format!(
                "已自动清理无改动的临时 Worktree：{}。",
                cleaned_members.join("、")
            ));
        }
        if !preserved_members.is_empty() {
            note_parts.push(format!(
                "⚠ 以下成员仍有未合并的代码改动，已保留其 Worktree，请点开成员详情先验收/合并：{}。",
                preserved_members.join("、")
            ));
        }
        let _ = self.db.append_team_message(
            team_id,
            None,
            "system",
            &[],
            &note_parts.join("\n"),
            "",
        );
        self.task_service.emit_tasks_changed();
        self.emit_teams_changed();
        self.db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("读取解散后的小队失败"))
    }

    /// Resumes a paused/interrupted team by reactivating `teams.status` -> `active`
    /// and continuing any `stopped` / `error` members (or the first `standby` member
    /// when none are stopped/error).
    pub fn resume_team(&self, team_id: &str) -> Result<TeamDetail> {
        let targets = {
            let t_lock = self.team_locks.get(team_id);
            let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

            let team = self
                .db
                .get_team(team_id)?
                .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
            if team.is_disbanded() {
                return Err(anyhow!("该小队已解散，无法恢复"));
            }

            let members = self.db.list_tasks_for_team(team_id)?;
            if members.is_empty() {
                return Err(anyhow!("该小队没有可恢复的成员"));
            }

            let mut targets: Vec<Task> = members
                .iter()
                .filter(|m| m.status_enum().is_some_and(TaskStatus::is_stopped_or_error))
                .cloned()
                .collect();
            if targets.is_empty() {
                if let Some(first_standby) =
                    members.iter().find(|m| m.has_status(TaskStatus::Standby))
                {
                    targets.push(first_standby.clone());
                }
            }
            if targets.is_empty() {
                return Err(anyhow!("该小队当前没有暂停或待恢复的成员"));
            }

            if !team.is_active()
                && !self.db.update_team_status_if(
                    team_id,
                    &team.status,
                    TeamStatus::Active.as_str(),
                )?
            {
                return Err(anyhow!("小队状态已发生变化，无法恢复"));
            }

            let resumed_names: Vec<String> = targets
                .iter()
                .map(|m| {
                    if m.member_name.trim().is_empty() {
                        m.id.chars().take(6).collect()
                    } else {
                        format!("@{}", m.member_name)
                    }
                })
                .collect();
            let _ = self.db.append_team_message(
                team_id,
                None,
                "system",
                &[],
                &format!("已恢复小队协作，正在续跑成员：{}", resumed_names.join("、")),
                "",
            );
            targets
        };

        let mut first_err: Option<anyhow::Error> = None;
        let mut resumed_any = false;
        for member in &targets {
            let prompt = if member.has_status(TaskStatus::Standby) {
                "请开始执行你在小队中的分工，完成后按小队协作规范通过留言板汇报结果。".to_string()
            } else {
                "上次运行被中断，请从断点继续完成你在小队中的分工，完成后按小队协作规范汇报结果。"
                    .to_string()
            };
            match self.task_service.send_to_task(&member.id, prompt, None, None, None, false, vec![]) {
                Ok(_) => resumed_any = true,
                Err(e) => {
                    logging::warn(
                        "team",
                        &format!("恢复小队 {} 成员 {} 失败: {}", team_id, member.id, e),
                    );
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }

        if !resumed_any {
            let t_lock = self.team_locks.get(team_id);
            let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = self.db.update_team_status_if(
                team_id,
                TeamStatus::Active.as_str(),
                TeamStatus::Paused.as_str(),
            );
            self.emit_teams_changed();
            return Err(first_err.unwrap_or_else(|| anyhow!("恢复小队成员失败")));
        }

        self.task_service.emit_tasks_changed();
        self.emit_teams_changed();
        self.get_team_detail(team_id)
    }

    /// Reconciles an active team's lifecycle after any member reaches a terminal state
    /// (`done | error | stopped`):
    /// - If any member is still active (`running | queued | waiting_input`), keeps `active`.
    /// - If any member still has unconsumed `@mentions` on the board, keeps `active`.
    /// - If un-woken `standby` members remain with no `error`/`stopped` members and at least one
    ///   upstream writable member reached `done` (with code diff or non-empty summary), attempts a
    ///   bounded deterministic system handoff (`try_increment_team_handoff_rounds`), releasing
    ///   `team_lock` before waking the standby member(s) so the team stays `active`.
    /// - Otherwise all members have settled:
    ///   - ALL members finished cleanly (`done | archived`, with zero `error`, `stopped`, or un-woken `standby`) -> `completed`
    ///   - Any member in `error`, `stopped`, or still un-woken in `standby` -> `paused`
    ///   - Emits ONE consolidated phase report to Master chat + ONE desktop notification.
    pub fn reconcile_team_lifecycle(
        &self,
        team_id: &str,
        delivery_runtime: Arc<dyn DeliveryRuntime>,
    ) {
        enum TeamPostAction {
            WakeStandby(Vec<Task>),
            CompletedGovernance {
                team: Team,
                members: Vec<Task>,
                base_detail: String,
            },
            None,
        }

        let mut _team_settlement_guard = None;
        let post_action: TeamPostAction = {
            let t_lock = self.team_locks.get(team_id);
            let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

            let Ok(Some(team)) = self.db.get_team(team_id) else {
                return;
            };
            if !team.is_active() {
                return;
            }
            let Ok(members) = self.db.list_tasks_for_team(team_id) else {
                return;
            };
            if members.is_empty() {
                return;
            }

            let any_active = members.iter().any(Task::is_live);
            if any_active {
                return;
            }

            // Check if any member still has an unconsumed `@mention` waiting to be processed
            for m in &members {
                if m.member_name.is_empty() || m.has_status(TaskStatus::Error) {
                    continue;
                }
                let cursor = self.db.get_task_last_read_team_seq(&m.id).unwrap_or(0);
                if let Ok(unread) = self.db.list_team_messages(team_id, Some(cursor), 50) {
                    let has_mention = unread.iter().any(|msg| {
                        msg.sender_task_id.as_deref() != Some(m.id.as_str())
                            && (msg.mentions.iter().any(|x| x.eq_ignore_ascii_case("all"))
                                || msg
                                    .mentions
                                    .iter()
                                    .any(|x| x.eq_ignore_ascii_case(&m.member_name)))
                    });
                    if has_mention {
                        return;
                    }
                }
            }

            let error_members: Vec<&Task> = members
                .iter()
                .filter(|m| m.has_status(TaskStatus::Error))
                .collect();
            let standby_members: Vec<&Task> = members
                .iter()
                .filter(|m| m.has_status(TaskStatus::Standby))
                .collect();
            let stopped_members: Vec<&Task> = members
                .iter()
                .filter(|m| m.has_status(TaskStatus::Stopped))
                .collect();

            // Deterministic self-healing: when no member errored or stopped, un-woken `standby`
            // members exist (e.g., coder forgot to `@reviewer`), and at least one upstream writable
            // member completed with diff changes or a non-empty summary, auto-post a clean system
            // handoff message bounded by `max_handoff_rounds` and wake standby member(s) after
            // releasing `team_lock`.
            if error_members.is_empty()
                && stopped_members.is_empty()
                && !standby_members.is_empty()
            {
                let done_writable: Vec<&Task> = members
                    .iter()
                    .filter(|m| {
                        m.has_status(TaskStatus::Done)
                            && m.tracks_code_diff()
                            && (m.diff_files_count > 0
                                || m.diff_additions > 0
                                || m.diff_deletions > 0
                                || m.final_summary
                                    .as_deref()
                                    .map(str::trim)
                                    .is_some_and(|s| !s.is_empty()))
                    })
                    .collect();

                if !done_writable.is_empty() {
                    if let Ok(Some((round_used, max_rounds))) =
                        self.db.try_increment_team_handoff_rounds(team_id)
                    {
                        let mention_names: Vec<String> = standby_members
                            .iter()
                            .filter(|m| !m.member_name.trim().is_empty())
                            .map(|m| m.member_name.clone())
                            .collect();
                        let standby_tags: Vec<String> = standby_members
                            .iter()
                            .map(|m| {
                                if m.member_name.trim().is_empty() {
                                    m.title.clone()
                                } else {
                                    format!("@{}", m.member_name)
                                }
                            })
                            .collect();
                        let upstream_notes: Vec<String> = done_writable
                            .iter()
                            .map(|m| {
                                let name = if m.member_name.trim().is_empty() {
                                    m.title.as_str()
                                } else {
                                    m.member_name.as_str()
                                };
                                let summary_line = m
                                    .final_summary
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .and_then(|s| s.lines().next())
                                    .unwrap_or("已完成编码改动");
                                let truncated: String = summary_line.chars().take(160).collect();
                                format!(
                                    "- @{}（{} 文件 +{} -{}）：{}",
                                    name,
                                    m.diff_files_count,
                                    m.diff_additions,
                                    m.diff_deletions,
                                    truncated
                                )
                            })
                            .collect();
                        let handoff_text = format!(
                            "系统自动补发交接（第 {}/{} 轮）：上游可写成员已完成，请 {} 接手执行审查/后续分工。\n\n上游产出：\n{}",
                            round_used,
                            max_rounds,
                            standby_tags.join("、"),
                            upstream_notes.join("\n")
                        );
                        let _ = self.db.append_team_message(
                            team_id,
                            None,
                            "system",
                            &mention_names,
                            &handoff_text,
                            "",
                        );
                        let _ = self.db.record_audit_log(
                            None,
                            "team_auto_handoff",
                            team_id,
                            "woken",
                            &format!(
                                "round={}/{} targets={}",
                                round_used,
                                max_rounds,
                                standby_tags.join(",")
                            ),
                        );
                        let targets: Vec<Task> =
                            standby_members.into_iter().cloned().collect();
                        TeamPostAction::WakeStandby(targets)
                    } else {
                        // `max_handoff_rounds` exhausted -> fall through cleanly to `paused` below.
                        let is_fully_completed = false;
                        let next_status = TeamStatus::Paused;
                        if !self
                            .db
                            .update_team_status_if(
                                team_id,
                                TeamStatus::Active.as_str(),
                                next_status.as_str(),
                            )
                            .unwrap_or(false)
                        {
                            return;
                        }
                        self.finalize_reconciled_team_locked(
                            &team,
                            &members,
                            &error_members,
                            &standby_members,
                            &stopped_members,
                            is_fully_completed,
                        );
                        TeamPostAction::None
                    }
                } else {
                    let is_fully_completed = false;
                    let next_status = TeamStatus::Paused;
                    if !self
                        .db
                        .update_team_status_if(
                            team_id,
                            TeamStatus::Active.as_str(),
                            next_status.as_str(),
                        )
                        .unwrap_or(false)
                    {
                        return;
                    }
                    self.finalize_reconciled_team_locked(
                        &team,
                        &members,
                        &error_members,
                        &standby_members,
                        &stopped_members,
                        is_fully_completed,
                    );
                    TeamPostAction::None
                }
            } else {
                let is_fully_completed = error_members.is_empty()
                    && standby_members.is_empty()
                    && stopped_members.is_empty();
                let next_status = if is_fully_completed {
                    TeamStatus::Completed
                } else {
                    TeamStatus::Paused
                };

                if is_fully_completed {
                    _team_settlement_guard = Some(
                        self.continuation
                            .guard_settlement_in_flight(&format!("team:{}", team_id)),
                    );
                }

                // Atomic CAS (`WHERE status = 'active'`) guarantees at-most-once phase convergence & callback.
                if !self
                    .db
                    .update_team_status_if(
                        team_id,
                        TeamStatus::Active.as_str(),
                        next_status.as_str(),
                    )
                    .unwrap_or(false)
                {
                    return;
                }
                let maybe_completed_detail = self.finalize_reconciled_team_locked(
                    &team,
                    &members,
                    &error_members,
                    &standby_members,
                    &stopped_members,
                    is_fully_completed,
                );
                if let Some(base_detail) = maybe_completed_detail {
                    TeamPostAction::CompletedGovernance {
                        team,
                        members,
                        base_detail,
                    }
                } else {
                    TeamPostAction::None
                }
            }
        };

        // Run follow-up actions AFTER releasing `team_lock` to avoid lock ordering deadlocks.
        match post_action {
            TeamPostAction::WakeStandby(targets) => {
                for target in targets {
                    self.wake_team_member_with_unread(team_id, &target);
                }
                self.emit_teams_changed();
            }
            TeamPostAction::CompletedGovernance {
                team,
                members,
                base_detail,
            } => {
                self.continuation_service
                    .spawn_team_post_completion_governance_and_notify(
                        delivery_runtime,
                        team,
                        members,
                        base_detail,
                    );
            }
            TeamPostAction::None => {}
        }
    }

    /// Persists the board summary and sends the desktop notification under `team_lock`.
    /// - For `paused` teams: immediately enqueues a `team_paused` callback event.
    /// - For `completed` teams: returns `Some(base_detail)` so the caller runs non-blocking
    ///   post-completion verification/delivery governance AFTER releasing `team_lock`.
    fn finalize_reconciled_team_locked(
        &self,
        team: &Team,
        members: &[Task],
        error_members: &[&Task],
        standby_members: &[&Task],
        stopped_members: &[&Task],
        is_fully_completed: bool,
    ) -> Option<String> {
        let team_id = team.id.as_str();
        let member_digest: Vec<String> = members
            .iter()
            .map(|m| {
                let name = if m.member_name.is_empty() {
                    m.title.as_str()
                } else {
                    m.member_name.as_str()
                };
                let brief = m
                    .error_message
                    .as_deref()
                    .or(m.final_summary.as_deref())
                    .unwrap_or(&m.latest_step_text)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(120)
                    .collect::<String>();
                format!(
                    "- @{} ({} · {} · +{} -{}): {}",
                    name, m.provider, m.status, m.diff_additions, m.diff_deletions, brief
                )
            })
            .collect();

        let latest_board_msg = self
            .db
            .list_team_messages(team_id, None, 20)
            .ok()
            .and_then(|msgs| {
                msgs.into_iter()
                    .rev()
                    .find(|m| m.sender_name != "system")
            });

        let join_names = |list: &[&Task]| -> String {
            list.iter()
                .map(|m| {
                    if m.member_name.is_empty() {
                        m.title.clone()
                    } else {
                        format!("@{}", m.member_name)
                    }
                })
                .collect::<Vec<_>>()
                .join("、")
        };

        let (board_note, notify_title, notify_body, phase_label) = if !error_members.is_empty() {
            let names = join_names(error_members);
            let note = format!(
                "本轮协作已暂停：成员 {} 执行出错。请检查报错详情，或在留言板中 @成员 继续协作。",
                names
            );
            (
                note.clone(),
                format!("⚠ 小队暂停（有成员出错）· {}", team.title),
                note,
                "已暂停（有成员报错）",
            )
        } else if !standby_members.is_empty() {
            let names = join_names(standby_members);
            let note = format!(
                "本轮协作已暂停：待命成员 {} 尚未被唤醒交接（协作未闭环）。可在留言板中 @成员 手动唤醒继续。",
                names
            );
            (
                note.clone(),
                format!("⏸ 小队暂停（待命成员未交接）· {}", team.title),
                note,
                "已暂停（存在待命成员未被唤醒交接）",
            )
        } else if !stopped_members.is_empty() {
            let names = join_names(stopped_members);
            let note = format!(
                "本轮协作已暂停：成员 {} 已中止。如需继续，可在留言板中 @成员 恢复。",
                names
            );
            (
                note.clone(),
                format!("⏸ 小队暂停（成员已中止）· {}", team.title),
                note,
                "已暂停（有成员被中止）",
            )
        } else {
            (
                "本轮小队协作已全部完成。如需继续，可直接在留言板中 @成员 随时唤醒。".to_string(),
                format!("✓ 小队协作已完成 · {}", team.title),
                "所有成员均已收敛，点击小队面板查看留言板结论。".to_string(),
                "已完成",
            )
        };

        let _ = self
            .db
            .append_team_message(team_id, None, "system", &[], &board_note, "");
        self.emit_teams_changed();

        send_native_notification_if_enabled(
            &self.db,
            self.host.as_ref(),
            &notify_title,
            &notify_body,
        );

        let mut detail = format!(
            "小队「{}」(team_id: {}) 阶段状态：{}\n目标：{}\n成员汇总：\n{}",
            team.title,
            team.id,
            phase_label,
            if team.goal.is_empty() {
                team.title.as_str()
            } else {
                team.goal.as_str()
            },
            member_digest.join("\n")
        );
        if let Some(msg) = latest_board_msg {
            let snippet: String = msg.content.chars().take(480).collect();
            detail.push_str(&format!("\n\n最新留言（@{}）：\n{}", msg.sender_name, snippet));
        }

        if is_fully_completed {
            return Some(detail);
        }

        let primary_project_id = members
            .iter()
            .find(|m| !m.project_id.trim().is_empty())
            .map(|m| m.project_id.clone());
        let linked_wf = members
            .iter()
            .find(|m| m.workflow_run_id.is_some())
            .map(|m| (m.workflow_run_id.clone(), m.workflow_step_id.clone()));

        let mut ev = SystemCallbackEvent::new(
            format!("team:{}", team.id),
            "协作小队",
            team.title.clone(),
            "team_paused",
            detail,
        )
        .with_team_id(team.id.clone());
        if let Some(pid) = primary_project_id {
            ev = ev.with_project_id(pid);
        }
        if let Some((wf_run, wf_step)) = linked_wf {
            ev = ev.with_workflow(wf_run, wf_step);
        }
        let _ = self.system_callback_tx.send(CallbackSignal::Event(ev));
        None
    }

    /// Called when a team member finishes a turn (`WorkerEvent::Done`):
    /// if teammates posted `@mentions` addressed to this member while it was busy,
    /// automatically wake it once (subject to the team's fuse) so no handoff is ever dropped.
    pub fn check_pending_team_mentions_on_idle(&self, task_id: &str) {
        let Ok(Some(task)) = self.db.get_task(task_id) else {
            return;
        };
        let Some(ref team_id) = task.team_id else {
            return;
        };
        if task.member_name.is_empty() {
            return;
        }

        let should_wake = {
            let t_lock = self.team_locks.get(team_id);
            let _team_guard = t_lock.lock().unwrap_or_else(|e| e.into_inner());

            let Ok(Some(team)) = self.db.get_team(team_id) else {
                return;
            };
            if !team.is_active() {
                return;
            }

            let cursor = self
                .db
                .get_task_last_read_team_seq(&task.id)
                .unwrap_or(0);
            let Ok(unread) = self.db.list_team_messages(team_id, Some(cursor), 50) else {
                return;
            };
            let has_mention_for_me = unread.iter().any(|m| {
                m.sender_task_id.as_deref() != Some(task.id.as_str())
                    && (m.mentions.iter().any(|x| x.eq_ignore_ascii_case("all"))
                        || m.mentions
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(&task.member_name)))
            });
            if !has_mention_for_me {
                return;
            }

            match self.db.try_increment_team_handoff_rounds(team_id) {
                Ok(Some(_)) => true,
                Ok(None) => {
                    if self
                        .db
                        .update_team_status_if(
                            team_id,
                            TeamStatus::Active.as_str(),
                            TeamStatus::Paused.as_str(),
                        )
                        .unwrap_or(false)
                    {
                        let _ = self.db.append_team_message(
                            team_id,
                            None,
                            "system",
                            &["user".to_string()],
                            &format!(
                                "已达到小队自动互唤轮次上限（{}/{}），暂不继续自动唤醒 @{}。请在团队留言板确认后继续。",
                                team.max_handoff_rounds, team.max_handoff_rounds, task.member_name
                            ),
                            "",
                        );
                    }
                    false
                }
                Err(_) => false,
            }
        };

        if should_wake {
            self.wake_team_member_with_unread(team_id, &task);
        }
        self.emit_teams_changed();
    }

    fn wake_team_member_with_unread(&self, team_id: &str, target: &Task) {
        let cursor = self
            .db
            .get_task_last_read_team_seq(&target.id)
            .unwrap_or(0);
        let unread = self
            .db
            .list_team_messages(team_id, Some(cursor), 40)
            .unwrap_or_default();
        if unread.is_empty() {
            return;
        }
        let max_seq = unread.iter().map(|m| m.seq).max().unwrap_or(cursor);
        let _ = self.db.update_task_last_read_team_seq(&target.id, max_seq);

        let mut lines = Vec::with_capacity(unread.len());
        let mut clean_blocks = Vec::with_capacity(unread.len());
        let mut seen_att_ids = HashSet::new();
        let mut unread_att_ids: Vec<String> = Vec::new();
        for m in &unread {
            let mut block = format!("[#{} @{}]: {}", m.seq, m.sender_name, m.content);
            let mut clean = format!("**@{}** (#{})\n\n{}", m.sender_name, m.seq, m.content);
            if !m.artifact_summary.trim().is_empty() {
                block.push_str(&format!("\n  [附带改动摘要]\n  {}", m.artifact_summary));
                clean.push_str(&format!("\n\n> 改动摘要：{}", m.artifact_summary));
            }
            if !m.attachments.is_empty() {
                for att in &m.attachments {
                    if seen_att_ids.insert(att.id.clone()) {
                        unread_att_ids.push(att.id.clone());
                    }
                }
            }
            lines.push(block);
            clean_blocks.push(clean);
        }
        unread_att_ids.truncate(crate::attachments::MAX_ATTACHMENTS_PER_MESSAGE);

        let clean_board_markdown = clean_blocks.join("\n\n---\n\n");
        let wake_result = if !unread_att_ids.is_empty() {
            // Forward unread board image attachments via `send_to_task` so the woken
            // worker CLI actually receives the images and `task_events` persists clean
            // Markdown without XML wrappers (AGENTS.md §1.3).
            let handoff_message = format!(
                "收到团队留言板 @{} 唤醒（附带 {} 张图片）：\n\n{}\n\n请结合附带的图片与你的职责处理上述请求；处理完毕后请通过团队留言板向相关队友或 @user 汇报结果。",
                target.member_name,
                unread_att_ids.len(),
                clean_board_markdown
            );
            self.task_service.send_to_task(
                &target.id,
                handoff_message,
                None,
                None,
                None,
                false,
                unread_att_ids,
            )
        } else {
            let wake_prompt = format!(
                "<TEAM_BOARD_UPDATE>\n\
队友在团队留言板中 @了你（@{}），以下是未读消息：\n\n\
{}\n\n\
请结合你的职责处理上述请求；处理完毕后请调用 `team_post` 向相关队友或 `@user` 汇报结果（如有代码改动请传 `include_diff: true`）。\n\
</TEAM_BOARD_UPDATE>",
                target.member_name,
                lines.join("\n\n")
            );
            self.task_service
                .wake_task_for_team_handoff(&target.id, clean_board_markdown, wake_prompt)
        };

        if let Err(e) = wake_result {
            logging::warn(
                "team-wakeup",
                &format!("唤醒小队成员 @{} ({}) 失败: {}", target.member_name, target.id, e),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator::Orchestrator;

    #[test]
    fn test_sanitize_member_name() {
        assert_eq!(sanitize_member_name("Backend Codex"), "backend-codex");
        assert_eq!(sanitize_member_name("  @Reviewer_Claude! "), "reviewer_claude");
        assert_eq!(sanitize_member_name("   "), "member");
    }

    #[test]
    fn test_extract_mentions_matches_members_and_ignores_emails() {
        let members = vec![
            "backend-codex".to_string(),
            "reviewer-claude".to_string(),
            "frontend-agy".to_string(),
        ];
        let found = extract_mentions(
            "请 @Reviewer-Claude 审一下 diff，发邮件到 dev@backend-codex.com 不算，顺便 @all 知悉",
            &["frontend-agy".to_string()],
            &members,
        );
        assert_eq!(
            found,
            vec![
                "frontend-agy".to_string(),
                "reviewer-claude".to_string(),
                "all".to_string()
            ]
        );
    }

    #[test]
    fn test_derive_team_mcp_url() {
        let expected_tok =
            crate::mcp::derive_team_worker_token("team-sign-secret", "team-1", "task-2");
        let derived = derive_team_mcp_url(
            "http://127.0.0.1:54321/mcp/master-secret",
            "team-sign-secret",
            "team-1",
            "task-2",
        )
        .unwrap();
        assert_eq!(
            derived,
            format!("http://127.0.0.1:54321/mcp/team/{}/team-1/task-2", expected_tok)
        );
        assert!(!derived.contains("master-secret"));
        assert!(!derived.contains("team-sign-secret"));

        // Different task or team yields a different derived token
        let derived_other_task = derive_team_mcp_url(
            "http://127.0.0.1:54321/mcp/master-secret",
            "team-sign-secret",
            "team-1",
            "task-3",
        )
        .unwrap();
        assert_ne!(derived, derived_other_task);

        assert_eq!(derive_team_mcp_url("", "team-sign-secret", "team-1", "task-2"), None);
        assert_eq!(
            derive_team_mcp_url("http://127.0.0.1:54321/mcp/master-secret", "", "team-1", "task-2"),
            None
        );
    }

    #[tokio::test]
    async fn test_headless_orchestrator_reconciles_team_lifecycle_without_tauri() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use std::sync::{Arc, Mutex};

        struct RecordingHost(Arc<Mutex<Vec<String>>>);
        impl HostBridge for RecordingHost {
            fn emit_event(&self, event: &str, _payload: serde_json::Value) {
                self.0.lock().unwrap().push(event.to_string());
            }
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let tmp = std::env::temp_dir().join(format!("agent-teams-test-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let events = Arc::new(Mutex::new(Vec::new()));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(RecordingHost(Arc::clone(&events))),
            tokio::runtime::Handle::current(),
        );

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&crate::models::Project {
            id: "p1".into(),
            name: "demo".into(),
            path: "/tmp".into(),
            description: String::new(),
            default_mode: "accept-edits".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        let team = Team {
            id: "team-lifecycle-1".into(),
            title: "核查小队".into(),
            goal: "核查脚本".into(),
            status: "active".into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        let mk_member = |id: &str, name: &str, status: &str, iso: &str| Task {
            id: id.into(),
            project_id: "p1".into(),
            project_name: "demo".into(),
            title: "核查脚本".into(),
            prompt: "check".into(),
            status: status.into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "test-noop".into(),
            isolation_type: iso.into(),
            workdir: "/tmp".into(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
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
            team_id: Some("team-lifecycle-1".into()),
            member_name: name.into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&mk_member("m1", "reader-agy", "done", "direct")).unwrap();
        db.insert_task(&mk_member("m2", "reviewer-claude", "standby", "shared")).unwrap();

        // Un-woken `standby` member means handoff did not close the loop -> `paused`
        orch.reconcile_team_lifecycle("team-lifecycle-1");
        assert_eq!(
            db.get_team("team-lifecycle-1").unwrap().unwrap().status,
            "paused"
        );
        assert!(events.lock().unwrap().iter().any(|e| e == "teams-updated"));

        // Once all members have actually completed (`done`), team converges to `completed`
        db.update_team_status("team-lifecycle-1", "active").unwrap();
        db.update_task_status("m2", "done", None, Some("reviewed"), None, None)
            .unwrap();
        orch.reconcile_team_lifecycle("team-lifecycle-1");
        assert_eq!(
            db.get_team("team-lifecycle-1").unwrap().unwrap().status,
            "completed"
        );

        // Reactivate via user @mention from `completed` back to `active`
        let resumed_msg = orch
            .post_team_message(
                "team-lifecycle-1",
                None,
                "user",
                &[],
                "@reader-agy 请再复核一次",
                false,
                &[],
            )
            .unwrap();
        assert_eq!(resumed_msg.mentions, vec!["reader-agy".to_string()]);
        assert_eq!(
            db.get_team("team-lifecycle-1").unwrap().unwrap().status,
            "active"
        );

        // Verify stopped member converges to `paused`
        db.update_task_status("m1", "stopped", None, None, None, None)
            .unwrap();
        orch.reconcile_team_lifecycle("team-lifecycle-1");
        assert_eq!(
            db.get_team("team-lifecycle-1").unwrap().unwrap().status,
            "paused"
        );

        // Verify error member converges to `paused`, then Master @mention reactivates
        db.update_team_status("team-lifecycle-1", "active").unwrap();
        db.update_task_status("m1", "done", None, None, None, None)
            .unwrap();
        db.update_task_status("m2", "error", None, None, Some("boom"), None)
            .unwrap();
        orch.reconcile_team_lifecycle("team-lifecycle-1");
        assert_eq!(
            db.get_team("team-lifecycle-1").unwrap().unwrap().status,
            "paused"
        );

        let master_resume = orch
            .post_team_message(
                "team-lifecycle-1",
                None,
                "master",
                &[],
                "@reviewer-claude 重试核查",
                false,
                &[],
            )
            .unwrap();
        assert_eq!(master_resume.mentions, vec!["reviewer-claude".to_string()]);
        assert_eq!(
            db.get_team("team-lifecycle-1").unwrap().unwrap().status,
            "active"
        );

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_disband_team_stops_all_members_and_preserves_shared_dirty_worktree() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use std::path::Path;
        use std::process::Command;
        use std::sync::Arc;
        use tokio::sync::oneshot;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = std::env::temp_dir().join(format!("agent-teams-disband-repo-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let db_path = repo_dir.join("test.db");
        let db = Arc::new(Database::open(db_path).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let dirty_wt = git::prepare_workdir_in_root(
            &repo_str,
            "disband-demo",
            "aaaa1111-shared",
            "shared dirty worktree",
            "worktree",
            0,
            None,
            orch.worktrees_root(),
        )
        .unwrap();
        let clean_wt = git::prepare_workdir_in_root(
            &repo_str,
            "disband-demo",
            "bbbb2222-clean",
            "clean worktree",
            "worktree",
            1,
            None,
            orch.worktrees_root(),
        )
        .unwrap();

        // Dirty the shared worktree
        let dirty_file = Path::new(&dirty_wt.workdir).join("wip.rs");
        std::fs::write(&dirty_file, "pub fn wip() {}\n").unwrap();

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&crate::models::Project {
            id: "proj-disband".into(),
            name: "disband-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let team = Team {
            id: "team-disband-1".into(),
            title: "解散安全验证小队".into(),
            goal: "验证共享脏 worktree 保护".into(),
            status: "active".into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        let mk_task = |id: &str, name: &str, status: &str, iso: &str, wd: &str, br: Option<&str>| Task {
            id: id.into(),
            project_id: "proj-disband".into(),
            project_name: "disband-demo".into(),
            title: name.into(),
            prompt: "work".into(),
            status: status.into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: iso.into(),
            workdir: wd.into(),
            branch_name: br.map(str::to_string),
            base_branch: Some("main".into()),
            pr_url: None,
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
            team_id: Some("team-disband-1".into()),
            member_name: name.into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };

        // Member 1 owns dirty_wt (`worktree`), Member 2 shares dirty_wt (`shared`) and is still running!
        db.insert_task(&mk_task(
            "m-owner",
            "dev-codex",
            "running",
            "worktree",
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
        ))
        .unwrap();
        db.insert_task(&mk_task(
            "m-shared",
            "reviewer-claude",
            "running",
            "shared",
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
        ))
        .unwrap();
        // Member 3 owns a clean worktree (`worktree`) and is running
        db.insert_task(&mk_task(
            "m-clean",
            "helper-agy",
            "running",
            "worktree",
            &clean_wt.workdir,
            clean_wt.branch_name.as_deref(),
        ))
        .unwrap();

        // Register active worker runs & scheduler slots for all three members
        let (tx1, mut rx1) = oneshot::channel();
        let (tx2, mut rx2) = oneshot::channel();
        let (tx3, mut rx3) = oneshot::channel();
        let r1 = orch.workers.start_new_run("m-owner".into(), tx1);
        let r2 = orch.workers.start_new_run("m-shared".into(), tx2);
        let r3 = orch.workers.start_new_run("m-clean".into(), tx3);
        orch.scheduler.mark_running("m-owner", "proj-disband");
        orch.scheduler.mark_running("m-shared", "proj-disband");
        orch.scheduler.mark_running("m-clean", "proj-disband");

        let disbanded = orch.disband_team("team-disband-1").unwrap();
        assert_eq!(disbanded.status, "disbanded");

        // Phase 1 guarantees ALL active members were stopped, detached, and scheduler slots released
        assert!(rx1.try_recv().is_ok(), "m-owner cancel_tx must have fired");
        assert!(rx2.try_recv().is_ok(), "m-shared cancel_tx must have fired");
        assert!(rx3.try_recv().is_ok(), "m-clean cancel_tx must have fired");
        assert!(!orch.workers.is_current_run("m-owner", r1));
        assert!(!orch.workers.is_current_run("m-shared", r2));
        assert!(!orch.workers.is_current_run("m-clean", r3));
        assert_eq!(orch.scheduler.snapshot().running_count, 0);

        // Phase 2 guarantees shared dirty worktree is preserved intact while clean worktree is removed
        assert!(
            dirty_file.exists(),
            "shared dirty worktree must be preserved on disband"
        );
        assert!(
            !Path::new(&clean_wt.workdir).exists(),
            "clean worktree must be auto-cleaned on disband"
        );

        let m_owner_after = db.get_task("m-owner").unwrap().unwrap();
        let m_shared_after = db.get_task("m-shared").unwrap().unwrap();
        let m_clean_after = db.get_task("m-clean").unwrap().unwrap();
        assert_eq!(m_owner_after.status, "archived");
        assert_eq!(m_shared_after.status, "archived");
        assert_eq!(m_clean_after.status, "archived");
        assert_eq!(
            m_clean_after.isolation_type,
            crate::models::ISOLATION_WORKTREE_CLEANED
        );
        assert_eq!(m_owner_after.isolation_type, "worktree");

        let msgs = db.list_team_messages("team-disband-1", None, 20).unwrap();
        let last_msg = &msgs.last().unwrap().content;
        assert!(last_msg.contains("@helper-agy"));
        assert!(last_msg.contains("@dev-codex"));
        assert!(last_msg.contains("@reviewer-claude"));

        let _ = git::cleanup_worktree(
            &repo_str,
            &dirty_wt.workdir,
            dirty_wt.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&repo_dir);
    }

    #[tokio::test]
    async fn test_post_team_message_persists_and_forwards_attachments() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::Attachment;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let tmp_dir = std::env::temp_dir().join(format!("agent-teams-att-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let db = Arc::new(Database::open(tmp_dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&crate::models::Project {
            id: "proj-att".into(),
            name: "demo".into(),
            path: tmp_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "accept-edits".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let team = Team {
            id: "team-att-1".into(),
            title: "图片协作小队".into(),
            goal: "核对设计稿截图".into(),
            status: "active".into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        };
        db.insert_team(&team).unwrap();

        let member = Task {
            id: "member-ui".into(),
            project_id: "proj-att".into(),
            project_name: "demo".into(),
            title: "UI 检查".into(),
            prompt: "检查界面".into(),
            status: "done".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "test-noop".into(),
            isolation_type: "direct".into(),
            workdir: tmp_dir.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: String::new(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("ready".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some("team-att-1".into()),
            member_name: "ui-dev".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&member).unwrap();

        let img_path = tmp_dir.join("mockup.png");
        std::fs::write(&img_path, [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).unwrap();
        let att = Attachment {
            id: "att_team_img_1".into(),
            file_name: "mockup.png".into(),
            mime_type: "image/png".into(),
            storage_path: img_path.to_string_lossy().to_string(),
            byte_size: 8,
            created_at: now,
        };
        db.insert_attachment(&att).unwrap();

        // 1. Empty text without attachments is rejected
        assert!(orch
            .post_team_message("team-att-1", None, "user", &[], "   ", false, &[])
            .is_err());

        // 2. Image-only message succeeds with clean default caption and persists attachment
        let img_only = orch
            .post_team_message(
                "team-att-1",
                None,
                "user",
                &[],
                "",
                false,
                std::slice::from_ref(&att.id),
            )
            .unwrap();
        assert!(!img_only.content.trim().is_empty());
        assert_eq!(img_only.attachments.len(), 1);
        assert_eq!(img_only.attachments[0].id, "att_team_img_1");

        // 3. Message mentioning @ui-dev with attachment persists on board AND forwards attachment to woken member via send_to_task
        let wake_msg = orch
            .post_team_message(
                "team-att-1",
                None,
                "user",
                &[],
                "@ui-dev 请核对这张截图的间距",
                false,
                std::slice::from_ref(&att.id),
            )
            .unwrap();
        assert_eq!(wake_msg.mentions, vec!["ui-dev".to_string()]);
        assert_eq!(wake_msg.attachments.len(), 1);
        assert_eq!(wake_msg.attachments[0].file_name, "mockup.png");

        // Reload from SQLite to confirm roundtrip serialization/deserialization
        let reloaded = db.list_team_messages("team-att-1", None, 10).unwrap();
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded[0].attachments.len(), 1);
        assert_eq!(reloaded[1].attachments.len(), 1);
        assert_eq!(reloaded[1].attachments[0].id, "att_team_img_1");

        // Verify woken member's task_events received the forwarded attachment cleanly (no XML wrappers)
        let member_events = db.list_task_events("member-ui", 20).unwrap();
        let followup_with_att = member_events
            .iter()
            .find(|ev| ev.event_type == "followup" && !ev.attachments.is_empty())
            .expect("woken member should have a followup event carrying the forwarded attachment");
        assert_eq!(followup_with_att.attachments.len(), 1);
        assert_eq!(followup_with_att.attachments[0].id, "att_team_img_1");
        assert!(!followup_with_att.content.contains("<TEAM_BOARD_UPDATE>"));
        assert!(followup_with_att.content.contains("请核对这张截图的间距"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_create_team_shared_workdir_awaits_owner_async_worktree_and_syncs_standby_reviewer()
    {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::{AppSettings, CreateTeamMemberInput, Project};
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use std::process::Command;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir = std::env::temp_dir().join(format!("agent-teams-team-wt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo_str)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@local"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("README.md"), "init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let aux_dir =
            std::env::temp_dir().join(format!("agent-teams-team-wt-aux-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&aux_dir).unwrap();
        let log_file = aux_dir.join("team-cli.log");
        let stub = aux_dir.join("mock-team-agy.sh");
        let body = format!(
            r#"#!/bin/sh
LOG_FILE="{}"
HAS_READY="no"
if [ -f "$PWD/init_ready.txt" ]; then
  HAS_READY="yes"
fi
printf '%s|%s\n' "$PWD" "$HAS_READY" >> "$LOG_FILE"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"team-mock-sess"}}}}\n' "$id"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
            log_file.to_string_lossy()
        );
        std::fs::write(&stub, body).unwrap();
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();

        let db = Arc::new(Database::open(aux_dir.join("test.db")).unwrap());
        let settings = AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        };
        db.save_settings(&settings).unwrap();

        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-team-wt".into(),
            name: "team-wt-demo".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: Some("sleep 0.35 && echo ok > init_ready.txt".into()),
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        let create_start = Instant::now();
        let detail = orch
            .create_team(CreateTeamInput {
                title: "异步共享工作区小队".into(),
                goal: "验证共享工作区等待与同步".into(),
                max_handoff_rounds: Some(4),
                members: vec![
                    CreateTeamMemberInput {
                        member_name: "dev".into(),
                        project: "proj-team-wt".into(),
                        title: Some("实现功能".into()),
                        prompt: "write feature".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: Some("worktree".into()),
                        share_workdir_with: None,
                        native_team: false,
                        start_immediately: true,
                        depends_on_members: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "live-peer".into(),
                        project: "proj-team-wt".into(),
                        title: Some("并行检查".into()),
                        prompt: "inspect live worktree".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: Some("dev".into()),
                        native_team: false,
                        start_immediately: true,
                        depends_on_members: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "standby-reviewer".into(),
                        project: "proj-team-wt".into(),
                        title: Some("待命审查".into()),
                        prompt: "review code".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: Some("dev".into()),
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                    },
                ],
            })
            .unwrap();
        let create_elapsed = create_start.elapsed();
        assert!(
            create_elapsed < Duration::from_millis(300),
            "create_team must return immediately without blocking on init_script (took {:?})",
            create_elapsed
        );
        assert_eq!(detail.members.len(), 3);
        let dev_id = detail.members[0].id.clone();
        let peer_id = detail.members[1].id.clone();
        let reviewer_id = detail.members[2].id.clone();
        assert_eq!(detail.members[0].isolation_type, "worktree");
        assert_eq!(detail.members[1].isolation_type, "shared");
        assert_eq!(detail.members[2].isolation_type, "shared");
        assert_eq!(detail.members[2].status, "standby");

        // Wait for both `dev` and concurrent `live-peer` to finish
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let d = db.get_task(&dev_id).unwrap().unwrap();
            let p = db.get_task(&peer_id).unwrap().unwrap();
            if d.status == "done" && p.status == "done" {
                break;
            }
            assert_ne!(d.status, "error", "dev failed: {:?}", d.error_message);
            assert_ne!(p.status, "error", "live-peer failed: {:?}", p.error_message);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let dev_done = db.get_task(&dev_id).unwrap().unwrap();
        let peer_done = db.get_task(&peer_id).unwrap().unwrap();
        assert_eq!(dev_done.status, "done");
        assert_eq!(peer_done.status, "done");
        assert_eq!(peer_done.workdir, dev_done.workdir);
        assert_eq!(peer_done.branch_name, dev_done.branch_name);
        assert_eq!(peer_done.base_branch, dev_done.base_branch);
        assert!(Path::new(&dev_done.workdir).join("init_ready.txt").exists());

        // Phase 1 deterministic auto-handoff automatically wakes `standby-reviewer` once
        // writable `dev` and `live-peer` settle, launching it inside `dev`'s materialized worktree.
        let reviewer_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < reviewer_deadline {
            let r = db.get_task(&reviewer_id).unwrap().unwrap();
            if r.status == "done" {
                break;
            }
            assert_ne!(r.status, "error", "reviewer failed: {:?}", r.error_message);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let reviewer_done = db.get_task(&reviewer_id).unwrap().unwrap();
        assert_eq!(reviewer_done.status, "done");
        assert_eq!(reviewer_done.workdir, dev_done.workdir);
        assert_eq!(reviewer_done.branch_name, dev_done.branch_name);

        let expected_pwd = std::fs::canonicalize(&dev_done.workdir)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let log_lines: Vec<String> = std::fs::read_to_string(&log_file)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            log_lines.len(),
            3,
            "all 3 members must have launched CLI in materialized worktree: {:?}",
            log_lines
        );
        for line in &log_lines {
            assert_eq!(
                line,
                &format!("{}|yes", expected_pwd),
                "every member must launch inside {} AFTER init_ready.txt exists",
                expected_pwd
            );
        }

        let _ = git::cleanup_worktree(
            &repo_str,
            &dev_done.workdir,
            dev_done.branch_name.as_deref(),
            true,
        );
        let _ = std::fs::remove_dir_all(&repo_dir);
        let _ = std::fs::remove_dir_all(&aux_dir);
    }

    #[tokio::test]
    async fn test_build_team_peer_extra_dirs_falls_back_to_project_path_for_unmaterialized_worktree()
    {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::Project;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let base = std::env::temp_dir().join(format!("agent-teams-extra-dirs-{}", Uuid::new_v4()));
        let proj_a_dir = base.join("repo-a");
        let proj_b_dir = base.join("repo-b");
        let existing_wt_c = base.join("wt-c");
        let nonexistent_wt_a = base.join("planned-wt-a-not-created-yet");
        std::fs::create_dir_all(&proj_a_dir).unwrap();
        std::fs::create_dir_all(&proj_b_dir).unwrap();
        std::fs::create_dir_all(&existing_wt_c).unwrap();

        let db = Arc::new(Database::open(base.join("test.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = Utc::now().timestamp_millis();

        let proj_a_str = proj_a_dir.to_string_lossy().to_string();
        let proj_b_str = proj_b_dir.to_string_lossy().to_string();
        let wt_c_str = existing_wt_c.to_string_lossy().to_string();
        let missing_wt_a_str = nonexistent_wt_a.to_string_lossy().to_string();

        db.upsert_project(&Project {
            id: "pa".into(),
            name: "repo-a".into(),
            path: proj_a_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.upsert_project(&Project {
            id: "pb".into(),
            name: "repo-b".into(),
            path: proj_b_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        db.insert_team(&Team {
            id: "team-extra".into(),
            title: "Extra Dirs Team".into(),
            goal: "Verify fallback".into(),
            status: "active".into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        let mk = |id: &str, pid: &str, name: &str, wd: &str| Task {
            id: id.into(),
            project_id: pid.into(),
            project_name: pid.into(),
            title: name.into(),
            prompt: "work".into(),
            status: "standby".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "claude".into(),
            isolation_type: "worktree".into(),
            workdir: wd.into(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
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
            team_id: Some("team-extra".into()),
            member_name: name.into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };

        db.insert_task(&mk("ta", "pa", "peer-a", &missing_wt_a_str))
            .unwrap();
        db.insert_task(&mk("tb", "pb", "self-b", &proj_b_str))
            .unwrap();
        db.insert_task(&mk("tc", "pa", "peer-c", &wt_c_str))
            .unwrap();

        let extra = orch.build_team_peer_extra_dirs("team-extra", "tb", &proj_b_str);
        assert!(
            !extra.contains(&missing_wt_a_str),
            "must never pass nonexistent planned worktree path to --add-dir: {:?}",
            extra
        );
        assert!(
            extra.contains(&proj_a_str),
            "must fall back to existing project.path for unmaterialized peer worktree: {:?}",
            extra
        );
        assert!(
            extra.contains(&wt_c_str),
            "must keep existing materialized peer worktree path: {:?}",
            extra
        );
        assert!(
            !extra.contains(&proj_b_str),
            "must exclude self_workdir: {:?}",
            extra
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_audit_fixes_team_prevalidation_disbanded_token_archived_guard_and_preview_auth() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use crate::models::{CreateTeamMemberInput, Project};
        use std::sync::Arc;

        struct AuditNoopHost;
        impl HostBridge for AuditNoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!("agent-teams-audit-e2e-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let outside_dir = std::env::temp_dir().join(format!("agent-teams-outside-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&outside_dir).unwrap();
        let outside_file = outside_dir.join("secret_notes.md");
        std::fs::write(&outside_file, "outside secret").unwrap();
        let inside_file = dir.join("README.md");
        std::fs::write(&inside_file, "# Authorized\n").unwrap();

        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(AuditNoopHost),
            tokio::runtime::Handle::current(),
        );

        let proj = Project {
            id: "proj-e2e".to_string(),
            name: "e2e-proj".to_string(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1000,
        };
        db.upsert_project(&proj).unwrap();

        // P1-2: read_authorized_file_preview allows registered project file and rejects unauthorized outside file
        assert!(orch
            .read_authorized_file_preview(&inside_file.to_string_lossy(), None)
            .is_ok());
        assert!(orch
            .read_authorized_file_preview(&outside_file.to_string_lossy(), None)
            .is_err());

        // Authorized local image preview allows images inside registered project (absolute, file://, sibling relative)
        // and rejects outside images.
        let docs_dir = dir.join("docs");
        let assets_dir = dir.join("assets");
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::create_dir_all(&assets_dir).unwrap();
        let png_bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        let inside_img = assets_dir.join("board.png");
        let outside_img = outside_dir.join("outside.png");
        std::fs::write(&inside_img, png_bytes).unwrap();
        std::fs::write(&outside_img, png_bytes).unwrap();

        let img_abs = orch
            .read_authorized_image_data_url(&inside_img.to_string_lossy(), None)
            .unwrap();
        assert!(img_abs.starts_with("data:image/png;base64,"));
        let img_file_url = orch
            .read_authorized_image_data_url(&format!("file://{}", inside_img.display()), None)
            .unwrap();
        assert_eq!(img_file_url, img_abs);
        let img_rel = orch
            .read_authorized_image_data_url(
                "../assets/board.png",
                Some(&docs_dir.to_string_lossy()),
            )
            .unwrap();
        assert_eq!(img_rel, img_abs);
        assert!(orch
            .read_authorized_image_data_url(&outside_img.to_string_lossy(), None)
            .is_err());

        // P1-5: create_team pre-validation fails cleanly with zero orphan team rows when a member project is invalid
        let bad_team = orch.create_team(CreateTeamInput {
            title: "Bad Team".to_string(),
            goal: "Should fail before insert".to_string(),
            max_handoff_rounds: Some(4),
            members: vec![
                CreateTeamMemberInput {
                    member_name: "coder".to_string(),
                    project: "proj-e2e".to_string(),
                    title: None,
                    prompt: "do work".to_string(),
                    provider: Some("agy".to_string()),
                    model: None,
                    isolation: Some("direct".to_string()),
                    native_team: false,
                    share_workdir_with: None,
                    depends_on_members: vec![],
                    start_immediately: false,
                },
                CreateTeamMemberInput {
                    member_name: "reviewer".to_string(),
                    project: "nonexistent-project-xyz".to_string(),
                    title: None,
                    prompt: "review".to_string(),
                    provider: Some("agy".to_string()),
                    model: None,
                    isolation: Some("direct".to_string()),
                    native_team: false,
                    share_workdir_with: None,
                    depends_on_members: vec![],
                    start_immediately: false,
                },
            ],
        });
        assert!(bad_team.is_err());
        assert!(db.list_teams(20).unwrap().is_empty());
        assert!(db.list_tasks(true).unwrap().is_empty());

        // P1-5 + P1-4 + P2-8: create standby team, disband -> team_roster/team_read rejected, archived task rejected
        let created = orch
            .create_team(CreateTeamInput {
                title: "Good Team".to_string(),
                goal: "Verify disband".to_string(),
                max_handoff_rounds: Some(4),
                members: vec![CreateTeamMemberInput {
                    member_name: "coder".to_string(),
                    project: "proj-e2e".to_string(),
                    title: None,
                    prompt: "do work".to_string(),
                    provider: Some("agy".to_string()),
                    model: None,
                    isolation: Some("direct".to_string()),
                    native_team: false,
                    share_workdir_with: None,
                    depends_on_members: vec![],
                    start_immediately: false,
                }],
            })
            .unwrap();
        let tid = created.team.id.clone();
        let mid = created.members[0].id.clone();

        // Register a pending approval on member task and verify archive_task cancels it (P2-8)
        let (pending, _rx) = orch.approvals.register(
            mid.clone(),
            "e2e-proj".into(),
            "Good Team".into(),
            "agy".into(),
            "accept-edits".into(),
            "Bash".into(),
            "command".into(),
            "ls".into(),
            "ls".into(),
        );
        assert_eq!(orch.approvals.list_pending().len(), 1);
        assert_eq!(pending.task_id, mid);
        orch.archive_task(&mid).unwrap();
        assert!(orch.approvals.list_pending().is_empty());

        // P1-4: archived task rejected by send_to_task, resume_task, and wake_task_for_team_handoff
        assert!(orch
            .send_to_task(&mid, "hi".into(), None, None, None, false, vec![])
            .is_err());
        assert!(orch.resume_task(&mid, None, None, None).is_err());
        assert!(orch
            .wake_task_for_team_handoff(&mid, "msg".into(), "msg".into())
            .is_err());

        // P1-5: disband team -> team_roster and team_read both rejected
        orch.disband_team(&tid).unwrap();
        assert!(crate::mcp::team_tools::execute_team_worker_tool(
            &orch,
            &tid,
            &mid,
            "team_roster",
            &serde_json::json!({})
        )
        .is_err());
        assert!(crate::mcp::team_tools::execute_team_worker_tool(
            &orch,
            &tid,
            &mid,
            "team_read",
            &serde_json::json!({})
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[tokio::test]
    async fn test_reconcile_team_lifecycle_auto_handoff_wakes_standby_and_respects_fuse() {
        use crate::db::Database;
        use crate::host::HostBridge;
        use std::sync::Arc;

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let tmp = std::env::temp_dir().join(format!("baton-team-autohandoff-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let db = Arc::new(Database::open(tmp.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let now = Utc::now().timestamp_millis();
        db.upsert_project(&crate::models::Project {
            id: "p-ah".into(),
            name: "demo-ah".into(),
            path: tmp.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // Team with max_handoff_rounds = 1 so 1st missing @reviewer triggers auto-handoff,
        // and once exhausted, a subsequent reconcile falls through cleanly to `paused`.
        db.insert_team(&Team {
            id: "team-ah-1".into(),
            title: "写审自愈小队".into(),
            goal: "修复并审查".into(),
            status: "active".into(),
            max_handoff_rounds: 1,
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

        let coder = Task {
            id: "task-ah-coder".into(),
            project_id: "p-ah".into(),
            project_name: "demo-ah".into(),
            title: "实现修复".into(),
            prompt: "fix bug".into(),
            status: "done".into(),
            mode: "turbo".into(),
            model: String::new(),
            provider: "test-noop".into(),
            isolation_type: "direct".into(),
            workdir: tmp.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("已完成核心修复，但忘记 @reviewer".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 2,
            diff_additions: 30,
            diff_deletions: 5,
            team_id: Some("team-ah-1".into()),
            member_name: "coder".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        let reviewer = Task {
            id: "task-ah-reviewer".into(),
            project_id: "p-ah".into(),
            project_name: "demo-ah".into(),
            title: "代码审查".into(),
            prompt: "review code".into(),
            status: "standby".into(),
            mode: "plan".into(),
            model: String::new(),
            provider: "test-noop".into(),
            isolation_type: "direct".into(),
            workdir: tmp.to_string_lossy().to_string(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            agy_conversation_id: None,
            latest_step_text: "等待唤醒".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: None,
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 0,
            diff_additions: 0,
            diff_deletions: 0,
            team_id: Some("team-ah-1".into()),
            member_name: "reviewer".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&coder).unwrap();
        db.insert_task(&reviewer).unwrap();

        // 1st reconcile: upstream writable coder finished with diff & summary, standby reviewer un-woken
        // -> system auto-posts clean handoff mentioning @reviewer, keeps team `active`, increments rounds to 1,
        //    and invokes wake_team_member_with_unread (persisting clean `team_handoff` event on reviewer).
        orch.reconcile_team_lifecycle("team-ah-1");

        let team_after_first = db.get_team("team-ah-1").unwrap().unwrap();
        assert_eq!(team_after_first.status, "active");
        assert_eq!(team_after_first.handoff_rounds_used, 1);

        let msgs = db.list_team_messages("team-ah-1", None, 20).unwrap();
        let handoff_msg = msgs
            .iter()
            .find(|m| m.sender_name == "system" && m.mentions.iter().any(|x| x == "reviewer"))
            .expect("system auto-handoff message mentioning @reviewer should be posted");
        assert!(!handoff_msg.content.contains("<TEAM_BOARD_UPDATE>"));
        assert!(!handoff_msg.content.contains("<LIVE_WORKSPACE_STATE>"));

        let rev_events = db.list_task_events("task-ah-reviewer", 20).unwrap();
        assert!(
            rev_events.iter().any(|e| e.event_type == "team_handoff"),
            "standby reviewer should have been woken with clean team_handoff event"
        );

        // Reset reviewer back to `standby` with cursor already caught up, keeping rounds exhausted (1/1).
        // 2nd reconcile MUST respect the max_handoff_rounds fuse and transition team to `paused`!
        db.update_task_status("task-ah-reviewer", "standby", None, None, None, None)
            .unwrap();
        db.update_task_last_read_team_seq("task-ah-reviewer", handoff_msg.seq)
            .unwrap();
        orch.reconcile_team_lifecycle("team-ah-1");

        let team_after_fuse = db.get_team("team-ah-1").unwrap().unwrap();
        assert_eq!(team_after_fuse.status, "paused");
        assert_eq!(team_after_fuse.handoff_rounds_used, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
