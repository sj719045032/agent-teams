//! Real-time interactive approval broker for live Worker tool/command/edit requests.
//!
//! Bridges blocked bidirectional CLI sessions (`agy acp`, `claude stream-json`,
//! `codex app-server`) with the Tauri frontend and Master MCP tools via one-shot
//! response channels keyed by `approval_id`.

use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::oneshot;
use uuid::Uuid;

/// A live permission approval prompt currently awaiting user decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub approval_id: String,
    pub task_id: String,
    pub project_name: String,
    pub task_title: String,
    pub provider: String,
    /// Raw CLI tool name (e.g. `run_command`, `Bash`, `command_execution`, `file_change`).
    pub tool_name: String,
    /// Action category: `command` | `file_edit` | `permissions` | `tool`.
    pub kind: String,
    /// Short human-readable headline (e.g. command or file target).
    pub title: String,
    /// Detailed preview (command line, file path, or JSON summary).
    pub detail: String,
    pub created_at: i64,
}

/// User decision returned to a waiting worker session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Approve only this single action.
    AllowOnce,
    /// Approve this action and auto-approve subsequent approval prompts in the same task run.
    AllowTask,
    /// Reject this action and let the agent adjust or stop.
    Deny { reason: Option<String> },
}

impl ApprovalDecision {
    pub fn from_action(action: &str, reason: Option<String>) -> Result<Self> {
        match action.trim().to_ascii_lowercase().as_str() {
            "allow" | "allow_once" | "accept" | "once" => Ok(Self::AllowOnce),
            "allow_task" | "allow_session" | "allow_all" | "accept_for_session" => {
                Ok(Self::AllowTask)
            }
            "deny" | "decline" | "reject" | "cancel" => Ok(Self::Deny {
                reason: reason.filter(|s| !s.trim().is_empty()),
            }),
            other => Err(anyhow!("未知的审批决策: {}", other)),
        }
    }

    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowTask)
    }

    pub fn is_allow_task(&self) -> bool {
        matches!(self, Self::AllowTask)
    }
}

struct ApprovalEntry {
    info: PendingApproval,
    tx: oneshot::Sender<ApprovalDecision>,
}

/// Thread-safe registry of in-flight live approval requests across all running workers.
#[derive(Default)]
pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, ApprovalEntry>>,
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new pending approval and returns `(PendingApproval, oneshot::Receiver)`.
    pub fn register(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        tool_name: String,
        kind: String,
        title: String,
        detail: String,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        let approval_id = Uuid::new_v4().to_string();
        let info = PendingApproval {
            approval_id: approval_id.clone(),
            task_id,
            project_name,
            task_title,
            provider,
            tool_name,
            kind,
            title,
            detail,
            created_at: Utc::now().timestamp_millis(),
        };
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                approval_id,
                ApprovalEntry {
                    info: info.clone(),
                    tx,
                },
            );
        (info, rx)
    }

    /// Resolves a pending approval by ID and delivers the decision to the waiting worker.
    pub fn resolve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<PendingApproval> {
        let entry = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(approval_id)
            .ok_or_else(|| anyhow!("审批请求不存在或已处理: {}", approval_id))?;
        let info = entry.info;
        let _ = entry.tx.send(decision);
        Ok(info)
    }

    /// Removes and rejects any pending approvals belonging to `task_id` (e.g. on stop/crash/finish).
    pub fn cancel_for_task(&self, task_id: &str) -> Vec<PendingApproval> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| entry.info.task_id == task_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = guard.remove(&id) {
                let _ = entry.tx.send(ApprovalDecision::Deny {
                    reason: Some("任务已终止或取消".to_string()),
                });
                removed.push(entry.info);
            }
        }
        removed
    }

    /// Lists all currently pending approvals ordered oldest-first.
    pub fn list_pending(&self) -> Vec<PendingApproval> {
        let mut items: Vec<PendingApproval> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|entry| entry.info.clone())
            .collect();
        items.sort_by_key(|a| a.created_at);
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_approval_broker_register_resolve_and_cancel() {
        let broker = ApprovalBroker::new();
        let (p1, rx1) = broker.register(
            "task-1".into(),
            "demo".into(),
            "Fix tests".into(),
            "agy".into(),
            "run_command".into(),
            "command".into(),
            "cargo test".into(),
            "cargo test --workspace".into(),
        );
        let (p2, rx2) = broker.register(
            "task-2".into(),
            "demo".into(),
            "Update README".into(),
            "claude".into(),
            "Bash".into(),
            "command".into(),
            "git status".into(),
            "git status".into(),
        );

        assert_eq!(broker.list_pending().len(), 2);

        let resolved = broker
            .resolve(&p1.approval_id, ApprovalDecision::AllowOnce)
            .unwrap();
        assert_eq!(resolved.task_id, "task-1");
        assert_eq!(rx1.await.unwrap(), ApprovalDecision::AllowOnce);
        assert_eq!(broker.list_pending().len(), 1);

        let cancelled = broker.cancel_for_task("task-2");
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].approval_id, p2.approval_id);
        assert!(matches!(rx2.await.unwrap(), ApprovalDecision::Deny { .. }));
        assert!(broker.list_pending().is_empty());
    }

    #[test]
    fn test_approval_decision_parsing() {
        assert_eq!(
            ApprovalDecision::from_action("allow_once", None).unwrap(),
            ApprovalDecision::AllowOnce
        );
        assert_eq!(
            ApprovalDecision::from_action("allow_task", None).unwrap(),
            ApprovalDecision::AllowTask
        );
        assert_eq!(
            ApprovalDecision::from_action("deny", Some("不安全".into())).unwrap(),
            ApprovalDecision::Deny {
                reason: Some("不安全".into())
            }
        );
        assert!(ApprovalDecision::from_action("bogus", None).is_err());
    }
}
