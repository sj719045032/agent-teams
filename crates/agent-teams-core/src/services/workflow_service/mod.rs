//! First-class persisted `WorkflowRun` pipeline service and 90/10 Declarative Project Runbooks.
//!
//! Enforces:
//! - `AGENTS.md §1.2`: Explicit finite state machine (`WorkflowRunStatus`, `WorkflowStepStatus`)
//!   persisted in SQLite so multi-stage pipelines survive context compaction and app restarts.
//! - `AGENTS.md §1.4`: Control-plane isolation — Runbook authorization and `workflow_gate`
//!   decisions are exclusively user-driven via UI; never bypassable by Master/Worker MCP.
//! - `Plan §3.3 Phase 4 & §4`: 90/10 Irreversible Gate invariant — any step with
//!   `kind == WorkflowStepKind::ReleaseCheckpoint` or `irreversible == true` ALWAYS halts in
//!   `WorkflowRunStatus::AwaitingGate` and registers a `workflow_gate` approval card, even
//!   when `AutonomyLevel::HandsFree` AND `PermissionMode::Turbo` are active.

mod gate;
mod lifecycle;
mod runbook_discovery;
mod runbook_exec;

pub(crate) use gate::register_workflow_gate_card;

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{
    Project, WorkflowFailurePolicy, WorkflowGateDecision, WorkflowRun, WorkflowRunStatus,
    WorkflowStep, WorkflowStepKind,
};
use crate::services::diagnostics_service::DiagnosticsService;
use crate::services::recovery_service::StartupRecoveryService;
use crate::worker::approval::ApprovalBroker;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

/// Declarative input specification for creating a step inside a `WorkflowRun`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStepSpec {
    pub name: String,
    pub kind: WorkflowStepKind,
    #[serde(default)]
    pub linked_task_id: Option<String>,
    #[serde(default)]
    pub linked_team_id: Option<String>,
    #[serde(default)]
    pub on_failure: WorkflowFailurePolicy,
    #[serde(default)]
    pub max_retries: Option<i64>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub summary: Option<String>,
}

/// Structured outcome reported when advancing an active `WorkflowStep`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WorkflowStepOutcome {
    Passed {
        #[serde(default)]
        summary: Option<String>,
        #[serde(default)]
        linked_task_id: Option<String>,
        #[serde(default)]
        linked_team_id: Option<String>,
        #[serde(default)]
        verification_receipt_id: Option<String>,
    },
    Failed {
        error: String,
        #[serde(default)]
        linked_task_id: Option<String>,
        #[serde(default)]
        linked_team_id: Option<String>,
        #[serde(default)]
        verification_receipt_id: Option<String>,
    },
    Skipped {
        #[serde(default)]
        reason: Option<String>,
    },
}

type GateWaiterKey = (String, String);

pub(crate) fn step_requires_irreversible_gate(step: &WorkflowStep) -> bool {
    step.kind == WorkflowStepKind::ReleaseCheckpoint || step.irreversible
}

fn active_run_status_for_step(step: &WorkflowStep) -> WorkflowRunStatus {
    if step_requires_irreversible_gate(step) {
        WorkflowRunStatus::AwaitingGate
    } else {
        match step.kind {
            WorkflowStepKind::VerifyGate => WorkflowRunStatus::Verifying,
            WorkflowStepKind::Deliver => WorkflowRunStatus::Delivering,
            WorkflowStepKind::ReleaseCheckpoint => WorkflowRunStatus::AwaitingGate,
            WorkflowStepKind::Research
            | WorkflowStepKind::Implement
            | WorkflowStepKind::TeamReview => WorkflowRunStatus::Running,
        }
    }
}

pub(crate) fn truncate_tail_utf8(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_string();
    }
    let mut start = raw.len().saturating_sub(max_bytes);
    while start < raw.len() && !raw.is_char_boundary(start) {
        start += 1;
    }
    raw[start..].to_string()
}

pub(crate) fn emit_workflow_run_updated_for_db(
    db: &Database,
    host: &dyn HostBridge,
    workflow_run_id: &str,
) {
    if let Ok(Some(run)) = db.get_workflow_run(workflow_run_id) {
        emit_serialized(host, "workflow-run-updated", &json!({ "workflowRun": run }));
    }
}

pub struct WorkflowService {
    db: Arc<Database>,
    approvals: Arc<ApprovalBroker>,
    host: Arc<dyn HostBridge>,
    recovery: Arc<StartupRecoveryService>,
    diagnostics_service: Arc<DiagnosticsService>,
    gate_waiters: Mutex<HashMap<GateWaiterKey, Vec<oneshot::Sender<WorkflowGateDecision>>>>,
}

impl WorkflowService {
    pub fn new(
        db: Arc<Database>,
        approvals: Arc<ApprovalBroker>,
        host: Arc<dyn HostBridge>,
        recovery: Arc<StartupRecoveryService>,
        diagnostics_service: Arc<DiagnosticsService>,
    ) -> Self {
        Self {
            db,
            approvals,
            host,
            recovery,
            diagnostics_service,
            gate_waiters: Mutex::new(HashMap::new()),
        }
    }

    fn emit_event<T: Serialize>(&self, event: &str, payload: T) {
        emit_serialized(self.host.as_ref(), event, &payload);
    }

    fn emit_workflow_run_updated(&self, run: &WorkflowRun) {
        self.emit_event("workflow-run-updated", json!({ "workflowRun": run }));
    }

    fn resolve_project_for_workflow(&self, project_id: &str) -> Result<Project, String> {
        self.resolve_project_for_workflow_with_context(project_id, &[])
    }

    fn resolve_project_for_workflow_with_context(
        &self,
        project_id: &str,
        context_texts: &[&str],
    ) -> Result<Project, String> {
        crate::services::project_binding::resolve_project_binding(
            &self.db,
            &crate::services::project_binding::ProjectBindingRequest {
                raw_project: project_id,
                context_texts: context_texts.to_vec(),
                require_explicit_project: true,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use crate::db::Database;
    use crate::host::HostBridge;
    use crate::models::{AutonomyLevel, DeliveryPolicy, Project};
    use crate::orchestrator::Orchestrator;
    use chrono::Utc;
    use serde_json::Value;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex as StdMutex};
    use uuid::Uuid;

    pub(in super::super) struct CapturingHost {
        events: StdMutex<Vec<(String, Value)>>,
    }

    impl CapturingHost {
        pub(in super::super) fn new() -> Arc<Self> {
            Arc::new(Self {
                events: StdMutex::new(Vec::new()),
            })
        }

        pub(in super::super) fn event_names(&self) -> Vec<String> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .map(|(n, _)| n.clone())
                .collect()
        }
    }

    impl HostBridge for CapturingHost {
        fn emit_event(&self, event: &str, payload: Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }

        fn notify(&self, _title: &str, _body: &str) {}
    }

    pub(in super::super) fn setup_test_env(
        autonomy: AutonomyLevel,
        worker_mode: &str,
    ) -> (PathBuf, Arc<Database>, Arc<CapturingHost>, Arc<Orchestrator>, Project) {
        let dir = std::env::temp_dir().join(format!("baton-wf-test-{}", Uuid::new_v4()));
        let repo_dir = dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let mut settings = db.load_settings().unwrap();
        settings.default_autonomy_level = autonomy;
        settings.default_worker_mode = worker_mode.to_string();
        settings.max_auto_verify_retries = 2;
        settings.max_auto_orchestrator_hops = 6;
        db.save_settings(&settings).unwrap();

        let proj = Project {
            id: "proj-wf".to_string(),
            name: "wf-demo".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            description: "workflow test".to_string(),
            default_mode: worker_mode.to_string(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".to_string(),
            verify_command: Some("echo verify-ok".to_string()),
            delivery_policy: DeliveryPolicy::LocalMergeAndCleanup,
            autonomy_override: Some(autonomy),
            created_at: Utc::now().timestamp_millis(),
        };
        db.upsert_project(&proj).unwrap();

        let host = CapturingHost::new();
        let orch = Orchestrator::new(
            Arc::clone(&db),
            host.clone(),
            tokio::runtime::Handle::current(),
        );
        (dir, db, host, orch, proj)
    }
}
