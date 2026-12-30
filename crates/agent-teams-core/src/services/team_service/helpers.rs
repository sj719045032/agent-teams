//! Pure and DB-level helpers for team member naming, `@mention` parsing, isolated Worker MCP URL
//! derivation, peer extra directories, and dynamic team collaboration preambles.

use crate::db::Database;
use crate::git;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{Team, TeamDetail, TeamPage};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const DEFAULT_MAX_HANDOFF_ROUNDS: i64 = 8;
pub const MAX_MEMBERS_PER_TEAM: usize = 8;
pub const DEFAULT_DISBANDED_TEAMS_LIMIT: i64 = 24;
pub const MAX_DISBANDED_TEAMS_PAGE_LIMIT: i64 = 100;

/// Normalizes a team member roster name into a clean lowercase slug (`a-z0-9-_`).
pub fn sanitize_member_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() && !out.ends_with('-') && !out.is_empty() {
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

fn hydrate_team_details(db: &Database, teams: Vec<Team>) -> Result<Vec<TeamDetail>> {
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

pub(crate) fn list_team_details_for_db(db: &Database) -> Result<Vec<TeamDetail>> {
    let teams = db.list_teams_tiered(DEFAULT_DISBANDED_TEAMS_LIMIT)?;
    hydrate_team_details(db, teams)
}

pub(crate) fn list_disbanded_team_details_for_db(
    db: &Database,
    limit: i64,
    offset: i64,
    search: Option<&str>,
) -> Result<TeamPage> {
    let sanitized_limit = limit.clamp(1, MAX_DISBANDED_TEAMS_PAGE_LIMIT);
    let sanitized_offset = offset.max(0);
    let normalized_search = search.map(str::trim).filter(|q| !q.is_empty());
    let (teams, total) =
        db.list_disbanded_teams_page(sanitized_limit, sanitized_offset, normalized_search)?;
    let items = hydrate_team_details(db, teams)?;
    let has_more = sanitized_offset.saturating_add(items.len() as i64) < total;
    Ok(TeamPage {
        items,
        total,
        has_more,
    })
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
    let self_task = members.iter().find(|m| m.id == self_task_id);
    let mounted_ids: HashSet<String> = self_task
        .map(|t| t.mounted_task_ids.iter().cloned().collect())
        .unwrap_or_default();
    let restrict_to_mounted = self_task
        .is_some_and(|t| t.access_mode.is_read_only() && !t.mounted_task_ids.is_empty());

    let mut seen = HashSet::new();
    let self_trimmed = self_workdir.trim();
    if !self_trimmed.is_empty() {
        seen.insert(git::normalize_workdir_key(self_trimmed));
    }

    let resolve_member_dir = |m: &crate::models::Task| -> Option<String> {
        let wd = m.workdir.trim();
        if !wd.is_empty() && Path::new(wd).exists() {
            Some(wd.to_string())
        } else {
            db.get_project(&m.project_id)
                .ok()
                .flatten()
                .map(|p| p.path.trim().to_string())
                .filter(|p| !p.is_empty() && Path::new(p).exists())
        }
    };

    let mut dirs = Vec::new();
    // 1. Always prioritize explicitly mounted member workdirs first.
    if !mounted_ids.is_empty() {
        for m in &members {
            if m.id == self_task_id || !mounted_ids.contains(&m.id) {
                continue;
            }
            if let Some(dir) = resolve_member_dir(m) {
                let key = git::normalize_workdir_key(&dir);
                if !key.is_empty() && seen.insert(key) {
                    dirs.push(dir);
                }
            }
        }
    }
    if restrict_to_mounted {
        return dirs;
    }

    // 2. Include remaining peer directories in creation order.
    for m in &members {
        if m.id == self_task_id || mounted_ids.contains(&m.id) {
            continue;
        }
        if let Some(dir) = resolve_member_dir(m) {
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
    let self_task = members.iter().find(|m| m.id == self_task_id);
    let mut roster_lines = Vec::new();
    for m in &members {
        let role_tag = if m.id == self_task_id { " (你)" } else { "" };
        let access_tag = if m.access_mode.is_read_only() {
            " [只读]"
        } else {
            ""
        };
        let name = if m.member_name.is_empty() {
            m.id.chars().take(8).collect::<String>()
        } else {
            m.member_name.clone()
        };
        roster_lines.push(format!(
            "- @{}{}{} | 引擎: {} | 权限: {} | 项目: {} | 目录: {} | 状态: {}",
            name, role_tag, access_tag, m.provider, m.mode, m.project_name, m.workdir, m.status
        ));
    }

    let mounted_section = if let Some(st) = self_task {
        let extra = build_team_peer_extra_dirs_for_db(db, team_id, self_task_id, &st.workdir);
        if st.access_mode.is_read_only() && !extra.is_empty() {
            format!(
                "\n已只读挂载的跨仓/队友工作目录（仅可阅读审查，严禁写入）：\n{}\n",
                extra
                    .iter()
                    .map(|d| format!("- {}", d))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    format!(
        "<TEAM_COLLABORATION_CONTEXT>\n\
你正在 Baton 协作小队「{}」中工作（你的角色名：@{}）。\n\
小队总目标：{}\n\
当前小队花名册：\n{}\n{}\n\
协作协议（通过已挂载的 MCP Server `agent-teams-board` 调用）：\n\
1. 需要查看队友进度/目录时调用 `team_roster`；需要读取最新留言时调用 `team_read`。\n\
2. 完成关键节点、交接代码给审查者、或需要跨仓库队友配合时，调用 `team_post` 并在内容里用 `@角色名`（如 `@reviewer-claude`）明确点名对方——系统会自动唤醒休眠中的队友！提交代码审查时请传 `include_diff: true`。\n\
3. 当本轮目标已全部达成收尾时（通常由最终审查者或主导收尾成员执行），请调用 `team_post` 并传 `is_conclusion: true` 提交结构化结项结论（目标达成情况、关键改动与验证结果、风险/后续建议），该结论将直接展示在小队「产出结论」面板中。\n\
4. 保持精炼、就事论事；若无待办事项无需反复互相回复，完成职责后汇报结论即可。\n\
</TEAM_COLLABORATION_CONTEXT>",
        team.title,
        member_name,
        if team.goal.trim().is_empty() {
            team.title.as_str()
        } else {
            team.goal.as_str()
        },
        roster_lines.join("\n"),
        mounted_section,
    )
}

/// Refreshes the transient `<TEAM_COLLABORATION_CONTEXT>` block inside an in-flight worker CLI
/// prompt after async mounted worktree materialization completes, ensuring all engines (`agy`,
/// `claude`, `codex`) see the finalized worktree paths rather than pre-materialization main-repo
/// paths (strictly transient at CLI launch, never persisted to SQLite per `AGENTS.md §1.3`).
pub(crate) fn refresh_transient_team_context_in_prompt(
    prompt: &str,
    db: &Database,
    team_id: &str,
    self_task_id: &str,
    member_name: &str,
    extra_dirs: &[String],
) -> String {
    const START_TAG: &str = "<TEAM_COLLABORATION_CONTEXT>";
    const END_TAG: &str = "</TEAM_COLLABORATION_CONTEXT>";

    let fresh_preamble =
        build_team_member_preamble_for_db(db, team_id, self_task_id, member_name);
    if let (Some(start), Some(rel_end)) = (prompt.find(START_TAG), prompt.find(END_TAG)) {
        if rel_end >= start && !fresh_preamble.is_empty() {
            let end = rel_end + END_TAG.len();
            let mut out = String::with_capacity(prompt.len() + fresh_preamble.len());
            out.push_str(&prompt[..start]);
            out.push_str(&fresh_preamble);
            out.push_str(&prompt[end..]);
            return out;
        }
    }

    // For wake/follow-up turns that do not carry `<TEAM_COLLABORATION_CONTEXT>`, append a concise
    // transient read-only mounted dirs note when the member is read-only and has mounted dirs.
    let is_ro = db
        .get_task(self_task_id)
        .ok()
        .flatten()
        .is_some_and(|t| t.access_mode.is_read_only());
    if is_ro && !extra_dirs.is_empty() {
        let dir_block = format!(
            "[已只读挂载的跨仓/队友最新工作目录（仅可阅读审查，严禁写入）]\n{}",
            extra_dirs
                .iter()
                .map(|d| format!("- {}", d))
                .collect::<Vec<_>>()
                .join("\n")
        );
        if prompt.trim_start().starts_with('/') {
            return format!("{}\n\n{}", prompt, dir_block);
        }
        return format!("{}\n\n{}", dir_block, prompt);
    }

    prompt.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Project, Task, Team};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn test_sanitize_member_name() {
        assert_eq!(sanitize_member_name("Backend Codex"), "backend-codex");
        assert_eq!(
            sanitize_member_name("  @Reviewer_Claude! "),
            "reviewer_claude"
        );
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
            format!(
                "http://127.0.0.1:54321/mcp/team/{}/team-1/task-2",
                expected_tok
            )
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

        assert_eq!(
            derive_team_mcp_url("", "team-sign-secret", "team-1", "task-2"),
            None
        );
        assert_eq!(
            derive_team_mcp_url(
                "http://127.0.0.1:54321/mcp/master-secret",
                "",
                "team-1",
                "task-2"
            ),
            None
        );
    }

    #[tokio::test]
    async fn test_build_team_peer_extra_dirs_falls_back_to_project_path_for_unmaterialized_worktree(
    ) {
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
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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

    #[test]
    fn test_list_team_details_returns_all_non_disbanded_teams_beyond_24_and_under_disbanded_pressure(
    ) {
        use crate::models::{DeliveryPolicy, TeamStatus};

        let dir = std::env::temp_dir().join(format!(
            "agent-teams-tiered-list-{}",
            Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        db.upsert_project(&Project {
            id: "proj-1".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 100,
        })
        .unwrap();

        // Insert 30 non-disbanded teams (exceeding the legacy LIMIT 24) with OLDER updated_at,
        // including DSI-14 and DSI-16 at the very oldest timestamps.
        let statuses = [
            TeamStatus::Active,
            TeamStatus::Paused,
            TeamStatus::Completed,
        ];
        for i in 0..30i64 {
            let status = statuses[(i as usize) % statuses.len()];
            let title = match i {
                0 => "DSI-14 关键修复小队".to_string(),
                1 => "DSI-16 协议对齐小队".to_string(),
                _ => format!("Active Team #{i}"),
            };
            db.insert_team(&Team {
                id: format!("live-{i:02}"),
                title,
                goal: format!("Goal for live team {i}"),
                status: status.as_str().to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 0,
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
                created_at: 1_000 + i,
                updated_at: 1_000 + i,
            })
            .unwrap();
        }

        // Insert 40 NEWER disbanded teams that would completely crowd out all 30 non-disbanded
        // teams under the old `ORDER BY updated_at DESC LIMIT 24` query.
        for i in 0..40i64 {
            db.insert_team(&Team {
                id: format!("disbanded-{i:02}"),
                title: format!("Disbanded Team #{i}"),
                goal: format!("Old goal {i}"),
                status: TeamStatus::Disbanded.as_str().to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 1,
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
                created_at: 10_000 + i,
                updated_at: 10_000 + i,
            })
            .unwrap();
        }

        let details = list_team_details_for_db(&db).unwrap();
        let non_disbanded: Vec<&TeamDetail> = details
            .iter()
            .filter(|d| !d.team.is_disbanded())
            .collect();
        let disbanded: Vec<&TeamDetail> = details
            .iter()
            .filter(|d| d.team.is_disbanded())
            .collect();

        // All 30 non-disbanded teams must be returned without truncation.
        assert_eq!(non_disbanded.len(), 30);
        assert!(non_disbanded.iter().any(|d| d.team.id == "live-00" && d.team.title.contains("DSI-14")));
        assert!(non_disbanded.iter().any(|d| d.team.id == "live-01" && d.team.title.contains("DSI-16")));

        // Disbanded teams in the default snapshot are capped independently at DEFAULT_DISBANDED_TEAMS_LIMIT,
        // ordered newest-first.
        assert_eq!(disbanded.len(), DEFAULT_DISBANDED_TEAMS_LIMIT as usize);
        assert_eq!(disbanded[0].team.id, "disbanded-39");
        assert_eq!(
            disbanded.last().unwrap().team.id,
            format!("disbanded-{:02}", 40 - DEFAULT_DISBANDED_TEAMS_LIMIT)
        );

        // Tiered ordering places all non-disbanded teams before disbanded teams.
        let first_disbanded_idx = details.iter().position(|d| d.team.is_disbanded()).unwrap();
        assert_eq!(first_disbanded_idx, 30);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_list_disbanded_team_details_pagination_and_backend_search() {
        use crate::models::{DeliveryPolicy, TaskStatus, TeamStatus};

        let dir = std::env::temp_dir().join(format!(
            "agent-teams-disbanded-page-{}",
            Uuid::new_v4()
        ));
        let db = Database::open(dir.join("data.db")).unwrap();

        db.upsert_project(&Project {
            id: "proj-1".into(),
            name: "demo".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 100,
        })
        .unwrap();

        // Active teams with overlapping keywords must never leak into disbanded queries.
        db.insert_team(&Team {
            id: "active-dsi".into(),
            title: "DSI-14 Active".into(),
            goal: "100%_wildcard active".into(),
            status: TeamStatus::Active.as_str().to_string(),
            max_handoff_rounds: 8,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: 90_000,
            updated_at: 90_000,
        })
        .unwrap();

        // 35 disbanded teams; oldest ones sit well beyond the default 24-item window.
        for i in 0..35i64 {
            let (title, goal) = match i {
                0 => ("DSI-14 Legacy Audit".to_string(), "Archived audit goal".to_string()),
                1 => ("Wildcard Escaping Check".to_string(), "Verify 100%_literal match".to_string()),
                2 => ("Wildcard Decoy".to_string(), "Verify 100Xliteral decoy".to_string()),
                3 => ("Member Search Target".to_string(), "Generic goal".to_string()),
                4 => ("Équipe Ümlaut Archive".to_string(), "Non-ASCII uppercase goal".to_string()),
                _ => (format!("Disbanded History #{i:02}"), format!("History goal {i}")),
            };
            db.insert_team(&Team {
                id: format!("hist-{i:02}"),
                title,
                goal,
                status: TeamStatus::Disbanded.as_str().to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 2,
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
                created_at: 2_000 + i,
                updated_at: 2_000 + i,
            })
            .unwrap();
        }

        // Attach a member to `hist-03` to verify backend search across member_name.
        db.insert_task(&Task {
            id: "task-member-delta".into(),
            project_id: "proj-1".into(),
            project_name: "demo".into(),
            title: "Review".into(),
            prompt: "review".into(),
            status: TaskStatus::Archived.as_str().to_string(),
            mode: "auto".into(),
            model: String::new(),
            provider: "claude".into(),
            isolation_type: "direct".into(),
            workdir: dir.to_string_lossy().to_string(),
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
            team_id: Some("hist-03".into()),
            member_name: "reviewer-delta".into(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: 2_003,
            created_at: 2_003,
            updated_at: 2_003,
        })
        .unwrap();

        // Page 1 & Page 2 pagination cover all 35 disbanded teams with zero overlap.
        let page1 = list_disbanded_team_details_for_db(&db, 20, 0, None).unwrap();
        assert_eq!(page1.total, 35);
        assert_eq!(page1.items.len(), 20);
        assert!(page1.has_more);
        assert_eq!(page1.items[0].team.id, "hist-34");

        let page2 = list_disbanded_team_details_for_db(&db, 20, 20, Some("   ")).unwrap();
        assert_eq!(page2.total, 35);
        assert_eq!(page2.items.len(), 15);
        assert!(!page2.has_more);
        assert_eq!(page2.items.last().unwrap().team.id, "hist-00");

        let ids_p1: HashSet<&str> = page1.items.iter().map(|d| d.team.id.as_str()).collect();
        let ids_p2: HashSet<&str> = page2.items.iter().map(|d| d.team.id.as_str()).collect();
        assert!(ids_p1.is_disjoint(&ids_p2));
        assert_eq!(ids_p1.len() + ids_p2.len(), 35);

        // Backend search finds older disbanded team beyond initial 24 window, excludes active team.
        let by_title = list_disbanded_team_details_for_db(&db, 24, 0, Some("dsi-14")).unwrap();
        assert_eq!(by_title.total, 1);
        assert!(!by_title.has_more);
        assert_eq!(by_title.items[0].team.id, "hist-00");

        // LIKE wildcard characters `%` and `_` are escaped literally.
        let by_wildcard =
            list_disbanded_team_details_for_db(&db, 24, 0, Some("100%_literal")).unwrap();
        assert_eq!(by_wildcard.total, 1);
        assert_eq!(by_wildcard.items[0].team.id, "hist-01");

        // Backend search matches member_name case-insensitively.
        let by_member = list_disbanded_team_details_for_db(&db, 24, 0, Some("DELTA")).unwrap();
        assert_eq!(by_member.total, 1);
        assert_eq!(by_member.items[0].team.id, "hist-03");

        // Non-ASCII uppercase characters remain intact (matching SQLite ASCII-only LOWER()).
        let by_unicode =
            list_disbanded_team_details_for_db(&db, 24, 0, Some("ÉQUIPE Ümlaut")).unwrap();
        assert_eq!(by_unicode.total, 1);
        assert_eq!(by_unicode.items[0].team.id, "hist-04");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
