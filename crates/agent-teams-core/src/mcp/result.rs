//! Declarative MCP tool execution result & centralized UI side-effect policy.
//!
//! Enforces strict separation between data reads and UI presentation (`ToolExecResult::apply_to`):
//! - `ToolIntent::Query`: pure data-reading tools (`list_tasks`, `list_projects`, `get_settings`)
//!   return plain data without implicit UI cards; only explicitly interactive discovery queries
//!   (such as `scan_local_repos`) declare an attached card.
//! - `ToolIntent::Mutation`: never dumps full-form UI cards onto the chat stream; only emits
//!   explicit UI actions, task-touch markers, or dispatched-task tracking rows.

use crate::orchestrator::Orchestrator;
use serde_json::Value;

/// High-level semantic intent of an MCP tool invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolIntent {
    /// Read-only inspection / listing / diff query: auto-attaches declared interactive cards.
    Query,
    /// State-mutating action (dispatch, update_settings, stop, archive, disband, etc.).
    Mutation,
}

/// Structured output returned by every Master MCP tool handler.
#[derive(Debug, Clone)]
pub struct ToolExecResult {
    pub text: String,
    pub intent: ToolIntent,
    pub ui_cards: Vec<Value>,
    pub ui_actions: Vec<(String, Value)>,
    pub touched_tasks: Vec<String>,
    pub dispatched_tasks: Vec<String>,
}

impl ToolExecResult {
    pub fn query(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            intent: ToolIntent::Query,
            ui_cards: Vec::new(),
            ui_actions: Vec::new(),
            touched_tasks: Vec::new(),
            dispatched_tasks: Vec::new(),
        }
    }

    pub fn mutation(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            intent: ToolIntent::Mutation,
            ui_cards: Vec::new(),
            ui_actions: Vec::new(),
            touched_tasks: Vec::new(),
            dispatched_tasks: Vec::new(),
        }
    }

    pub fn with_card(mut self, card: Value) -> Self {
        self.ui_cards.push(card);
        self
    }

    pub fn with_ui_action(mut self, kind: impl Into<String>, payload: Value) -> Self {
        self.ui_actions.push((kind.into(), payload));
        self
    }

    pub fn with_touched_task(mut self, task_id: impl Into<String>) -> Self {
        self.touched_tasks.push(task_id.into());
        self
    }

    pub fn with_dispatched_task(mut self, task_id: impl Into<String>) -> Self {
        self.dispatched_tasks.push(task_id.into());
        self
    }

    /// Returns the UI cards permitted under the centralized `ToolIntent` policy.
    pub fn effective_ui_cards(&self) -> &[Value] {
        match self.intent {
            ToolIntent::Query => &self.ui_cards,
            ToolIntent::Mutation => &[],
        }
    }

    /// Single centralized coordinator that applies all declared UI side-effects
    /// to `Orchestrator` and returns the plain text payload for the MCP JSON-RPC response.
    pub fn apply_to(self, orch: &Orchestrator) -> String {
        for task_id in &self.dispatched_tasks {
            orch.record_turn_dispatched_task(task_id);
        }
        for task_id in &self.touched_tasks {
            orch.record_turn_touched_task(task_id);
        }
        for (kind, payload) in &self.ui_actions {
            orch.emit_ui_action(kind, payload.clone());
        }
        for card in self.effective_ui_cards() {
            orch.record_turn_ui_card(card.clone());
        }
        self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_cqrs_ui_card_policy_allows_query_and_suppresses_mutation_cards() {
        let q = ToolExecResult::query("ok").with_card(json!({ "type": "projects" }));
        assert_eq!(q.effective_ui_cards().len(), 1);
        assert_eq!(q.effective_ui_cards()[0]["type"], "projects");

        // Even if a mutation erroneously attaches a full card, centralized policy suppresses it
        let m = ToolExecResult::mutation("updated").with_card(json!({ "type": "projects" }));
        assert!(m.effective_ui_cards().is_empty());
    }
}
