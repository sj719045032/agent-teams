use crate::logging;
use crate::models::{
    CreateTeamInput, DispatchTaskInput, Task, Team, TeamDetail, TeamMessage,
};
use crate::orchestrator::Orchestrator;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use tauri::Emitter;
use uuid::Uuid;

pub const DEFAULT_MAX_HANDOFF_ROUNDS: i64 = 8;
pub const MAX_MEMBERS_PER_TEAM: usize = 8;

/// Normalizes a team member roster name into a clean lowercase slug (`a-z0-9-_`).
pub fn sanitize_member_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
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

/// Derives the isolated Worker Team MCP endpoint URL from the Master MCP URL:
/// `http://127.0.0.1:<port>/mcp/<token>` -> `http://127.0.0.1:<port>/mcp/team/<token>/<team_id>/<task_id>`.
pub fn derive_team_mcp_url(master_mcp_url: &str, team_id: &str, task_id: &str) -> Option<String> {
    let trimmed = master_mcp_url.trim().trim_end_matches('/');
    let (prefix, token) = trimmed.rsplit_once("/mcp/")?;
    if token.is_empty() || team_id.trim().is_empty() || task_id.trim().is_empty() {
        return None;
    }
    Some(format!(
        "{}/mcp/team/{}/{}/{}",
        prefix,
        token,
        team_id.trim(),
        task_id.trim()
    ))
}

impl Orchestrator {
    pub fn emit_teams_changed(&self) {
        if let Ok(details) = self.list_team_details() {
            let _ = self.app.emit("teams-updated", details);
        }
    }

    pub fn team_mcp_url_for_task(&self, team_id: &str, task_id: &str) -> Option<String> {
        let base = self.get_mcp_url();
        derive_team_mcp_url(&base, team_id, task_id)
    }

    pub fn build_team_peer_extra_dirs(
        &self,
        team_id: &str,
        self_task_id: &str,
        self_workdir: &str,
    ) -> Vec<String> {
        let Ok(members) = self.db.list_tasks_for_team(team_id) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        seen.insert(self_workdir.trim().to_string());
        let mut dirs = Vec::new();
        for m in members {
            if m.id == self_task_id {
                continue;
            }
            let wd = m.workdir.trim();
            if !wd.is_empty() && seen.insert(wd.to_string()) {
                dirs.push(wd.to_string());
            }
        }
        dirs
    }

    pub fn build_team_member_preamble(
        &self,
        team_id: &str,
        self_task_id: &str,
        member_name: &str,
    ) -> String {
        let Ok(Some(team)) = self.db.get_team(team_id) else {
            return String::new();
        };
        let members = self.db.list_tasks_for_team(team_id).unwrap_or_default();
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
你正在 Agent Teams 协作小队「{}」中工作（你的角色名：@{}）。\n\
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

    pub fn list_team_details(&self) -> Result<Vec<TeamDetail>> {
        let teams = self.db.list_teams(24)?;
        let mut out = Vec::with_capacity(teams.len());
        for team in teams {
            let members = self.db.list_tasks_for_team(&team.id)?;
            let messages = self.db.list_team_messages(&team.id, None, 120)?;
            out.push(TeamDetail {
                team,
                members,
                messages,
            });
        }
        Ok(out)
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

        let now = Utc::now().timestamp_millis();
        let team = Team {
            id: Uuid::new_v4().to_string(),
            title: title.clone(),
            goal: input.goal.trim().to_string(),
            status: "active".to_string(),
            max_handoff_rounds: input
                .max_handoff_rounds
                .unwrap_or(DEFAULT_MAX_HANDOFF_ROUNDS)
                .clamp(1, 30),
            handoff_rounds_used: 0,
            created_at: now,
            updated_at: now,
        };
        self.db.insert_team(&team)?;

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

        let roster_summary: Vec<String> = input
            .members
            .iter()
            .zip(normalized_names.iter())
            .map(|(m, name)| {
                let prov = m
                    .provider
                    .as_deref()
                    .unwrap_or("default");
                let ro = if m.read_only { " · 只读" } else { "" };
                format!("@{} ({}{})", name, prov, ro)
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

        for (member, norm_name) in input.members.into_iter().zip(normalized_names.into_iter()) {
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

            let mode = if member.read_only {
                Some("plan".to_string())
            } else {
                None
            };
            let task_title = member
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("@{} · {}", norm_name, title));

            let task = self.dispatch_task(DispatchTaskInput {
                project_id: member.project,
                title: task_title,
                prompt: member.prompt,
                isolation: member.isolation,
                mode,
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
            })?;

            name_to_task_id.insert(norm_name, task.id.clone());
            created_tasks.push(task);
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
    ) -> Result<TeamMessage> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("团队留言内容不能为空"));
        }
        let team = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        if team.status == "disbanded" {
            return Err(anyhow!("该协作小队已解散，无法继续发言"));
        }

        let members = self.db.list_tasks_for_team(team_id)?;
        let valid_names: Vec<String> = members
            .iter()
            .filter(|m| !m.member_name.is_empty())
            .map(|m| m.member_name.clone())
            .collect();
        let mentions = extract_mentions(trimmed, explicit_mentions, &valid_names);

        let artifact_summary = if include_diff {
            if let Some(tid) = sender_task_id {
                match self.get_task_diff(tid) {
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

        // User intervention automatically resets the handoff fuse so the team can continue
        if sender_name == "user" && team.status == "paused" {
            let _ = self.db.reset_team_handoff_rounds(team_id);
        }

        let msg = self.db.append_team_message(
            team_id,
            sender_task_id,
            sender_name,
            &mentions,
            trimmed,
            &artifact_summary,
        )?;
        if let Some(tid) = sender_task_id {
            let _ = self.db.update_task_last_read_team_seq(tid, msg.seq);
        }

        self.emit_teams_changed();
        self.trigger_team_mention_wakeups(team_id, &msg);
        Ok(msg)
    }

    pub fn disband_team(&self, team_id: &str) -> Result<Team> {
        let _ = self
            .db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("找不到协作小队: {}", team_id))?;
        let members = self.db.list_tasks_for_team(team_id)?;
        for m in members {
            if matches!(m.status.as_str(), "running" | "queued" | "waiting_input") {
                let _ = self.stop_task(&m.id);
            }
        }
        self.db.update_team_status(team_id, "disbanded")?;
        let _ = self.db.append_team_message(
            team_id,
            None,
            "system",
            &[],
            "小队已解散，所有活跃成员已停止。",
            "",
        );
        self.emit_teams_changed();
        self.db
            .get_team(team_id)?
            .ok_or_else(|| anyhow!("读取解散后的小队失败"))
    }

    fn trigger_team_mention_wakeups(&self, team_id: &str, msg: &TeamMessage) {
        if msg.mentions.is_empty() {
            return;
        }
        let Ok(Some(team)) = self.db.get_team(team_id) else {
            return;
        };
        if team.status != "active" {
            return;
        }

        let Ok(members) = self.db.list_tasks_for_team(team_id) else {
            return;
        };
        let mention_all = msg
            .mentions
            .iter()
            .any(|m| m.eq_ignore_ascii_case("all"));

        let targets: Vec<Task> = members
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
                matched && matches!(m.status.as_str(), "done" | "stopped")
            })
            .collect();

        if targets.is_empty() {
            return;
        }

        let is_human_or_master = matches!(msg.sender_name.as_str(), "user" | "master");
        if !is_human_or_master {
            if team.handoff_rounds_used >= team.max_handoff_rounds {
                let _ = self.db.update_team_status(team_id, "paused");
                let _ = self.db.append_team_message(
                    team_id,
                    None,
                    "system",
                    &["user".to_string()],
                    &format!(
                        "已达到小队自动互唤轮次上限（{}/{}），已触发熔断暂停以防循环消耗额度。请在团队留言板检查进展，发送任意指令即可恢复。",
                        team.handoff_rounds_used, team.max_handoff_rounds
                    ),
                    "",
                );
                self.emit_teams_changed();
                self.send_native_notification(
                    &format!("小队触发轮次熔断 · {}", team.title),
                    "已达到自动互唤上限并暂停，请打开团队留言板确认。",
                );
                return;
            }
            let _ = self.db.increment_team_handoff_rounds(team_id);
        }

        for target in targets {
            self.wake_team_member_with_unread(team_id, &target);
        }
        self.emit_teams_changed();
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
        let Ok(Some(team)) = self.db.get_team(team_id) else {
            return;
        };
        if team.status != "active" {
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

        if team.handoff_rounds_used >= team.max_handoff_rounds {
            let _ = self.db.update_team_status(team_id, "paused");
            let _ = self.db.append_team_message(
                team_id,
                None,
                "system",
                &["user".to_string()],
                &format!(
                    "已达到小队自动互唤轮次上限（{}/{}），暂不继续自动唤醒 @{}。请在团队留言板确认后继续。",
                    team.handoff_rounds_used, team.max_handoff_rounds, task.member_name
                ),
                "",
            );
            self.emit_teams_changed();
            return;
        }

        let _ = self.db.increment_team_handoff_rounds(team_id);
        self.wake_team_member_with_unread(team_id, &task);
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
        for m in &unread {
            let mut block = format!("[#{} @{}]: {}", m.seq, m.sender_name, m.content);
            if !m.artifact_summary.trim().is_empty() {
                block.push_str(&format!("\n  [附带改动摘要]\n  {}", m.artifact_summary));
            }
            lines.push(block);
        }

        let wake_prompt = format!(
            "<TEAM_BOARD_UPDATE>\n\
队友在团队留言板中 @了你（@{}），以下是未读消息：\n\n\
{}\n\n\
请结合你的职责处理上述请求；处理完毕后请调用 `team_post` 向相关队友或 `@user` 汇报结果（如有代码改动请传 `include_diff: true`）。\n\
</TEAM_BOARD_UPDATE>",
            target.member_name,
            lines.join("\n\n")
        );

        if let Err(e) = self.send_to_task(
            &target.id,
            wake_prompt,
            None,
            None,
            None,
            false,
            vec![],
        ) {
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
        assert_eq!(
            derive_team_mcp_url(
                "http://127.0.0.1:54321/mcp/sec-uuid",
                "team-1",
                "task-2"
            )
            .as_deref(),
            Some("http://127.0.0.1:54321/mcp/team/sec-uuid/team-1/task-2")
        );
        assert_eq!(derive_team_mcp_url("", "team-1", "task-2"), None);
    }
}
