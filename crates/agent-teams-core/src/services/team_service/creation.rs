//! Atomic team creation with member pre-validation, workdir sharing/DAG wiring, and rollback.

use super::{
    sanitize_member_name, TeamService, DEFAULT_MAX_HANDOFF_ROUNDS, MAX_MEMBERS_PER_TEAM,
};
use crate::git;
use crate::models::{
    ContextSourceRef, CreateTeamInput, DispatchTaskInput, Project, Task, Team,
    TeamConclusionSource, TeamDetail, TeamStatus,
};
use crate::services::project_binding::{resolve_project_binding, ProjectBindingRequest};
use crate::services::task_context_service::{ResolvedContextRef, MAX_CONTEXT_SOURCES};
use crate::services::task_service::TaskDispatchOptions;
use crate::services::workflow_service::emit_workflow_run_updated_for_db;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

impl TeamService {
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

        let (
            normalized_names,
            resolved_projects,
            team_context_refs,
            team_external_depends_on,
            member_extra_context_refs,
        ) = self.normalize_and_validate_team_members(&input)?;

        let workflow_run_id = input
            .workflow_run_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_workflow_step_id = input
            .workflow_step_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let workflow_step_id = if let Some(ref wf_run_id) = workflow_run_id {
            if let Ok(Some(run)) = self.db.get_workflow_run(wf_run_id) {
                run.resolve_step_id(raw_workflow_step_id.as_deref())
                    .or(raw_workflow_step_id)
            } else {
                raw_workflow_step_id
            }
        } else {
            raw_workflow_step_id
        };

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
            conclusion_markdown: String::new(),
            conclusion_source: TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        };
        self.db.insert_team(&team)?;

        let roster_summary: Vec<String> = input
            .members
            .iter()
            .zip(normalized_names.iter())
            .map(|(m, name)| {
                let prov = m.provider.as_deref().unwrap_or("default");
                format!("@{} ({})", name, prov)
            })
            .collect();
        let mut upstream_notes: Vec<String> = Vec::new();
        for dep_id in &team_external_depends_on {
            let short: String = dep_id.chars().take(8).collect();
            let title_label = self
                .db
                .get_task(dep_id)
                .ok()
                .flatten()
                .map(|t| format!("《{}》({})", t.title, short))
                .unwrap_or(short);
            upstream_notes.push(format!("依赖 {}", title_label));
        }
        for ctx in &team_context_refs {
            let short: String = ctx.reference.id.chars().take(8).collect();
            upstream_notes.push(format!("参考《{}》({})", ctx.title, short));
        }
        let upstream_line = if upstream_notes.is_empty() {
            String::new()
        } else {
            format!("\n前序上下文：{}", upstream_notes.join("、"))
        };
        let _ = self.db.append_team_message(
            &team.id,
            None,
            "system",
            &[],
            &format!(
                "小队「{}」已成立（互唤上限 {} 轮）\n成员：{}\n目标：{}{}",
                team.title,
                team.max_handoff_rounds,
                roster_summary.join("、"),
                if team.goal.is_empty() {
                    &team.title
                } else {
                    &team.goal
                },
                upstream_line
            ),
            "",
        );

        let team_context_tokens: Vec<String> = team_context_refs
            .iter()
            .map(|r| r.reference.canonical_token())
            .collect();
        let team_dep_context_refs: Vec<ContextSourceRef> = team_external_depends_on
            .iter()
            .cloned()
            .map(ContextSourceRef::task)
            .collect();

        let mut name_to_task_id: HashMap<String, String> = HashMap::new();
        let mut created_tasks: Vec<Task> = Vec::with_capacity(input.members.len());

        for (((member, norm_name), resolved_project), member_ctx_refs) in input
            .members
            .into_iter()
            .zip(normalized_names)
            .zip(resolved_projects)
            .zip(member_extra_context_refs)
        {
            let share_task_id = member.share_workdir_with.as_deref().and_then(|target| {
                let key = sanitize_member_name(target);
                name_to_task_id.get(&key).cloned()
            });
            let mut dep_ids = Vec::new();
            // Apply team-level external `depends_on` as blocking DAG edges ONLY on immediate
            // members; `start_immediately: false` members stay in `standby` (never prematurely
            // promoted by DAG) while inheriting those upstreams via `inherited_context_refs` so
            // they receive the completed report on first `@mention` wakeup.
            if member.start_immediately {
                for ext_dep in &team_external_depends_on {
                    if !dep_ids.contains(ext_dep) {
                        dep_ids.push(ext_dep.clone());
                    }
                }
            }
            for dep_name in &member.depends_on_members {
                let key = sanitize_member_name(dep_name);
                if let Some(tid) = name_to_task_id.get(&key) {
                    if !dep_ids.contains(tid) {
                        dep_ids.push(tid.clone());
                    }
                }
            }
            let mut mounted_task_ids = Vec::new();
            if let Some(ref sid) = share_task_id {
                mounted_task_ids.push(sid.clone());
            }
            for mount_name in &member.mount_members {
                let key = sanitize_member_name(mount_name);
                if let Some(tid) = name_to_task_id.get(&key) {
                    if !mounted_task_ids.contains(tid) {
                        mounted_task_ids.push(tid.clone());
                    }
                }
            }

            let mut combined_context_tokens = team_context_tokens.clone();
            for mref in member_ctx_refs {
                let tok = mref.reference.canonical_token();
                if !combined_context_tokens.contains(&tok) {
                    combined_context_tokens.push(tok);
                }
            }
            let inherited_context_refs = if member.start_immediately {
                Vec::new()
            } else {
                team_dep_context_refs.clone()
            };

            let task_title = member
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| title.clone());

            match self.task_service.dispatch_task_with_options(
                DispatchTaskInput {
                    project_id: resolved_project.id,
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
                },
                TaskDispatchOptions {
                    workflow_run_id: workflow_run_id.clone(),
                    workflow_step_id: workflow_step_id.clone(),
                    access_mode: member.access_mode,
                    mounted_task_ids,
                    context_from_task_ids: combined_context_tokens,
                    inherited_context_refs,
                    ..TaskDispatchOptions::default()
                },
            ) {
                Ok(task) => {
                    name_to_task_id.insert(norm_name, task.id.clone());
                    created_tasks.push(task);
                }
                Err(e) => {
                    self.rollback_failed_team_creation(&team.id, &created_tasks);
                    return Err(anyhow!("创建协作小队失败（已回滚已建成员）: {}", e));
                }
            }
        }

        if let (Some(ref wf_run_id), Some(ref wf_step_id)) =
            (&workflow_run_id, &workflow_step_id)
        {
            if let Ok(Some(run)) = self.db.get_workflow_run(wf_run_id) {
                if let Some(mut step) = run.steps.into_iter().find(|s| s.id == *wf_step_id) {
                    step.bind_team(team.id.clone());
                    step.updated_at = Utc::now().timestamp_millis();
                    if self.db.update_workflow_step(&step).unwrap_or(false) {
                        emit_workflow_run_updated_for_db(&self.db, self.host.as_ref(), wf_run_id);
                    }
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

    #[allow(clippy::type_complexity)]
    fn normalize_and_validate_team_members(
        &self,
        input: &CreateTeamInput,
    ) -> Result<(
        Vec<String>,
        Vec<Project>,
        Vec<ResolvedContextRef>,
        Vec<String>,
        Vec<Vec<ResolvedContextRef>>,
    )> {
        let team_context_refs = self
            .task_context_service
            .resolve_and_validate_context_refs(&input.context_from_task_ids, None)?;
        let team_external_depends_on = self
            .task_context_service
            .resolve_and_validate_depends_on_ids(&input.depends_on)?;

        let members = &input.members;
        let mut member_extra_context_refs: Vec<Vec<ResolvedContextRef>> =
            Vec::with_capacity(members.len());
        // Deduplicate member names while preserving order
        let mut used_names: HashSet<String> = HashSet::new();
        let mut normalized_names: Vec<String> = Vec::with_capacity(members.len());
        for m in members {
            let base = sanitize_member_name(&m.member_name);
            let mut candidate = base.clone();
            let mut suffix = 2usize;
            while !used_names.insert(candidate.clone()) {
                candidate = format!("{}-{}", base, suffix);
                suffix += 1;
            }
            normalized_names.push(candidate);
        }

        // Resolve optional team-level default project up front (fail-fast if invalid).
        let team_level_project = if let Some(raw_team_proj) = input
            .project
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let mut team_texts: Vec<&str> = vec![input.title.as_str(), input.goal.as_str()];
            for m in members {
                team_texts.push(m.prompt.as_str());
            }
            let proj = resolve_project_binding(
                &self.db,
                &ProjectBindingRequest {
                    raw_project: raw_team_proj,
                    context_texts: team_texts,
                    ..Default::default()
                },
            )
            .map_err(|e| anyhow!("小队默认项目配置无效: {}", e))?;
            Some(proj)
        } else {
            None
        };

        // Pre-validate ALL members BEFORE inserting the team or dispatching any worker
        // so invalid projects / empty prompts / invalid references fail fast with zero partial state.
        let mut seen_prior_names: HashSet<String> = HashSet::new();
        let mut resolved_by_name: HashMap<String, Project> = HashMap::new();
        let mut resolved_projects: Vec<Project> = Vec::with_capacity(members.len());
        let mut implicit_general_members: Vec<String> = Vec::new();

        for (idx, (m, norm_name)) in members.iter().zip(normalized_names.iter()).enumerate() {
            if m.prompt.trim().is_empty() {
                return Err(anyhow!(
                    "成员 @{} (第 {} 位) 的任务指令不能为空",
                    norm_name,
                    idx + 1
                ));
            }
            let shared_owner_project = if let Some(target) = m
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
                resolved_by_name.get(&key).cloned()
            } else {
                None
            };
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
            let mut first_mounted_project: Option<Project> = None;
            for mount in &m.mount_members {
                let mount_trim = mount.trim();
                if mount_trim.is_empty() {
                    continue;
                }
                let key = sanitize_member_name(mount_trim);
                if !seen_prior_names.contains(&key) {
                    return Err(anyhow!(
                        "成员 @{} 的 mount_members 引用的前置成员 '{}' 不存在或排序在其后",
                        norm_name,
                        mount_trim
                    ));
                }
                if first_mounted_project.is_none() {
                    first_mounted_project = resolved_by_name.get(&key).cloned();
                }
            }

            let (inherited_project_id, inherited_source, enforce_inherited_match) =
                if let Some(ref owner_proj) = shared_owner_project {
                    (
                        Some(owner_proj.id.as_str()),
                        Some("share_workdir_with"),
                        true,
                    )
                } else if m.access_mode.is_read_only() && first_mounted_project.is_some() {
                    (
                        first_mounted_project.as_ref().map(|p| p.id.as_str()),
                        Some("mount_members"),
                        false,
                    )
                } else if let Some(ref team_proj) = team_level_project {
                    (Some(team_proj.id.as_str()), Some("team.project"), false)
                } else {
                    (None, None, false)
                };

            let mut context_texts: Vec<&str> = vec![input.title.as_str(), input.goal.as_str()];
            if let Some(t) = m.title.as_deref() {
                context_texts.push(t);
            }
            context_texts.push(m.prompt.as_str());

            let project = resolve_project_binding(
                &self.db,
                &ProjectBindingRequest {
                    raw_project: &m.project,
                    inherited_project_id,
                    inherited_source,
                    enforce_inherited_match,
                    requested_isolation: m.isolation.as_deref(),
                    context_texts,
                    require_explicit_project: false,
                },
            )
            .map_err(|e| anyhow!("成员 @{} 项目绑定失败: {}", norm_name, e))?;

            if !std::path::Path::new(&project.path).exists() {
                return Err(anyhow!(
                    "成员 @{} 指定的项目目录不存在: {}",
                    norm_name,
                    project.path
                ));
            }
            if project.is_builtin_workspace() && m.project.trim().is_empty() {
                implicit_general_members.push(norm_name.clone());
            }

            let member_refs = self
                .task_context_service
                .resolve_and_validate_context_refs(&m.context_from_task_ids, None)
                .map_err(|e| anyhow!("成员 @{} 前序上下文校验失败: {}", norm_name, e))?;
            let mut merged_unique: HashSet<ContextSourceRef> = team_context_refs
                .iter()
                .map(|r| r.reference.clone())
                .collect();
            for r in &member_refs {
                merged_unique.insert(r.reference.clone());
            }
            if !m.start_immediately {
                for dep in &team_external_depends_on {
                    merged_unique.insert(ContextSourceRef::task(dep.clone()));
                }
            }
            if merged_unique.len() > MAX_CONTEXT_SOURCES {
                return Err(anyhow!(
                    "成员 @{} 合并小队级与成员级前序上下文后共 {} 个，超过上限 {}，请精简后重试",
                    norm_name,
                    merged_unique.len(),
                    MAX_CONTEXT_SOURCES
                ));
            }
            member_extra_context_refs.push(member_refs);

            seen_prior_names.insert(norm_name.clone());
            resolved_by_name.insert(norm_name.clone(), project.clone());
            resolved_projects.push(project);
        }

        // Cross-member consistency guard: if ANY member in the team binds to a concrete user
        // repository, other members that omitted `project` MUST NOT silently fall back to General.
        let has_concrete_repo_member = resolved_projects
            .iter()
            .any(|p| !p.is_builtin_workspace());
        if has_concrete_repo_member && !implicit_general_members.is_empty() {
            let names = implicit_general_members
                .iter()
                .map(|n| format!("@{}", n))
                .collect::<Vec<_>>()
                .join("、");
            return Err(anyhow!(
                "协作小队已绑定具体代码仓库，但成员 {} 未指定 project，禁止静默回退到 General 通用工作区；请为其显式指定 project、配置小队级 project 或使用 share_workdir_with",
                names
            ));
        }

        Ok((
            normalized_names,
            resolved_projects,
            team_context_refs,
            team_external_depends_on,
            member_extra_context_refs,
        ))
    }

    /// Rolls back all already-created member tasks & the team row so no orphan state remains,
    /// while promoting any unrelated queued tasks that acquired freed scheduler slots.
    fn rollback_failed_team_creation(&self, team_id: &str, created_tasks: &[Task]) {
        let created_ids: HashSet<String> = created_tasks.iter().map(|t| t.id.clone()).collect();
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
            if created.owns_feature_branch_workspace() {
                let git_lock = self.project_git_locks.get(&created.project_id);
                let _guard = git_lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(Some(proj)) = self.db.get_project(&created.project_id) {
                    if created.is_main_branch_workspace() {
                        let _ = git::cleanup_main_branch_workspace(
                            &proj.path,
                            created.branch_name.as_deref(),
                            created.base_branch.as_deref(),
                            true,
                        );
                    } else {
                        let _ = git::cleanup_worktree(
                            &proj.path,
                            &created.workdir,
                            created.branch_name.as_deref(),
                            true,
                        );
                    }
                }
            }
            let _ = self.db.delete_task(&created.id);
        }
        self.task_context_service.delete_team_output(team_id);
        let _ = self.db.delete_team(team_id);
        for promoted_id in promoted_other {
            self.task_service.launch_promoted_task(&promoted_id);
        }
        self.task_service.emit_tasks_changed();
        self.emit_teams_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::{AppSettings, CreateTeamMemberInput, Project};
    use crate::orchestrator::Orchestrator;
    use std::sync::Arc;

    #[cfg(unix)]
    #[tokio::test]
    async fn test_create_team_shared_workdir_awaits_owner_async_worktree_and_syncs_standby_reviewer(
    ) {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use std::process::Command;
        use std::time::{Duration, Instant};

        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let repo_dir =
            std::env::temp_dir().join(format!("agent-teams-team-wt-{}", Uuid::new_v4()));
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
        // Dirty main directory so unified allocator backs off to async worktree materialization
        std::fs::write(repo_dir.join("main_dirty.tmp"), "trigger worktree backoff\n").unwrap();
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
                project: None,
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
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
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: true,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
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
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: true,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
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
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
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
            assert_ne!(
                p.status, "error",
                "live-peer failed: {:?}",
                p.error_message
            );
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
    async fn test_audit_fixes_team_prevalidation_disbanded_token_archived_guard_and_preview_auth() {
        struct AuditNoopHost;
        impl HostBridge for AuditNoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let dir = std::env::temp_dir().join(format!("agent-teams-audit-e2e-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let outside_dir =
            std::env::temp_dir().join(format!("agent-teams-outside-{}", Uuid::new_v4()));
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
            project: None,
            max_handoff_rounds: Some(4),
            context_from_task_ids: vec![],
            depends_on: vec![],
            workflow_run_id: None,
            workflow_step_id: None,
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
                    access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                    mount_members: vec![],
                    depends_on_members: vec![],
                    context_from_task_ids: vec![],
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
                    access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                    mount_members: vec![],
                    depends_on_members: vec![],
                    context_from_task_ids: vec![],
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
                project: None,
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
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
                    access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                    mount_members: vec![],
                    depends_on_members: vec![],
                    context_from_task_ids: vec![],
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
    async fn test_create_team_project_binding_inheritance_and_no_silent_general_fallback() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let root = std::env::temp_dir().join(format!("baton-team-bind-{}", Uuid::new_v4()));
        let repo_dir = root.join("baton-core");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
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

        let db = Arc::new(Database::open(root.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        db.upsert_project(&Project {
            id: "proj-baton-core".into(),
            name: "baton-core".into(),
            path: repo_str.clone(),
            description: String::new(),
            default_mode: "turbo".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: crate::models::PROJECT_KIND_USER.into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: Utc::now().timestamp_millis(),
        })
        .unwrap();

        // 1. Mixed team where coder binds repo and tester omits project without share_workdir_with -> REJECTED
        assert!(orch
            .create_team(CreateTeamInput {
                title: "漏绑测试小队".into(),
                goal: "防止成员静默落入 General".into(),
                project: None,
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![
                    CreateTeamMemberInput {
                        member_name: "coder".into(),
                        project: "baton-core".into(),
                        title: None,
                        prompt: "实现功能".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: Some("worktree".into()),
                        share_workdir_with: None,
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "tester".into(),
                        project: String::new(),
                        title: None,
                        prompt: "运行验证".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: None,
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                ],
            })
            .is_err());
        assert!(db.list_teams(20).unwrap().is_empty());

        // 2. Team referencing registered repo name in goal/prompt while omitting project -> REJECTED
        assert!(orch
            .create_team(CreateTeamInput {
                title: "修复 baton-core 绑定".into(),
                goal: "修改 baton-core 小队派发".into(),
                project: None,
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![CreateTeamMemberInput {
                    member_name: "coder".into(),
                    project: String::new(),
                    title: None,
                    prompt: "修复 baton-core 的项目解析".into(),
                    provider: Some("agy".into()),
                    model: None,
                    isolation: None,
                    share_workdir_with: None,
                    access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                    mount_members: vec![],
                    native_team: false,
                    start_immediately: false,
                    depends_on_members: vec![],
                    context_from_task_ids: vec![],
                }],
            })
            .is_err());
        assert!(db.list_teams(20).unwrap().is_empty());

        // 3. Team-level `project` AND `share_workdir_with` cleanly bind all members (no General!)
        let detail = orch
            .create_team(CreateTeamInput {
                title: "写审小队".into(),
                goal: "实现并只读审查".into(),
                project: Some("baton-core".into()),
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![
                    CreateTeamMemberInput {
                        member_name: "coder".into(),
                        project: String::new(),
                        title: None,
                        prompt: "实现需求".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: None,
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "reviewer".into(),
                        project: String::new(),
                        title: None,
                        prompt: "只读审查".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: Some("coder".into()),
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                ],
            })
            .unwrap();
        assert_eq!(detail.members.len(), 2);
        assert_eq!(detail.members[0].project_id, "proj-baton-core");
        assert_eq!(detail.members[0].isolation_type, "main_branch");
        assert_eq!(detail.members[1].project_id, "proj-baton-core");
        assert_eq!(detail.members[1].isolation_type, "shared");
        assert_eq!(detail.members[1].workdir, detail.members[0].workdir);

        // 4. Reviewer sharing coder's workdir cannot explicitly bind to General
        assert!(orch
            .create_team(CreateTeamInput {
                title: "冲突绑定小队".into(),
                goal: "拒绝共享工作区绑定 General".into(),
                project: None,
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![],
                depends_on: vec![],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![
                    CreateTeamMemberInput {
                        member_name: "coder".into(),
                        project: "baton-core".into(),
                        title: None,
                        prompt: "实现需求".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: Some("worktree".into()),
                        share_workdir_with: None,
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "reviewer".into(),
                        project: "general".into(),
                        title: None,
                        prompt: "审查".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: Some("coder".into()),
                        access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                ],
            })
            .is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
