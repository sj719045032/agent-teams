//! Team collaboration board posting, `@mention` fuse enforcement, idle-mention sweep, and
//! unread message wakeup dispatch.

use super::{extract_mentions, TeamService};
use crate::logging;
use crate::models::{Task, TaskStatus, Team, TeamConclusionSource, TeamMessage, TeamStatus};
use crate::services::send_native_notification_if_enabled;
use anyhow::{anyhow, Result};
use std::collections::HashSet;

impl TeamService {
    #[allow(clippy::too_many_arguments)]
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
        self.post_team_message_with_conclusion(
            team_id,
            sender_task_id,
            sender_name,
            explicit_mentions,
            content,
            include_diff,
            attachment_ids,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn post_team_message_with_conclusion(
        &self,
        team_id: &str,
        sender_task_id: Option<&str>,
        sender_name: &str,
        explicit_mentions: &[String],
        content: &str,
        include_diff: bool,
        attachment_ids: &[String],
        is_conclusion: bool,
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
        let artifact_summary = self.build_optional_diff_snapshot(include_diff, sender_task_id);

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

            let msg = self.db.append_team_message_full(
                team_id,
                sender_task_id,
                sender_name,
                &mentions,
                &effective_content,
                &artifact_summary,
                &resolved_attachments,
                is_conclusion,
            )?;
            if is_conclusion {
                let _ = self.db.update_team_conclusion(
                    team_id,
                    &effective_content,
                    TeamConclusionSource::ExplicitBoard,
                    sender_name,
                );
                let _ = self.task_context_service.materialize_team_output(team_id);
            }
            if let Some(tid) = sender_task_id {
                let _ = self.db.update_task_last_read_team_seq(tid, msg.seq);
            }

            let (wake_targets, fuse_tripped_title) =
                self.resolve_board_wake_targets_locked(&team, effective_status, members, &msg);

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

    fn build_optional_diff_snapshot(
        &self,
        include_diff: bool,
        sender_task_id: Option<&str>,
    ) -> String {
        if !include_diff {
            return String::new();
        }
        let Some(tid) = sender_task_id else {
            return String::new();
        };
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
    }

    fn resolve_board_wake_targets_locked(
        &self,
        team: &Team,
        effective_status: Option<TeamStatus>,
        members: Vec<Task>,
        msg: &TeamMessage,
    ) -> (Vec<Task>, Option<String>) {
        if msg.mentions.is_empty() || effective_status != Some(TeamStatus::Active) {
            return (Vec::new(), None);
        }

        let mention_all = msg.mentions.iter().any(|m| m.eq_ignore_ascii_case("all"));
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

        if candidates.is_empty() {
            return (Vec::new(), None);
        }

        let is_human_or_master = matches!(msg.sender_name.as_str(), "user" | "master");
        if is_human_or_master {
            return (candidates, None);
        }

        match self.db.try_increment_team_handoff_rounds(&team.id) {
            Ok(Some(_)) => (candidates, None),
            Ok(None) => {
                let tripped = if self
                    .db
                    .update_team_status_if(
                        &team.id,
                        TeamStatus::Active.as_str(),
                        TeamStatus::Paused.as_str(),
                    )
                    .unwrap_or(false)
                {
                    let _ = self.db.append_team_message(
                        &team.id,
                        None,
                        "system",
                        &["user".to_string()],
                        &format!(
                            "已达到小队自动互唤轮次上限（{}/{}），已触发熔断暂停以防循环消耗额度。请在团队留言板检查进展，发送任意指令即可恢复。",
                            team.max_handoff_rounds, team.max_handoff_rounds
                        ),
                        "",
                    );
                    Some(team.title.clone())
                } else {
                    None
                };
                (Vec::new(), tripped)
            }
            Err(e) => {
                logging::warn(
                    "team",
                    &format!("递增小队 {} 互唤轮次失败: {}", team.id, e),
                );
                (Vec::new(), None)
            }
        }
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

            let cursor = self.db.get_task_last_read_team_seq(&task.id).unwrap_or(0);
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

    pub(super) fn wake_team_member_with_unread(&self, team_id: &str, target: &Task) {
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
                &format!(
                    "唤醒小队成员 @{} ({}) 失败: {}",
                    target.member_name, target.id, e
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::Attachment;
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_post_team_message_persists_and_forwards_attachments() {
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
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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
}
