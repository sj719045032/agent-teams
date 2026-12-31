//! End-to-end integration tests for automated upstream task/team context handoff across
//! `dispatch_task`, `create_team` (including standby members & external `depends_on`),
//! read-only artifact materialization, `--add-dir` mounting, `Events != Prompts` isolation,
//! slash-command preservation, and write-protection invariants.

#[cfg(unix)]
mod unix_e2e {
    use agent_teams_core::db::Database;
    use agent_teams_core::host::NoopHostBridge;
    use agent_teams_core::models::{
        AppSettings, CreateTeamInput, CreateTeamMemberInput, DeliveryPolicy, DispatchTaskInput,
        Project, Task, TaskStatus, WorkspaceAccessMode,
    };
    use agent_teams_core::orchestrator::Orchestrator;
    use agent_teams_core::services::task_service::TaskDispatchOptions;
    use agent_teams_core::worker::permission::WorkspaceWritePolicy;
    use chrono::Utc;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use uuid::Uuid;

    /// Creates a mock `agy acp` executable that:
    /// - Records CLI argv (`ARGS: ...`) and full `session/prompt` JSON (`PROMPT: ...`) to `log_file`
    /// - If `gate_file` is supplied and the prompt contains `WAIT_FOR_GATE_TOKEN`, polls until
    ///   `gate_file` appears before emitting a deterministic assistant response and `end_turn`.
    fn write_mock_agy_cli(dir: &Path, log_file: &Path, gate_file: Option<&Path>) -> PathBuf {
        let stub = dir.join("mock-context-agy.sh");
        let gate_str = gate_file
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let body = format!(
            r#"#!/bin/sh
LOG_FILE="{}"
GATE_FILE="{}"
printf 'ARGS:%s\n' "$*" >> "$LOG_FILE"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"mock-sess-%s"}}}}\n' "$id" "$$"
      ;;
    *'"method":"session/set_mode"'*|*'"method":"session/set_model"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf 'PROMPT:%s\n' "$line" >> "$LOG_FILE"
      case "$line" in
        *WAIT_FOR_GATE_TOKEN*)
          if [ -n "$GATE_FILE" ]; then
            while [ ! -f "$GATE_FILE" ]; do
              sleep 0.05
            done
          fi
          printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"mock-sess-%s","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"DYNAMIC_DEP_CONCLUSION_GAMMA: 外部前置调研已完成并自动落盘。"}}}}}}}}\n' "$$"
          ;;
      esac
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
            log_file.to_string_lossy(),
            gate_str
        );
        std::fs::write(&stub, body).unwrap();
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();
        stub
    }

    fn init_temp_git_repo(repo_dir: &Path) {
        std::fs::create_dir_all(repo_dir).unwrap();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(repo_dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@local")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@local")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        std::fs::write(repo_dir.join("README.md"), "# demo\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);
    }

    fn seed_project(db: &Database, id: &str, name: &str, path: &Path) -> Project {
        let proj = Project {
            id: id.into(),
            name: name.into(),
            path: path.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: Utc::now().timestamp_millis(),
        };
        db.upsert_project(&proj).unwrap();
        proj
    }

    fn seed_task(
        db: &Database,
        project: &Project,
        id: &str,
        title: &str,
        status: &str,
        summary: Option<&str>,
    ) -> Task {
        let now = Utc::now().timestamp_millis();
        let task = Task {
            id: id.into(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            title: title.into(),
            prompt: "只读调研分析".into(),
            status: status.into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "direct".into(),
            workdir: project.path.clone(),
            branch_name: None,
            base_branch: None,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: status.into(),
            latest_step_kind: agent_teams_core::models::default_step_kind(),
            final_summary: summary.map(str::to_string),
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
            access_mode: WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        db.insert_task(&task).unwrap();
        task
    }

    async fn wait_for_task_done(db: &Database, task_id: &str, timeout: Duration) -> Task {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(t) = db.get_task(task_id).unwrap() {
                if t.has_status(TaskStatus::Done) {
                    return t;
                }
                assert_ne!(
                    t.status, "error",
                    "task {} failed unexpectedly: {:?}",
                    task_id, t.error_message
                );
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        panic!(
            "timed out waiting for task {} to reach done (current: {:?})",
            task_id,
            db.get_task(task_id).unwrap().map(|t| t.status)
        );
    }

    #[tokio::test]
    async fn test_dispatch_task_context_from_task_ids_injects_handoff_preserves_slash_and_protects_artifact()
    {
        let root = std::env::temp_dir().join(format!("baton-ctx-dispatch-{}", Uuid::new_v4()));
        let repo_dir = root.join("repo");
        init_temp_git_repo(&repo_dir);
        let log_file = root.join("cli.log");
        let stub = write_mock_agy_cli(&root, &log_file, None);

        let db = Arc::new(Database::open(root.join("test.db")).unwrap());
        db.save_settings(&AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            ..AppSettings::default()
        })
        .unwrap();
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let proj = seed_project(&db, "proj-ctx-1", "ctx-repo", &repo_dir);

        // Long structured research report (> 3500 chars) to exercise smart excerpt + artifact file
        let mut long_report = String::from("# 调研背景\n分析任务上下文断层问题。\n\n## 详细排查\n");
        for i in 0..120 {
            long_report.push_str(&format!(
                "排查发现 #{}: create_team 与 dispatch_task 需要统一上下文透传机制。\n",
                i
            ));
        }
        long_report.push_str(
            "\n## 最终拍板结论\nMUST_FOLLOW_DECISION_ALPHA: 采用 TaskContextService 在冷启动动态注入。\n",
        );

        let research_task = seed_task(
            &db,
            &proj,
            "research-alpha-001",
            "架构调研报告",
            "done",
            Some(&long_report),
        );

        // Dispatch downstream task with leading `/swarm` slash command + `context_from_task_ids` (prefix!)
        let down = orch
            .dispatch_task_with_options(
                DispatchTaskInput {
                    project_id: proj.id.clone(),
                    title: "实施自动透传".into(),
                    prompt: "/swarm 按调研方案完成实现".into(),
                    isolation: None,
                    mode: None,
                    model: None,
                    provider: Some("agy".into()),
                    attachment_ids: vec![],
                    depends_on: vec![],
                    allow_mode_escalation: false,
                    native_team: true,
                    team_id: None,
                    member_name: None,
                    share_workdir_from_task_id: None,
                    extra_dirs: vec![],
                    start_immediately: true,
                },
                TaskDispatchOptions {
                    context_from_task_ids: vec!["research-alpha".into()],
                    ..TaskDispatchOptions::default()
                },
            )
            .unwrap();

        let down_done = wait_for_task_done(&db, &down.id, Duration::from_secs(10)).await;
        let artifact_path = orch
            .task_context_service
            .task_output_path(&research_task.id);
        assert!(artifact_path.is_file());
        let artifact_str = artifact_path.to_string_lossy().to_string();
        assert!(std::fs::read_to_string(&artifact_path)
            .unwrap()
            .contains("MUST_FOLLOW_DECISION_ALPHA"));

        // Events != Prompts invariant: DB prompt & task_events must NEVER contain XML wrapper
        assert_eq!(down_done.prompt, "/swarm 按调研方案完成实现");
        let events = db.list_task_events(&down.id, 50).unwrap();
        assert!(events
            .iter()
            .all(|e| !e.content.contains("<UPSTREAM_HANDOFF>")));
        assert!(events
            .iter()
            .any(|e| e.event_type == "dispatch" && e.content.contains("架构调研报告")));

        // Verify mock CLI received `--add-dir <task_outputs_root>` AND prompt starting with `/swarm `
        let log_text = std::fs::read_to_string(&log_file).unwrap();
        let outputs_root_str = db.task_outputs_root().to_string_lossy().to_string();
        assert!(
            log_text.contains(&format!("--add-dir {}", outputs_root_str)),
            "expected CLI to receive read-only --add-dir for task_outputs_root, log:\n{}",
            log_text
        );
        let prompt_line = log_text
            .lines()
            .find(|l| l.starts_with("PROMPT:"))
            .expect("expected PROMPT line in mock log");
        let rpc_json: serde_json::Value =
            serde_json::from_str(prompt_line.trim_start_matches("PROMPT:")).unwrap();
        let sent_text = rpc_json["params"]["prompt"][0]["text"]
            .as_str()
            .expect("expected prompt text");
        assert!(
            sent_text.trim_start().starts_with("/swarm 按调研方案完成实现"),
            "native /swarm slash command must remain at position 0: {}",
            sent_text
        );
        assert!(sent_text.contains("<UPSTREAM_HANDOFF>"));
        assert!(sent_text.contains("MUST_FOLLOW_DECISION_ALPHA"));
        assert!(sent_text.contains(&artifact_str));
        assert!(sent_text.contains("[大纲目录]"));

        // Write-protection invariant: worker write policy must REJECT writes into task_outputs_root
        let mut write_policy =
            WorkspaceWritePolicy::for_task(&down_done, Some(&proj), std::slice::from_ref(&proj));
        write_policy.protect_read_only_dir(db.task_outputs_root());
        assert!(
            write_policy
                .check_file_write(Some(&json!({ "path": artifact_str })), None)
                .is_err(),
            "worker must never be allowed to overwrite upstream artifact file"
        );

        // Cleanup invariant: deleting upstream task removes artifact file & dangling refs
        orch.delete_task(&research_task.id).unwrap();
        assert!(!artifact_path.exists());
        assert!(db.list_task_context_refs(&down.id).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn test_create_team_auto_propagates_context_to_immediate_and_standby_members_and_handles_external_depends_on()
    {
        let root = std::env::temp_dir().join(format!("baton-ctx-team-{}", Uuid::new_v4()));
        let repo_dir = root.join("repo");
        init_temp_git_repo(&repo_dir);
        let log_file = root.join("team-cli.log");
        let gate_file = root.join("release-research.flag");
        let stub = write_mock_agy_cli(&root, &log_file, Some(&gate_file));

        let db = Arc::new(Database::open(root.join("test.db")).unwrap());
        db.save_settings(&AppSettings {
            agy_path: stub.to_string_lossy().to_string(),
            max_concurrent_workers: 4,
            ..AppSettings::default()
        })
        .unwrap();
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let proj = seed_project(&db, "proj-team-ctx", "team-ctx-repo", &repo_dir);

        let shared_research = seed_task(
            &db,
            &proj,
            "research-shared-01",
            "全局架构调研",
            "done",
            Some("SHARED_ARCH_CONCLUSION: 所有成员必须遵守单向依赖原则。"),
        );
        let reviewer_research = seed_task(
            &db,
            &proj,
            "research-review-02",
            "安全审查清单",
            "done",
            Some("SECURITY_CHECKLIST_BETA: 必须检查 WorkspaceWritePolicy 越界拦截。"),
        );

        // Start a real live upstream research task paused on `gate_file`
        let live_research = orch
            .dispatch_task_with_options(
                DispatchTaskInput {
                    project_id: proj.id.clone(),
                    title: "进行中的依赖调研".into(),
                    prompt: "WAIT_FOR_GATE_TOKEN 执行只读深度调研".into(),
                    isolation: None,
                    mode: None,
                    model: None,
                    provider: Some("agy".into()),
                    attachment_ids: vec![],
                    depends_on: vec![],
                    allow_mode_escalation: false,
                    native_team: false,
                    team_id: None,
                    member_name: None,
                    share_workdir_from_task_id: None,
                    extra_dirs: vec![],
                    start_immediately: true,
                },
                TaskDispatchOptions {
                    access_mode: WorkspaceAccessMode::ReadOnly,
                    ..TaskDispatchOptions::default()
                },
            )
            .unwrap();
        assert_eq!(live_research.status, "running");

        // 1. Fail-Fast: passing still-running task via `context_from_task_ids` must be rejected
        let bad = orch.create_team(CreateTeamInput {
            title: "应拒绝的小队".into(),
            goal: "验证 fail-fast".into(),
            project: Some(proj.id.clone()),
            max_handoff_rounds: Some(4),
            context_from_task_ids: vec![live_research.id.clone()],
            depends_on: vec![],
            workflow_run_id: None,
            workflow_step_id: None,
            members: vec![CreateTeamMemberInput {
                member_name: "coder".into(),
                project: String::new(),
                title: None,
                prompt: "coding".into(),
                provider: Some("agy".into()),
                model: None,
                isolation: None,
                share_workdir_with: None,
                access_mode: WorkspaceAccessMode::ReadWrite,
                mount_members: vec![],
                native_team: false,
                start_immediately: false,
                depends_on_members: vec![],
                context_from_task_ids: vec![],
            }],
        });
        assert!(bad.is_err());
        assert!(bad.unwrap_err().to_string().contains("depends_on"));
        assert!(db.list_teams(10).unwrap().is_empty());

        // 2. Create team with team-level `context_from_task_ids`, member-level
        //    `context_from_task_ids`, AND external `depends_on` (the live research task!)
        let detail = orch
            .create_team(CreateTeamInput {
                title: "写审执行小队".into(),
                goal: "落地调研结论并交叉审查".into(),
                project: Some(proj.id.clone()),
                max_handoff_rounds: Some(4),
                context_from_task_ids: vec![shared_research.id.clone()],
                depends_on: vec![live_research.id.clone()],
                workflow_run_id: None,
                workflow_step_id: None,
                members: vec![
                    CreateTeamMemberInput {
                        member_name: "coder".into(),
                        project: String::new(),
                        title: None,
                        prompt: "按调研方案编写代码".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: None,
                        access_mode: WorkspaceAccessMode::ReadWrite,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: true,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![],
                    },
                    CreateTeamMemberInput {
                        member_name: "reviewer".into(),
                        project: String::new(),
                        title: None,
                        prompt: "只读审查代码是否满足方案与安全要求".into(),
                        provider: Some("agy".into()),
                        model: None,
                        isolation: None,
                        share_workdir_with: Some("coder".into()),
                        access_mode: WorkspaceAccessMode::ReadOnly,
                        mount_members: vec![],
                        native_team: false,
                        start_immediately: false,
                        depends_on_members: vec![],
                        context_from_task_ids: vec![reviewer_research.id.clone()],
                    },
                ],
            })
            .unwrap();
        let team_id = detail.team.id.clone();
        let coder_id = detail.members[0].id.clone();
        let reviewer_id = detail.members[1].id.clone();

        // While external `depends_on` is running: coder is queued, reviewer stays standby!
        assert_eq!(db.get_task(&coder_id).unwrap().unwrap().status, "queued");
        assert_eq!(
            db.get_task(&reviewer_id).unwrap().unwrap().status,
            "standby"
        );
        let board_msgs = db.list_team_messages(&team_id, None, 20).unwrap();
        assert!(board_msgs[0].content.contains("全局架构调研"));
        assert!(board_msgs[0].content.contains("进行中的依赖调研"));

        // 3. Release gate file -> live_research finishes via real WorkerEventService ->
        //    materializes artifact -> DAG promotes coder -> coder finishes -> standby reviewer wakes!
        std::fs::write(&gate_file, "go").unwrap();
        let _live_done = wait_for_task_done(&db, &live_research.id, Duration::from_secs(10)).await;
        assert!(orch
            .task_context_service
            .task_output_path(&live_research.id)
            .is_file());

        let _coder_done = wait_for_task_done(&db, &coder_id, Duration::from_secs(10)).await;
        if db
            .get_task(&reviewer_id)
            .unwrap()
            .unwrap()
            .has_status(TaskStatus::Standby)
        {
            orch.post_team_message(
                &team_id,
                Some(&coder_id),
                "coder",
                &["reviewer".to_string()],
                "@reviewer 代码写完了，请审查",
                false,
                &[],
            )
            .unwrap();
        }
        let _reviewer_done = wait_for_task_done(&db, &reviewer_id, Duration::from_secs(10)).await;

        let log_text = std::fs::read_to_string(&log_file).unwrap();
        let outputs_root_str = db.task_outputs_root().to_string_lossy().to_string();
        let args_lines: Vec<&str> = log_text
            .lines()
            .filter(|l| l.starts_with("ARGS:"))
            .collect();
        let prompt_texts: Vec<String> = log_text
            .lines()
            .filter(|l| l.starts_with("PROMPT:"))
            .map(|l| {
                let v: serde_json::Value =
                    serde_json::from_str(l.trim_start_matches("PROMPT:")).unwrap();
                v["params"]["prompt"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();

        // 3 runs total: live_research + coder + standby reviewer
        assert_eq!(
            prompt_texts.len(),
            3,
            "expected live_research, coder, and standby reviewer to each run once: {:?}",
            prompt_texts
        );
        // Both coder and read-only standby reviewer (even with mounted_task_ids!) must receive
        // `--add-dir <task_outputs_root>`
        let team_args_with_outputs = args_lines
            .iter()
            .filter(|l| l.contains(&format!("--add-dir {}", outputs_root_str)))
            .count();
        assert_eq!(
            team_args_with_outputs, 2,
            "both coder and standby reviewer must mount task_outputs_root read-only: {:?}",
            args_lines
        );

        // Coder prompt has team-level shared research + external depends_on conclusion
        let coder_prompt = prompt_texts
            .iter()
            .find(|p| p.contains("按调研方案编写代码"))
            .expect("expected coder prompt");
        assert!(coder_prompt.contains("SHARED_ARCH_CONCLUSION"));
        assert!(coder_prompt.contains("DYNAMIC_DEP_CONCLUSION_GAMMA"));
        assert!(!coder_prompt.contains("SECURITY_CHECKLIST_BETA"));

        // Standby reviewer prompt (cold launch on wakeup!) has team-level shared research,
        // external depends_on conclusion, AND member-specific security checklist!
        let reviewer_prompt = prompt_texts
            .iter()
            .find(|p| p.contains("SECURITY_CHECKLIST_BETA"))
            .expect("expected standby reviewer to receive member-specific context");
        assert!(reviewer_prompt.contains("SHARED_ARCH_CONCLUSION"));
        assert!(reviewer_prompt.contains("DYNAMIC_DEP_CONCLUSION_GAMMA"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
