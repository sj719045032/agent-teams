//! Real-time human-in-the-loop interaction broker for live Worker prompts.
//!
//! Bridges blocked bidirectional CLI sessions (`agy acp`, `claude stream-json`,
//! `codex app-server`) with the Tauri frontend via one-shot response channels
//! keyed by `approval_id`. Supports both:
//! - Permission approvals (`interaction_type == "approval"`): AllowOnce / AllowTask / Deny
//! - Structured user questions (`interaction_type == "question"`): single/multi-select options & custom text

use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::oneshot;
use uuid::Uuid;

fn default_interaction_type() -> String {
    "approval".to_string()
}

/// One selectable option inside a structured user question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// One structured question awaiting user selection or free-text reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionQuestion {
    pub id: String,
    #[serde(default)]
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub allow_other: bool,
    #[serde(default)]
    pub is_secret: bool,
}

/// A live permission approval or structured option question currently awaiting user decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub approval_id: String,
    pub task_id: String,
    pub project_name: String,
    pub task_title: String,
    pub provider: String,
    /// Effective permission mode of the task (`plan` | `accept-edits` | `auto` | `turbo`).
    #[serde(default)]
    pub task_mode: String,
    /// Raw CLI tool name (e.g. `run_command`, `Bash`, `AskUserQuestion`, `requestUserInput`).
    pub tool_name: String,
    /// Action category: `command` | `file_edit` | `permissions` | `tool` | `question`.
    pub kind: String,
    /// Interaction mode: `"approval"` or `"question"`.
    #[serde(default = "default_interaction_type")]
    pub interaction_type: String,
    /// Short human-readable headline (e.g. command, file target, or question summary).
    pub title: String,
    /// Detailed preview (command line, file path, or question context).
    pub detail: String,
    /// Structured questions when `interaction_type == "question"`.
    #[serde(default)]
    pub questions: Vec<InteractionQuestion>,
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
    /// Submit structured answers for a `"question"` interaction (`question_id -> selected values`).
    Answer {
        answers: HashMap<String, Vec<String>>,
    },
    /// Reject/cancel this prompt and let the agent adjust or stop.
    Deny { reason: Option<String> },
}

impl ApprovalDecision {
    pub fn from_action(
        action: &str,
        reason: Option<String>,
        answers: Option<HashMap<String, Vec<String>>>,
    ) -> Result<Self> {
        match action.trim().to_ascii_lowercase().as_str() {
            "allow" | "allow_once" | "accept" | "once" => Ok(Self::AllowOnce),
            "allow_task" | "allow_session" | "allow_all" | "accept_for_session" => {
                Ok(Self::AllowTask)
            }
            "answer" | "submit" | "select" => Ok(Self::Answer {
                answers: answers.unwrap_or_default(),
            }),
            "deny" | "decline" | "reject" | "cancel" => Ok(Self::Deny {
                reason: reason.filter(|s| !s.trim().is_empty()),
            }),
            other => Err(anyhow!("未知的交互决策: {}", other)),
        }
    }

    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowTask | Self::Answer { .. })
    }

    pub fn is_allow_task(&self) -> bool {
        matches!(self, Self::AllowTask)
    }
}

struct ApprovalEntry {
    info: PendingApproval,
    tx: oneshot::Sender<ApprovalDecision>,
}

/// Thread-safe registry of in-flight live approval & question prompts across all running workers.
#[derive(Default)]
pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, ApprovalEntry>>,
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new pending permission approval and returns `(PendingApproval, oneshot::Receiver)`.
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        task_mode: String,
        tool_name: String,
        kind: String,
        title: String,
        detail: String,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        self.register_inner(
            task_id,
            project_name,
            task_title,
            provider,
            task_mode,
            tool_name,
            kind,
            "approval".to_string(),
            title,
            detail,
            Vec::new(),
        )
    }

    /// Registers a new pending structured user question and returns `(PendingApproval, oneshot::Receiver)`.
    #[allow(clippy::too_many_arguments)]
    pub fn register_question(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        task_mode: String,
        tool_name: String,
        title: String,
        detail: String,
        questions: Vec<InteractionQuestion>,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        self.register_inner(
            task_id,
            project_name,
            task_title,
            provider,
            task_mode,
            tool_name,
            "question".to_string(),
            "question".to_string(),
            title,
            detail,
            questions,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_inner(
        &self,
        task_id: String,
        project_name: String,
        task_title: String,
        provider: String,
        task_mode: String,
        tool_name: String,
        kind: String,
        interaction_type: String,
        title: String,
        detail: String,
        questions: Vec<InteractionQuestion>,
    ) -> (PendingApproval, oneshot::Receiver<ApprovalDecision>) {
        let approval_id = Uuid::new_v4().to_string();
        let info = PendingApproval {
            approval_id: approval_id.clone(),
            task_id,
            project_name,
            task_title,
            provider,
            task_mode,
            tool_name,
            kind,
            interaction_type,
            title,
            detail,
            questions,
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

    /// Resolves a pending interaction by ID and delivers the decision to the waiting worker.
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
            .ok_or_else(|| anyhow!("交互请求不存在或已处理: {}", approval_id))?;
        let info = entry.info;
        let _ = entry.tx.send(decision);
        Ok(info)
    }

    /// Removes and rejects any pending interactions belonging to `task_id` (e.g. on stop/crash/finish).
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

    /// Lists all currently pending interactions ordered oldest-first.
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
            "plan".into(),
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
            "accept-edits".into(),
            "Bash".into(),
            "command".into(),
            "git status".into(),
            "git status".into(),
        );

        assert_eq!(broker.list_pending().len(), 2);
        assert_eq!(p1.interaction_type, "approval");
        assert_eq!(p1.task_mode, "plan");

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

    #[tokio::test]
    async fn test_approval_broker_structured_question_roundtrip() {
        let broker = ApprovalBroker::new();
        let (q, rx) = broker.register_question(
            "task-q".into(),
            "demo".into(),
            "Choose DB".into(),
            "claude".into(),
            "auto".into(),
            "AskUserQuestion".into(),
            "Select database engine".into(),
            "Which database should we configure?".into(),
            vec![InteractionQuestion {
                id: "q0".into(),
                header: "Database".into(),
                question: "Which database?".into(),
                options: vec![
                    QuestionOption {
                        id: "SQLite".into(),
                        label: "SQLite".into(),
                        description: "Zero-config local DB".into(),
                    },
                    QuestionOption {
                        id: "Postgres".into(),
                        label: "Postgres".into(),
                        description: "Production server DB".into(),
                    },
                ],
                multi_select: false,
                allow_other: true,
                is_secret: false,
            }],
        );
        assert_eq!(q.interaction_type, "question");
        assert_eq!(q.kind, "question");
        assert_eq!(q.questions.len(), 1);

        let mut ans = HashMap::new();
        ans.insert("q0".into(), vec!["SQLite".into()]);
        let decision = ApprovalDecision::from_action("answer", None, Some(ans.clone())).unwrap();
        assert!(decision.is_allowed());
        assert!(!decision.is_allow_task());

        broker.resolve(&q.approval_id, decision.clone()).unwrap();
        assert_eq!(rx.await.unwrap(), ApprovalDecision::Answer { answers: ans });
    }

    #[test]
    fn test_approval_decision_parsing() {
        assert_eq!(
            ApprovalDecision::from_action("allow_once", None, None).unwrap(),
            ApprovalDecision::AllowOnce
        );
        assert_eq!(
            ApprovalDecision::from_action("allow_task", None, None).unwrap(),
            ApprovalDecision::AllowTask
        );
        assert_eq!(
            ApprovalDecision::from_action("deny", Some("不安全".into()), None).unwrap(),
            ApprovalDecision::Deny {
                reason: Some("不安全".into())
            }
        );
        assert!(ApprovalDecision::from_action("bogus", None, None).is_err());
    }
}
