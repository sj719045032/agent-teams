//! Zero-LLM `/status` fast path detection and localized reply synthesis.

use crate::i18n;
use crate::models::{Project, Task, TaskStatus, Team, TeamStatus};

fn strip_leading_status_tag(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("[/status]")
        .or_else(|| trimmed.strip_prefix("[/STATUS]"))
    {
        return rest.trim();
    }
    if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/status"))
    {
        let rest = &trimmed[7..];
        if rest.is_empty() || rest.chars().next().is_some_and(|c| c.is_whitespace()) {
            return rest.trim();
        }
    }
    trimmed
}

/// Returns `true` when the user sent a pure `/status` invocation with no attachments and no
/// custom follow-up question, eligible for the zero-LLM Rust fast path.
pub(crate) fn is_pure_status_fast_path(
    normalized_skill_id: Option<&str>,
    raw_content: &str,
    has_attachments: bool,
    locale: i18n::Locale,
    projects: &[Project],
) -> bool {
    if has_attachments {
        return false;
    }
    if normalized_skill_id.map(|s| s.eq_ignore_ascii_case("status")) != Some(true) {
        return false;
    }
    let remainder = strip_leading_status_tag(raw_content);
    if remainder.is_empty() {
        return true;
    }

    for loc in [locale, i18n::Locale::ZhCn, i18n::Locale::EnUs] {
        if let Some(default_display) = crate::skills::default_display_text("status", loc, projects)
        {
            let seed = strip_leading_status_tag(&default_display);
            if !seed.is_empty() && remainder == seed {
                return true;
            }
        }
    }
    false
}

/// Builds the localized zero-LLM `/status` response with clean text, structured `ui_cards`,
/// and natural-language `next_actions` (zero UUIDs, zero XML string encoding).
pub(crate) fn build_fast_status_reply(
    locale: i18n::Locale,
    projects: &[Project],
    tasks: &[Task],
    teams: &[Team],
    pending_approvals_count: usize,
) -> crate::directives::ExtractedMasterDirectives {
    let projects_count = projects.len();
    let standalone: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.team_id.is_none() && t.status_enum() != Some(TaskStatus::Archived))
        .collect();
    let active_teams: Vec<&Team> = teams
        .iter()
        .filter(|t| t.status_enum() != Some(TeamStatus::Disbanded))
        .collect();

    let standalone_count = standalone.len();
    let active_teams_count = active_teams.len();

    let running_count = standalone
        .iter()
        .filter(|t| matches!(t.status_enum(), Some(TaskStatus::Running | TaskStatus::Queued)))
        .count();
    let waiting_count = standalone
        .iter()
        .filter(|t| t.status_enum() == Some(TaskStatus::WaitingInput))
        .count()
        .max(pending_approvals_count);
    let error_tasks: Vec<&Task> = standalone
        .iter()
        .copied()
        .filter(|t| t.status_enum() == Some(TaskStatus::Error))
        .collect();
    let error_count = error_tasks.len();
    let done_count = standalone
        .iter()
        .filter(|t| t.status_enum() == Some(TaskStatus::Done))
        .count();
    let completed_teams_count = active_teams
        .iter()
        .filter(|t| t.status_enum() == Some(TeamStatus::Completed))
        .count();

    let summary = format_status_summary(
        locale,
        projects_count,
        standalone_count,
        active_teams_count,
        running_count,
        waiting_count,
        error_count,
        done_count,
    );
    let actions = build_status_next_actions(
        locale,
        projects_count,
        done_count,
        completed_teams_count,
        error_tasks.first().copied(),
    );

    crate::directives::ExtractedMasterDirectives {
        clean_text: summary,
        ui_cards: vec![serde_json::json!({ "type": "tasks", "filter": "active" })],
        next_actions: actions,
    }
}

#[allow(clippy::too_many_arguments)]
fn format_status_summary(
    locale: i18n::Locale,
    projects_count: usize,
    standalone_count: usize,
    active_teams_count: usize,
    running_count: usize,
    waiting_count: usize,
    error_count: usize,
    done_count: usize,
) -> String {
    match locale {
        i18n::Locale::ZhCn => {
            let mut details: Vec<String> = Vec::new();
            if running_count > 0 {
                details.push(format!("运行中 {}", running_count));
            }
            if waiting_count > 0 {
                details.push(format!("待处理/审批 {}", waiting_count));
            }
            if error_count > 0 {
                details.push(format!("报错 {}", error_count));
            }
            if done_count > 0 {
                details.push(format!("已完成 {}", done_count));
            }
            if details.is_empty() {
                format!(
                    "当前已接入 {} 个项目，共 {} 个独立任务、{} 个协作小队，工作台空闲。",
                    projects_count, standalone_count, active_teams_count
                )
            } else {
                format!(
                    "当前已接入 {} 个项目，共 {} 个独立任务、{} 个协作小队（{}）。",
                    projects_count,
                    standalone_count,
                    active_teams_count,
                    details.join("、")
                )
            }
        }
        i18n::Locale::EnUs => {
            let p_word = if projects_count == 1 {
                "project"
            } else {
                "projects"
            };
            let t_word = if standalone_count == 1 {
                "task"
            } else {
                "tasks"
            };
            let team_word = if active_teams_count == 1 {
                "team"
            } else {
                "teams"
            };
            let mut details: Vec<String> = Vec::new();
            if running_count > 0 {
                details.push(format!("{} running", running_count));
            }
            if waiting_count > 0 {
                details.push(format!("{} needing attention", waiting_count));
            }
            if error_count > 0 {
                details.push(format!("{} failed", error_count));
            }
            if done_count > 0 {
                details.push(format!("{} done", done_count));
            }
            if details.is_empty() {
                format!(
                    "Workspace has {} {}, {} standalone {}, and {} active {} — currently idle.",
                    projects_count, p_word, standalone_count, t_word, active_teams_count, team_word
                )
            } else {
                format!(
                    "Workspace has {} {}, {} standalone {}, and {} active {} ({}).",
                    projects_count,
                    p_word,
                    standalone_count,
                    t_word,
                    active_teams_count,
                    team_word,
                    details.join(", ")
                )
            }
        }
    }
}

fn build_status_next_actions(
    locale: i18n::Locale,
    projects_count: usize,
    done_count: usize,
    completed_teams_count: usize,
    first_error_task: Option<&Task>,
) -> Vec<crate::directives::NextActionChip> {
    let mut actions: Vec<crate::directives::NextActionChip> = Vec::new();
    match locale {
        i18n::Locale::ZhCn => {
            if done_count > 0 || completed_teams_count > 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "归档并清理工作区".to_string(),
                    prompt: "[/clean] 归档已完成任务，并检查可安全清理的临时工作区与已结束协作小队"
                        .to_string(),
                    send: true,
                });
            }
            if let Some(err_task) = first_error_task {
                actions.push(crate::directives::NextActionChip {
                    label: "排查报错任务".to_string(),
                    prompt: format!(
                        "查看项目 {} 中《{}》的报错详情并给出修复建议",
                        err_task.project_name, err_task.title
                    ),
                    send: true,
                });
            }
            if projects_count == 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "扫描本地仓库".to_string(),
                    prompt: "帮我扫描本地代码仓库目录：~/".to_string(),
                    send: false,
                });
            } else {
                actions.push(crate::directives::NextActionChip {
                    label: "查看已接入项目".to_string(),
                    prompt: "查看所有已接入的项目列表".to_string(),
                    send: true,
                });
            }
            if actions.len() < 3 {
                actions.push(crate::directives::NextActionChip {
                    label: "派发新任务".to_string(),
                    prompt: "帮我在项目中处理一个新任务：".to_string(),
                    send: false,
                });
            }
        }
        i18n::Locale::EnUs => {
            if done_count > 0 || completed_teams_count > 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "Archive & Clean".to_string(),
                    prompt: "[/clean] Archive completed tasks and list cleanable worktrees and finished teams".to_string(),
                    send: true,
                });
            }
            if let Some(err_task) = first_error_task {
                actions.push(crate::directives::NextActionChip {
                    label: "Inspect Failed Task".to_string(),
                    prompt: format!(
                        "Inspect why \"{}\" in {} failed and suggest a fix",
                        err_task.title, err_task.project_name
                    ),
                    send: true,
                });
            }
            if projects_count == 0 {
                actions.push(crate::directives::NextActionChip {
                    label: "Scan Local Repos".to_string(),
                    prompt: "Scan my local code repositories under ~/".to_string(),
                    send: false,
                });
            } else {
                actions.push(crate::directives::NextActionChip {
                    label: "Show Projects".to_string(),
                    prompt: "Show all connected projects".to_string(),
                    send: true,
                });
            }
            if actions.len() < 3 {
                actions.push(crate::directives::NextActionChip {
                    label: "Dispatch New Task".to_string(),
                    prompt: "Start a new task in a project: ".to_string(),
                    send: false,
                });
            }
        }
    }
    actions.truncate(3);
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_is_pure_status_fast_path_detection() {
        assert!(is_pure_status_fast_path(
            Some("status"),
            "",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "   ",
            false,
            i18n::Locale::EnUs,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "/status",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "[/status]",
            false,
            i18n::Locale::EnUs,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "巡检当前全局进度：汇总活跃任务、协作小队与待决策/审批事项",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(is_pure_status_fast_path(
            Some("status"),
            "[/status] Summarize active tasks, teams, and anything waiting for my approval or review",
            false,
            i18n::Locale::EnUs,
            &[]
        ));

        assert!(!is_pure_status_fast_path(
            Some("status"),
            "",
            true,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(!is_pure_status_fast_path(
            None,
            "/status",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(!is_pure_status_fast_path(
            Some("clean"),
            "",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
        assert!(!is_pure_status_fast_path(
            Some("status"),
            "只看 demo 项目的报错任务",
            false,
            i18n::Locale::ZhCn,
            &[]
        ));
    }

    #[test]
    fn test_build_fast_status_reply_counts_separately_and_has_no_uuids() {
        let proj_uuid = "11111111-2222-3333-4444-555555555555";
        let task_uuid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let team_uuid = "99999999-8888-7777-6666-555555555555";
        let projects = vec![Project {
            id: proj_uuid.to_string(),
            name: "alpha".to_string(),
            path: "/tmp/alpha".to_string(),
            description: String::new(),
            default_mode: "auto".to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: None,
            delivery_policy: crate::models::DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: 1,
        }];
        let make_t = |id: &str, status: TaskStatus, team_id: Option<&str>| Task {
            id: id.to_string(),
            project_id: proj_uuid.to_string(),
            project_name: "alpha".to_string(),
            title: format!("任务{}", id),
            prompt: String::new(),
            status: status.as_str().to_string(),
            mode: "auto".to_string(),
            model: String::new(),
            provider: "agy".to_string(),
            isolation_type: "worktree".to_string(),
            workdir: "/tmp/alpha".to_string(),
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
            team_id: team_id.map(|s| s.to_string()),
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
        };
        let tasks = vec![
            make_t(task_uuid, TaskStatus::Running, None),
            make_t("t-err", TaskStatus::Error, None),
            make_t("t-done", TaskStatus::Done, None),
            make_t("t-team-member", TaskStatus::Running, Some(team_uuid)),
        ];
        let teams = vec![
            Team {
                id: team_uuid.to_string(),
                title: "写审小队".to_string(),
                goal: String::new(),
                status: TeamStatus::Active.as_str().to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 1,
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
                created_at: 1,
                updated_at: 1,
            },
            Team {
                id: "t-disbanded".to_string(),
                title: "旧小队".to_string(),
                goal: String::new(),
                status: TeamStatus::Disbanded.as_str().to_string(),
                max_handoff_rounds: 8,
                handoff_rounds_used: 0,
                conclusion_markdown: String::new(),
                conclusion_source: crate::models::TeamConclusionSource::None,
                conclusion_author: String::new(),
                conclusion_updated_at: None,
                created_at: 1,
                updated_at: 1,
            },
        ];

        let zh = build_fast_status_reply(i18n::Locale::ZhCn, &projects, &tasks, &teams, 1);
        assert!(zh.clean_text.contains("1 个项目"));
        assert!(zh.clean_text.contains("3 个独立任务"));
        assert!(zh.clean_text.contains("1 个协作小队"));
        assert!(!zh.clean_text.contains("<ui_cards>"));
        assert!(!zh.clean_text.contains("<next_actions>"));
        assert_eq!(zh.ui_cards, vec![json!({"type": "tasks", "filter": "active"})]);
        assert!(!zh.next_actions.is_empty());
        assert!(!zh.clean_text.contains(proj_uuid));
        assert!(!zh.clean_text.contains(task_uuid));
        assert!(!zh.clean_text.contains(team_uuid));

        let en = build_fast_status_reply(i18n::Locale::EnUs, &projects, &tasks, &teams, 0);
        assert!(en.clean_text.contains("1 project"));
        assert!(en.clean_text.contains("3 standalone tasks"));
        assert!(en.clean_text.contains("1 active team"));
        assert_eq!(en.ui_cards, vec![json!({"type": "tasks", "filter": "active"})]);
        assert!(!en.next_actions.is_empty());
    }
}
