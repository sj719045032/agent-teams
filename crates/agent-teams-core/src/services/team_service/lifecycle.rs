//! Team lifecycle convergence (`reconcile_team_lifecycle`), deterministic standby auto-handoff,
//! consolidated phase reporting, and team resumption (`resume_team`).

use super::TeamService;
use crate::git;
use crate::logging;
use crate::models::{
    Task, TaskStatus, Team, TeamConclusionSource, TeamDetail, TeamMessage, TeamStatus,
    VerificationReceipt, ISOLATION_SHARED,
};
use crate::services::delivery_service::DeliveryRuntime;
use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use crate::services::send_native_notification_if_enabled;
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::sync::Arc;

/// Pure deterministic synthesis of a team's structured Markdown conclusion when no explicit
/// `team_post(is_conclusion: true)` was posted during the current collaboration round.
///
/// Priority:
/// 1. Core narrative: latest non-system board message without pending `@mention` (if >= 80 chars),
///    otherwise last `done` reviewer (`access_mode == ReadOnly` or `isolation_type == "shared"`)
///    `final_summary`, otherwise aggregated `done` members' `final_summary`.
/// 2. Workspace changes & verification summary table (deduplicated per concrete workspace).
/// 3. Pause / blocker section when `!is_fully_completed`.
pub fn synthesize_team_conclusion(
    team: &Team,
    members: &[Task],
    messages: &[TeamMessage],
    latest_verifications: &HashMap<String, VerificationReceipt>,
    is_fully_completed: bool,
) -> String {
    let mut sections: Vec<String> = Vec::new();

    // 1. Core conclusion body
    let latest_settled_board = messages
        .iter()
        .rev()
        .find(|m| m.sender_name != "system" && m.mentions.is_empty() && !m.content.trim().is_empty());

    let core_body = if let Some(msg) = latest_settled_board.filter(|m| m.content.trim().chars().count() >= 80) {
        format!("### 核心结论（@{}）\n\n{}", msg.sender_name, msg.content.trim())
    } else if let Some(reviewer_summary) = members
        .iter()
        .rev()
        .find(|m| {
            m.has_status(TaskStatus::Done)
                && (m.access_mode.is_read_only() || m.isolation_type == ISOLATION_SHARED)
                && m.final_summary
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty())
        })
        .and_then(|m| {
            let name = if m.member_name.trim().is_empty() {
                m.title.as_str()
            } else {
                m.member_name.as_str()
            };
            m.final_summary
                .as_deref()
                .map(str::trim)
                .map(|s| format!("### 审查与验收结论（@{}）\n\n{}", name, s))
        })
    {
        reviewer_summary
    } else {
        let done_summaries: Vec<String> = members
            .iter()
            .filter(|m| m.has_status(TaskStatus::Done))
            .filter_map(|m| {
                let text = m.final_summary.as_deref()?.trim();
                if text.is_empty() {
                    return None;
                }
                let name = if m.member_name.trim().is_empty() {
                    m.title.as_str()
                } else {
                    m.member_name.as_str()
                };
                Some(format!("#### @{}\n\n{}", name, text))
            })
            .collect();
        if !done_summaries.is_empty() {
            format!("### 成员产出汇总\n\n{}", done_summaries.join("\n\n"))
        } else if let Some(msg) = latest_settled_board.or_else(|| {
            messages
                .iter()
                .rev()
                .find(|m| m.sender_name != "system" && !m.content.trim().is_empty())
        }) {
            format!("### 最新协作记录（@{}）\n\n{}", msg.sender_name, msg.content.trim())
        } else {
            let goal_str = if team.goal.trim().is_empty() {
                team.title.as_str()
            } else {
                team.goal.as_str()
            };
            format!("### 协作状态\n\n小队目标：{}", goal_str)
        }
    };
    sections.push(core_body);

    // 2. Deduplicated workspace summary table
    let mut seen_ws: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut ws_rows: Vec<String> = Vec::new();
    for m in members {
        if m.access_mode.is_read_only() || m.isolation_type == ISOLATION_SHARED {
            continue;
        }
        let key = format!("{}::{}", m.project_id, git::normalize_workdir_key(&m.workdir));
        if !seen_ws.insert(key) {
            continue;
        }
        let branch = m.branch_name.as_deref().unwrap_or("-");
        let diff_str = format!(
            "{} 文件 (+{} -{})",
            m.diff_files_count, m.diff_additions, m.diff_deletions
        );
        let verify_str = match latest_verifications.get(&m.id) {
            Some(r) if r.passed => "已通过".to_string(),
            Some(_) => "未通过".to_string(),
            None => "未运行".to_string(),
        };
        let pr_str = m
            .pr_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|u| format!("[PR]({})", u))
            .unwrap_or_else(|| "-".to_string());
        ws_rows.push(format!(
            "| {} | `{}` | {} | {} | {} |",
            m.project_name, branch, diff_str, verify_str, pr_str
        ));
    }
    if !ws_rows.is_empty() {
        sections.push(format!(
            "### 工作区改动与验证摘要\n\n| 仓库 | 分支 | 代码改动 | 验证门禁 | PR |\n|---|---|---|---|---|\n{}",
            ws_rows.join("\n")
        ));
    }

    // 3. Pause / blocker details when not fully completed
    if !is_fully_completed {
        let mut issues: Vec<String> = Vec::new();
        for m in members {
            let name = if m.member_name.trim().is_empty() {
                m.title.as_str()
            } else {
                m.member_name.as_str()
            };
            if m.has_status(TaskStatus::Error) {
                let err = m
                    .error_message
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("执行失败");
                issues.push(format!("- **@{}**（出错）：{}", name, err));
            } else if m.has_status(TaskStatus::Stopped) {
                issues.push(format!("- **@{}**（已中止）：{}", name, m.latest_step_text));
            } else if m.has_status(TaskStatus::Standby) {
                issues.push(format!("- **@{}**（待命未唤醒）：尚未收到交接 `@mention`", name));
            }
        }
        if !issues.is_empty() {
            sections.push(format!("### 暂停 / 阻塞原因\n\n{}", issues.join("\n")));
        }
    }

    sections.join("\n\n")
}

enum TeamPostAction {
    WakeStandby(Vec<Task>),
    CompletedGovernance {
        team: Box<Team>,
        members: Vec<Task>,
        base_detail: String,
    },
    None,
}

impl TeamService {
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
            match self
                .task_service
                .send_to_task(&member.id, prompt, None, None, None, false, vec![])
            {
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
            if members.is_empty() || members.iter().any(Task::is_live) {
                return;
            }
            if self.has_unconsumed_team_mention(team_id, &members) {
                return;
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
                if let Some(targets) =
                    self.try_auto_handoff_to_standby_locked(team_id, &members, &standby_members)
                {
                    TeamPostAction::WakeStandby(targets)
                } else {
                    if !self
                        .db
                        .update_team_status_if(
                            team_id,
                            TeamStatus::Active.as_str(),
                            TeamStatus::Paused.as_str(),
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
                        false,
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
                        team: Box::new(team),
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
                        *team,
                        members,
                        base_detail,
                    );
            }
            TeamPostAction::None => {}
        }
    }

    fn has_unconsumed_team_mention(&self, team_id: &str, members: &[Task]) -> bool {
        for m in members {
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
                    return true;
                }
            }
        }
        false
    }

    fn try_auto_handoff_to_standby_locked(
        &self,
        team_id: &str,
        members: &[Task],
        standby_members: &[&Task],
    ) -> Option<Vec<Task>> {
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

        if done_writable.is_empty() {
            return None;
        }

        let Ok(Some((round_used, max_rounds))) =
            self.db.try_increment_team_handoff_rounds(team_id)
        else {
            return None;
        };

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
                    name, m.diff_files_count, m.diff_additions, m.diff_deletions, truncated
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
        Some(standby_members.iter().copied().cloned().collect())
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

        let recent_board_msgs = self
            .db
            .list_team_messages(team_id, None, 60)
            .unwrap_or_default();
        let latest_board_msg = recent_board_msgs
            .iter()
            .rev()
            .find(|m| m.sender_name != "system")
            .cloned();

        // Persist a deterministic conclusion unless a fresh explicit `is_conclusion` board
        // post already covers the current round (i.e. posted after the latest user/master trigger).
        let latest_round_trigger_ts = recent_board_msgs
            .iter()
            .rev()
            .find(|m| matches!(m.sender_name.as_str(), "user" | "master") && !m.mentions.is_empty())
            .map(|m| m.created_at)
            .unwrap_or(0);
        let has_fresh_explicit_conclusion = team.conclusion_source
            == TeamConclusionSource::ExplicitBoard
            && !team.conclusion_markdown.trim().is_empty()
            && team.conclusion_updated_at.unwrap_or(0) >= latest_round_trigger_ts;
        if !has_fresh_explicit_conclusion {
            let mut verifications: HashMap<String, VerificationReceipt> = HashMap::new();
            for m in members {
                if let Ok(Some(r)) = self.db.get_latest_verification_receipt(&m.id) {
                    verifications.insert(m.id.clone(), r);
                }
            }
            let synthesized = synthesize_team_conclusion(
                team,
                members,
                &recent_board_msgs,
                &verifications,
                is_fully_completed,
            );
            let _ = self.db.update_team_conclusion(
                team_id,
                &synthesized,
                TeamConclusionSource::AutoSynthesized,
                "system",
            );
            let _ = self.task_context_service.materialize_team_output(team_id);
        }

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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use std::sync::Mutex;
    use uuid::Uuid;

    #[tokio::test]
    async fn test_headless_orchestrator_reconciles_team_lifecycle_without_tauri() {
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
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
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
            team_id: Some("team-lifecycle-1".into()),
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
        db.insert_task(&mk_member("m1", "reader-agy", "done", "direct"))
            .unwrap();
        db.insert_task(&mk_member("m2", "reviewer-claude", "standby", "shared"))
            .unwrap();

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
    async fn test_reconcile_team_lifecycle_auto_handoff_wakes_standby_and_respects_fuse() {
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
            conclusion_markdown: String::new(),
            conclusion_source: crate::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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
            merged_pr_head_sha: None,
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
            access_mode: crate::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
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

    #[tokio::test]
    async fn test_team_conclusion_explicit_board_precedence_and_auto_synthesis() {
        struct NoopHost;
        impl HostBridge for NoopHost {
            fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
            fn notify(&self, _title: &str, _body: &str) {}
        }

        let tmp = std::env::temp_dir().join(format!("agent-teams-concl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let db = Arc::new(Database::open(tmp.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        db.upsert_project(&crate::models::Project {
            id: "p-concl".into(),
            name: "demo-repo".into(),
            path: tmp.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

        // Case 1: Explicit `team_post(is_conclusion: true)` takes precedence over auto-synthesis
        db.insert_team(&Team {
            id: "team-concl-exp".into(),
            title: "显式结项小队".into(),
            goal: "完成审查".into(),
            status: "active".into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        let dev1 = Task {
            id: "t-c1-dev".into(),
            project_id: "p-concl".into(),
            project_name: "demo-repo".into(),
            title: "Dev".into(),
            prompt: "code".into(),
            status: "done".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: tmp.to_string_lossy().to_string(),
            branch_name: Some("feat/c1".into()),
            base_branch: Some("main".into()),
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: crate::models::default_step_kind(),
            final_summary: Some("Implemented feature".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 3,
            diff_additions: 45,
            diff_deletions: 10,
            team_id: Some("team-concl-exp".into()),
            member_name: "reviewer".into(),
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
        db.insert_task(&dev1).unwrap();

        let posted = orch
            .post_team_message_with_conclusion(
                "team-concl-exp",
                Some("t-c1-dev"),
                "reviewer",
                &[],
                "## 最终结项结论\n所有审查项通过，无阻断风险。",
                false,
                &[],
                true,
            )
            .unwrap();
        assert!(posted.is_conclusion);

        orch.reconcile_team_lifecycle("team-concl-exp");
        let settled_exp = db.get_team("team-concl-exp").unwrap().unwrap();
        assert_eq!(settled_exp.status, "completed");
        assert_eq!(
            settled_exp.conclusion_source,
            TeamConclusionSource::ExplicitBoard
        );
        assert_eq!(settled_exp.conclusion_author, "reviewer");
        assert!(settled_exp.conclusion_markdown.contains("所有审查项通过"));

        // Case 2: No explicit conclusion -> convergence deterministically auto-synthesizes
        db.insert_team(&Team {
            id: "team-concl-auto".into(),
            title: "自动汇总小队".into(),
            goal: "修复 Bug".into(),
            status: "active".into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        let mut dev2 = dev1.clone();
        dev2.id = "t-c2-dev".into();
        dev2.team_id = Some("team-concl-auto".into());
        dev2.member_name = "coder".into();
        dev2.final_summary = Some("修复了共享工作区 Diff 解析逻辑".into());
        db.insert_task(&dev2).unwrap();

        orch.reconcile_team_lifecycle("team-concl-auto");
        let settled_auto = db.get_team("team-concl-auto").unwrap().unwrap();
        assert_eq!(settled_auto.status, "completed");
        assert_eq!(
            settled_auto.conclusion_source,
            TeamConclusionSource::AutoSynthesized
        );
        assert!(settled_auto
            .conclusion_markdown
            .contains("修复了共享工作区 Diff 解析逻辑"));
        assert!(settled_auto.conclusion_markdown.contains("demo-repo"));
        assert!(settled_auto.conclusion_markdown.contains("feat/c1"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
