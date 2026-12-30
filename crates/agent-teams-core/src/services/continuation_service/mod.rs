//! Bounded Multi-Stage Autonomous Continuation & Post-Task Governance Engine.
//!
//! Implements the pure Rust decision layer for:
//! - Deterministic post-task transitions (`decide_post_task_action` -> `PostTaskDirective`):
//!   verification gate trigger, bounded verification-failure self-heal retries,
//!   `HandsFree` auto-delivery vs `Milestone` delivery gate, and `Supervised` passive reporting.
//! - Bounded Master callback continuation (`MasterContinuationEngine` + `decide_callback_mode`
//!   `+ build_callback_prompt`): per-session hop accounting with a hard circuit breaker at
//!   `max_auto_orchestrator_hops` and dynamic transient prompt assembly (NEVER persisted to DB
//!   per `AGENTS.md §1.3`).

mod attach;
mod batch_plan;
mod ci_heal;
mod engine;
mod governance;
mod policy;
mod prompt;

pub use crate::models::PendingContinuation;
pub use attach::resolve_continuation_trigger;
pub use batch_plan::CallbackBatchPlan;
pub use ci_heal::CiSelfHealOutcome;
pub use engine::{MasterContinuationEngine, SettlementInFlightGuard};
pub use policy::{
    decide_callback_mode, decide_ci_failure_action, decide_post_task_action,
    effective_autonomy_level, effective_batch_autonomy_level, CallbackContinuationContext,
    CallbackDirective, CiFailureContext, CiFailureDirective, CiSelfHealBlockReason,
    PassiveCallbackReason, PostTaskContext, PostTaskDirective, PostTaskReceiptSnapshot,
};
pub use prompt::{build_callback_prompt, build_callback_prompt_with_context, CallbackPromptContext};

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::models::DeliveryOutcome;
use crate::services::backlog_service::BacklogService;
use crate::services::delivery_service::{DeliveryRuntime, DeliveryService};
use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use crate::services::task_service::TaskService;
use crate::services::team_service::emit_teams_changed_for_db;
use crate::services::verification_service::VerificationService;
use crate::services::workflow_service::WorkflowService;
use crate::services::KeyedLockMap;
use crate::worker::WorkerPool;
use engine::GLOBAL_SESSION_KEY;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Explicit dependency bundle for constructing [`ContinuationService`].
pub struct ContinuationServiceDeps {
    pub db: Arc<Database>,
    pub host: Arc<dyn HostBridge>,
    pub runtime: tokio::runtime::Handle,
    pub workers: Arc<WorkerPool>,
    pub continuation: Arc<MasterContinuationEngine>,
    pub system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    pub team_locks: Arc<KeyedLockMap>,
    pub backlog_service: Arc<BacklogService>,
    pub workflow_service: Arc<WorkflowService>,
    pub verification_service: Arc<VerificationService>,
    pub task_service: Arc<TaskService>,
    pub delivery_service: Arc<DeliveryService>,
}

/// Orchestration service coordinating multi-stage callback continuation, workflow step
/// synchronization, dynamic continuation goal attachment, and post-task / post-team
/// deterministic verification & delivery governance (`ContinuationService`).
pub struct ContinuationService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
    runtime: tokio::runtime::Handle,
    workers: Arc<WorkerPool>,
    continuation: Arc<MasterContinuationEngine>,
    system_callback_tx: mpsc::UnboundedSender<CallbackSignal>,
    team_locks: Arc<KeyedLockMap>,
    backlog_service: Arc<BacklogService>,
    workflow_service: Arc<WorkflowService>,
    verification_service: Arc<VerificationService>,
    task_service: Arc<TaskService>,
    delivery_service: Arc<DeliveryService>,
}

impl ContinuationService {
    pub fn new(deps: ContinuationServiceDeps) -> Self {
        Self {
            db: deps.db,
            host: deps.host,
            runtime: deps.runtime,
            workers: deps.workers,
            continuation: deps.continuation,
            system_callback_tx: deps.system_callback_tx,
            team_locks: deps.team_locks,
            backlog_service: deps.backlog_service,
            workflow_service: deps.workflow_service,
            verification_service: deps.verification_service,
            task_service: deps.task_service,
            delivery_service: deps.delivery_service,
        }
    }

    fn emit_event<T: serde::Serialize>(&self, event: &str, payload: T) {
        emit_serialized(self.host.as_ref(), event, &payload);
    }

    fn emit_task_updated(&self, task_id: &str) {
        if let Ok(Some(task)) = self.db.get_task(task_id) {
            self.emit_event("task-updated", task);
        }
    }

    fn emit_teams_changed(&self) {
        emit_teams_changed_for_db(&self.db, self.host.as_ref());
    }

    async fn auto_deliver_via_runtime(
        &self,
        delivery_runtime: &dyn DeliveryRuntime,
        task_id: &str,
    ) -> std::result::Result<DeliveryOutcome, String> {
        let team_id = self
            .db
            .get_task(task_id)
            .ok()
            .flatten()
            .and_then(|t| t.team_id);
        let res = self
            .delivery_service
            .auto_deliver_task_by_policy(delivery_runtime, task_id)
            .await;
        if let Ok(ref outcome) = res {
            if outcome.merged || outcome.pr_url.is_some() {
                self.backlog_service
                    .complete_items_for_delivered_entity(Some(task_id), team_id.as_deref());
            }
        }
        res
    }

    /// Returns the canonical Master session key used for hop accounting & continuation intents.
    /// Uses `active_master_session_id` so underlying CLI session compaction/rotation never
    /// resets or splits hop accounting mid-conversation.
    pub fn active_master_session_key(&self) -> String {
        self.db
            .get_setting("active_master_session_id")
            .ok()
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| GLOBAL_SESSION_KEY.to_string())
    }

    /// Emits a settlement callback event that transfers ownership of 1 `in_flight_settlements`
    /// reference to the callback channel; rolls back the reference immediately if send fails.
    fn send_in_flight_callback(&self, entity_id: &str, event: SystemCallbackEvent) -> bool {
        if self
            .system_callback_tx
            .send(CallbackSignal::Event(event.with_in_flight_settlement_refs(1)))
            .is_err()
        {
            self.continuation.end_settlement_in_flight(entity_id);
            false
        } else {
            true
        }
    }

    pub fn list_pending_continuations(&self) -> Vec<PendingContinuation> {
        let session_key = self.active_master_session_key();
        self.continuation.peek_pending_continuations(&session_key)
    }

    pub fn emit_continuations_changed(&self) {
        let list = self.list_pending_continuations();
        self.emit_event("continuations-updated", list);
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use crate::db::Database;
    use crate::orchestrator::Orchestrator;
    use std::path::PathBuf;
    use std::sync::Arc;
    use uuid::Uuid;

    pub(in super::super) fn setup_continuation_test_orch() -> (PathBuf, Arc<Database>, Arc<Orchestrator>) {
        let dir = std::env::temp_dir().join(format!("baton-cont-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(crate::host::NoopHostBridge),
            tokio::runtime::Handle::current(),
        );
        (dir, db, orch)
    }
}
