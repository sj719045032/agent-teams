//! Stateful `MasterContinuationEngine`: per-session hop accounting, user pause fences,
//! in-flight settlement reference counting, and persisted `PendingContinuation` intents.

use super::policy::{
    decide_callback_mode, CallbackContinuationContext, CallbackDirective, PassiveCallbackReason,
};
use crate::db::Database;
use crate::models::{
    clamp_auto_orchestrator_hops, AttachContinuationOutcome, AttachContinuationResult,
    ContinuationUpdateMode, PendingContinuation,
};
use anyhow::{bail, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use uuid::Uuid;

const MAX_CONTINUATION_GOAL_CHARS: usize = 1200;

pub(super) const GLOBAL_SESSION_KEY: &str = "__global__";

fn normalize_session_key(session_id: &str) -> &str {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        GLOBAL_SESSION_KEY
    } else {
        trimmed
    }
}

#[derive(Debug, Default)]
struct ContinuationEngineState {
    hops_by_session: HashMap<String, u8>,
    paused_sessions: HashSet<String>,
    pending_continuations: HashMap<String, Vec<PendingContinuation>>,
    dispatched_in_session: HashMap<String, HashSet<String>>,
    /// Reference-counted entities whose settlement governance or callback delivery is in flight
    /// (between status transition / worker release and `take_matching_continuations_and_clear_in_flight`).
    in_flight_settlements: HashMap<String, usize>,
}

/// RAII guard holding one `in_flight_settlements` refcount across a status-transition handoff.
pub struct SettlementInFlightGuard<'a> {
    engine: &'a MasterContinuationEngine,
    entity_id: String,
}

impl Drop for SettlementInFlightGuard<'_> {
    fn drop(&mut self) {
        self.engine.end_settlement_in_flight(&self.entity_id);
    }
}

fn canonical_trigger_key(triggers: &[String]) -> Vec<String> {
    let mut sorted: Vec<String> = triggers.to_vec();
    sorted.sort();
    sorted.dedup();
    sorted
}

fn merge_continuation_goals(existing: &str, addition: &str) -> String {
    let existing_trimmed = existing.trim();
    let addition_trimmed = addition.trim();
    if existing_trimmed.is_empty() {
        return addition_trimmed
            .chars()
            .take(MAX_CONTINUATION_GOAL_CHARS)
            .collect();
    }
    if addition_trimmed.is_empty() {
        return existing_trimmed
            .chars()
            .take(MAX_CONTINUATION_GOAL_CHARS)
            .collect();
    }
    // Avoid duplicating exact lines already present in the existing goal
    let existing_lines: HashSet<&str> = existing_trimmed.lines().map(str::trim).collect();
    let new_lines: Vec<&str> = addition_trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !existing_lines.contains(line))
        .collect();
    if new_lines.is_empty() {
        return existing_trimmed
            .chars()
            .take(MAX_CONTINUATION_GOAL_CHARS)
            .collect();
    }
    let combined = format!("{}\n{}", existing_trimmed, new_lines.join("\n"));
    combined.chars().take(MAX_CONTINUATION_GOAL_CHARS).collect()
}

/// First-class bounded continuation state engine tracking per-session orchestrator hop budgets,
/// user cancellation pause fences, session-dispatched entities, in-flight settlement fences,
/// and durable/dynamic continuation intents.
#[derive(Default)]
pub struct MasterContinuationEngine {
    state: RwLock<ContinuationEngineState>,
    db: Option<Arc<Database>>,
}

impl std::fmt::Debug for MasterContinuationEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasterContinuationEngine")
            .field("has_db", &self.db.is_some())
            .finish()
    }
}

impl MasterContinuationEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a DB-backed continuation engine and hydrates persisted `pending_continuations`
    /// so dynamically attached goals survive process restarts.
    pub fn with_db(db: Arc<Database>) -> Self {
        let mut initial = ContinuationEngineState::default();
        if let Ok(rows) = db.list_pending_continuations(None) {
            for row in rows {
                if row.trigger_ids.is_empty() || row.goal.trim().is_empty() {
                    continue;
                }
                let session_key = normalize_session_key(&row.session_id).to_string();
                let dispatched = initial
                    .dispatched_in_session
                    .entry(session_key.clone())
                    .or_default();
                for tid in &row.trigger_ids {
                    dispatched.insert(tid.clone());
                }
                initial
                    .pending_continuations
                    .entry(session_key)
                    .or_default()
                    .push(row);
            }
        }
        Self {
            state: RwLock::new(initial),
            db: Some(db),
        }
    }

    /// Resets the autonomous hop counter for `session_id` (invoked on every new user turn).
    pub fn reset_hops(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.hops_by_session.remove(key);
    }

    /// Invoked whenever the user sends a fresh message in `session_id`: resets the autonomous
    /// hop budget and clears any prior user-cancel pause fence while preserving pending goals.
    pub fn on_new_user_turn(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.hops_by_session.remove(key);
        guard.paused_sessions.remove(key);
    }

    /// Explicitly clears any user-cancel pause fence for `session_id` (e.g. when the user
    /// actively attaches a new continuation goal from the UI).
    pub fn clear_user_paused(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.paused_sessions.remove(key);
    }

    /// Invoked when the user explicitly cancels Master (`cancel_master_turn`): pauses autonomous
    /// continuation and clears pending continuation intents for `session_id` until the user sends
    /// a new message.
    pub fn mark_user_cancelled(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.paused_sessions.insert(key.to_string());
        guard.pending_continuations.remove(key);
        if let Some(ref db) = self.db {
            let _ = db.delete_pending_continuations_for_session(key);
        }
    }

    /// Returns `true` when autonomous continuation is paused because the user cancelled Master.
    pub fn is_paused_by_user(&self, session_id: &str) -> bool {
        let key = normalize_session_key(session_id);
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .paused_sessions
            .contains(key)
    }

    /// Clears all in-memory & persisted continuation state for `session_id` (invoked on session reset/switch).
    pub fn reset_session(&self, session_id: &str) {
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.hops_by_session.remove(key);
        guard.paused_sessions.remove(key);
        guard.pending_continuations.remove(key);
        guard.dispatched_in_session.remove(key);
        if let Some(ref db) = self.db {
            let _ = db.delete_pending_continuations_for_session(key);
        }
    }

    /// Marks `entity_id` (`task_id` or `"team:<team_id>"`) as having a settlement callback in
    /// flight so concurrent `attach_continuation_goal` calls attach safely instead of racing.
    pub fn begin_settlement_in_flight(&self, entity_id: &str) {
        let clean = entity_id.trim();
        if clean.is_empty() {
            return;
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let counter = guard
            .in_flight_settlements
            .entry(clean.to_string())
            .or_insert(0);
        *counter = counter.saturating_add(1);
    }

    /// Releases one in-flight settlement reference for `entity_id` (used when post-task
    /// governance exits early without emitting a callback, e.g. verification self-heal retry).
    pub fn end_settlement_in_flight(&self, entity_id: &str) {
        let clean = entity_id.trim();
        if clean.is_empty() {
            return;
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        if let Some(counter) = guard.in_flight_settlements.get_mut(clean) {
            if *counter <= 1 {
                guard.in_flight_settlements.remove(clean);
            } else {
                *counter -= 1;
            }
        }
    }

    /// Returns a scoped RAII guard holding one in-flight settlement reference for `entity_id`.
    pub fn guard_settlement_in_flight(&self, entity_id: &str) -> SettlementInFlightGuard<'_> {
        let clean = entity_id.trim().to_string();
        self.begin_settlement_in_flight(&clean);
        SettlementInFlightGuard {
            engine: self,
            entity_id: clean,
        }
    }

    /// Returns `true` when `entity_id` currently has an unconsumed settlement callback in flight.
    pub fn is_settlement_in_flight(&self, entity_id: &str) -> bool {
        let clean = entity_id.trim();
        if clean.is_empty() {
            return false;
        }
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_settlements
            .get(clean)
            .copied()
            .unwrap_or(0)
            > 0
    }

    /// Records that Master dispatched or continued `entity_id` (`task_id` or `"team:<team_id>"`)
    /// in `session_id`, so `HandsFree` completion callbacks know the entity belongs to the active
    /// orchestration chain.
    pub fn record_session_dispatch(&self, session_id: &str, entity_id: &str) {
        let clean_entity = entity_id.trim();
        if clean_entity.is_empty() {
            return;
        }
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let set = guard
            .dispatched_in_session
            .entry(key.to_string())
            .or_default();
        if set.len() >= 128 {
            set.clear();
        }
        set.insert(clean_entity.to_string());
    }

    /// Returns whether `entity_id` was dispatched/continued by Master during `session_id`.
    pub fn is_dispatched_in_session(&self, session_id: &str, entity_id: &str) -> bool {
        let key = normalize_session_key(session_id);
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .dispatched_in_session
            .get(key)
            .map(|set| set.contains(entity_id.trim()))
            .unwrap_or(false)
    }

    fn upsert_locked(
        guard: &mut ContinuationEngineState,
        db: Option<&Arc<Database>>,
        session_id: &str,
        trigger_ids: Vec<String>,
        goal: String,
        mode: ContinuationUpdateMode,
        backlog_item_id: Option<String>,
    ) -> Option<(PendingContinuation, bool)> {
        let trimmed_goal = goal.trim();
        if trimmed_goal.is_empty() {
            return None;
        }
        let mut clean_triggers: Vec<String> = Vec::new();
        for raw in trigger_ids {
            let t = raw.trim();
            if !t.is_empty() && !clean_triggers.iter().any(|x| x == t) {
                clean_triggers.push(t.to_string());
            }
        }
        if clean_triggers.is_empty() {
            return None;
        }

        let key = normalize_session_key(session_id);
        {
            let dispatched = guard
                .dispatched_in_session
                .entry(key.to_string())
                .or_default();
            if dispatched.len() >= 128 {
                dispatched.clear();
            }
            for tid in &clean_triggers {
                dispatched.insert(tid.clone());
            }
        }

        let clean_backlog = backlog_item_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let target_key = canonical_trigger_key(&clean_triggers);
        let now = Utc::now().timestamp_millis();

        let list = guard
            .pending_continuations
            .entry(key.to_string())
            .or_default();

        if let Some(existing) = list
            .iter_mut()
            .find(|e| canonical_trigger_key(&e.trigger_ids) == target_key)
        {
            existing.goal = match mode {
                ContinuationUpdateMode::Append => {
                    merge_continuation_goals(&existing.goal, trimmed_goal)
                }
                ContinuationUpdateMode::Replace => trimmed_goal
                    .chars()
                    .take(MAX_CONTINUATION_GOAL_CHARS)
                    .collect(),
            };
            if clean_backlog.is_some() {
                existing.backlog_item_id = clean_backlog;
            }
            existing.updated_at = now;
            let updated = existing.clone();
            if let Some(database) = db {
                let _ = database.upsert_pending_continuation(&updated);
            }
            return Some((updated, true));
        }

        let entry = PendingContinuation {
            id: Uuid::new_v4().to_string(),
            session_id: key.to_string(),
            trigger_ids: clean_triggers,
            goal: trimmed_goal
                .chars()
                .take(MAX_CONTINUATION_GOAL_CHARS)
                .collect(),
            backlog_item_id: clean_backlog,
            created_at: now,
            updated_at: now,
        };

        if list.len() >= 16 {
            let evicted = list.remove(0);
            if let Some(database) = db {
                let _ = database.delete_pending_continuation(&evicted.id);
            }
        }
        list.push(entry.clone());
        if let Some(database) = db {
            let _ = database.upsert_pending_continuation(&entry);
        }
        Some((entry, false))
    }

    /// Registers a structured continuation intent bound to `trigger_ids` in `session_id`
    /// (replacing any existing plan with the exact same trigger set).
    pub fn register_continuation_intent(
        &self,
        session_id: &str,
        trigger_ids: Vec<String>,
        goal: String,
    ) -> Option<PendingContinuation> {
        self.upsert_continuation_intent(
            session_id,
            trigger_ids,
            goal,
            ContinuationUpdateMode::Replace,
            None,
        )
        .map(|(entry, _)| entry)
    }

    /// Dynamically attaches or updates (`Append` or `Replace`) a continuation intent for
    /// `trigger_ids` in `session_id`, persisting through to SQLite when DB-backed.
    pub fn upsert_continuation_intent(
        &self,
        session_id: &str,
        trigger_ids: Vec<String>,
        goal: String,
        mode: ContinuationUpdateMode,
        backlog_item_id: Option<String>,
    ) -> Option<(PendingContinuation, bool)> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        Self::upsert_locked(
            &mut guard,
            self.db.as_ref(),
            session_id,
            trigger_ids,
            goal,
            mode,
            backlog_item_id,
        )
    }

    /// Atomically classifies target entities while holding the continuation engine write lock
    /// (serialized against `begin_settlement_in_flight` and
    /// `release_in_flight_and_peek_ready_continuations`), then upserts the continuation for any
    /// active/in-flight triggers (or for already-settled triggers when `wake_if_already_settled`
    /// is true, atomically reserving their in-flight settlement refs under the same lock).
    pub fn atomic_attach_with_live_check<F>(
        &self,
        session_id: &str,
        goal: String,
        mode: ContinuationUpdateMode,
        backlog_item_id: Option<String>,
        wake_if_already_settled: bool,
        classify_targets: F,
    ) -> Result<AttachContinuationResult>
    where
        F: FnOnce(&HashMap<String, usize>) -> Result<(Vec<String>, Vec<String>)>,
    {
        let trimmed_goal = goal.trim();
        if trimmed_goal.is_empty() {
            bail!("续推目标（goal）不能为空");
        }

        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let (active_triggers, already_settled_triggers) =
            classify_targets(&guard.in_flight_settlements)?;

        if wake_if_already_settled {
            guard.paused_sessions.remove(key);
        }

        if active_triggers.is_empty() {
            if !wake_if_already_settled {
                return Ok(AttachContinuationResult {
                    outcome: AttachContinuationOutcome::AlreadySettled,
                    continuation_id: None,
                    active_triggers,
                    already_settled_triggers,
                    goal: trimmed_goal
                        .chars()
                        .take(MAX_CONTINUATION_GOAL_CHARS)
                        .collect(),
                    backlog_item_id,
                    immediate_wakeup_dispatched: false,
                });
            }

            let Some((entry, _)) = Self::upsert_locked(
                &mut guard,
                self.db.as_ref(),
                key,
                already_settled_triggers.clone(),
                trimmed_goal.to_string(),
                mode,
                backlog_item_id,
            ) else {
                bail!("无法注册空的续推目标或触发器列表");
            };

            for trigger in &already_settled_triggers {
                let counter = guard
                    .in_flight_settlements
                    .entry(trigger.clone())
                    .or_insert(0);
                *counter = counter.saturating_add(1);
            }

            return Ok(AttachContinuationResult {
                outcome: AttachContinuationOutcome::AlreadySettled,
                continuation_id: Some(entry.id),
                active_triggers,
                already_settled_triggers,
                goal: entry.goal,
                backlog_item_id: entry.backlog_item_id,
                immediate_wakeup_dispatched: false,
            });
        }

        let Some((entry, was_updated)) = Self::upsert_locked(
            &mut guard,
            self.db.as_ref(),
            key,
            active_triggers.clone(),
            trimmed_goal.to_string(),
            mode,
            backlog_item_id,
        ) else {
            bail!("无法注册空的续推目标或触发器列表");
        };

        Ok(AttachContinuationResult {
            outcome: if was_updated {
                AttachContinuationOutcome::Updated
            } else {
                AttachContinuationOutcome::Attached
            },
            continuation_id: Some(entry.id),
            active_triggers: entry.trigger_ids,
            already_settled_triggers,
            goal: entry.goal,
            backlog_item_id: entry.backlog_item_id,
            immediate_wakeup_dispatched: false,
        })
    }

    /// Removes a pending continuation by exact ID (or >=6 char unique prefix) in `session_id`.
    pub fn remove_continuation_by_id(&self, session_id: &str, continuation_id: &str) -> bool {
        let needle = continuation_id.trim();
        if needle.is_empty() {
            return false;
        }
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let Some(list) = guard.pending_continuations.get_mut(key) else {
            return false;
        };
        let target_idx = list.iter().position(|c| c.id == needle).or_else(|| {
            if needle.len() >= 6 {
                let matches: Vec<usize> = list
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.id.starts_with(needle))
                    .map(|(i, _)| i)
                    .collect();
                if matches.len() == 1 {
                    Some(matches[0])
                } else {
                    None
                }
            } else {
                None
            }
        });
        let Some(idx) = target_idx else {
            return false;
        };
        let removed = list.remove(idx);
        if list.is_empty() {
            guard.pending_continuations.remove(key);
        }
        if let Some(ref db) = self.db {
            let _ = db.delete_pending_continuation(&removed.id);
        }
        true
    }

    /// Removes or detaches all pending continuations bound to `trigger_id` in `session_id`.
    /// Returns the number of affected continuations.
    pub fn remove_continuations_for_trigger(&self, session_id: &str, trigger_id: &str) -> usize {
        let needle = trigger_id.trim();
        if needle.is_empty() {
            return 0;
        }
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let Some(list) = guard.pending_continuations.get_mut(key) else {
            return 0;
        };

        let mut affected = 0usize;
        let mut remaining = Vec::with_capacity(list.len());
        for mut entry in list.drain(..) {
            if entry.trigger_ids.iter().any(|t| t == needle) {
                affected += 1;
                entry.trigger_ids.retain(|t| t != needle);
                if entry.trigger_ids.is_empty() {
                    if let Some(ref db) = self.db {
                        let _ = db.delete_pending_continuation(&entry.id);
                    }
                } else {
                    entry.updated_at = Utc::now().timestamp_millis();
                    if let Some(ref db) = self.db {
                        let _ = db.upsert_pending_continuation(&entry);
                    }
                    remaining.push(entry);
                }
            } else {
                remaining.push(entry);
            }
        }
        if remaining.is_empty() {
            guard.pending_continuations.remove(key);
        } else {
            *list = remaining;
        }
        affected
    }

    /// Atomically releases exact `in_flight_settlements` refcounts for `(entity_id, refs)` pairs,
    /// retires partial triggers for multi-trigger continuations that still have remaining triggers,
    /// and returns (without deleting) any ready `PendingContinuation` entries whose triggers are
    /// completely satisfied by `completed_trigger_ids`.
    ///
    /// Callers MUST invoke `consume_ready_continuations_by_id` ONLY when `CallbackDirective`
    /// authorizes autonomous continuation — ensuring `PassiveSummaryOnly` callbacks (e.g.
    /// `Supervised`, `HumanInterventionRequired`, `delivery_blocked` in Milestone, or
    /// `HopBudgetExhausted`) NEVER silently destroy pending continuation goals.
    pub fn release_in_flight_and_peek_ready_continuations(
        &self,
        session_id: &str,
        completed_trigger_ids: &[String],
        in_flight_releases: &[(String, usize)],
    ) -> (Vec<PendingContinuation>, bool) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());

        for (raw, refs) in in_flight_releases {
            if *refs == 0 {
                continue;
            }
            let clean = raw.trim();
            if clean.is_empty() {
                continue;
            }
            if let Some(counter) = guard.in_flight_settlements.get_mut(clean) {
                if *counter <= *refs {
                    guard.in_flight_settlements.remove(clean);
                } else {
                    *counter -= *refs;
                }
            }
        }

        if completed_trigger_ids.is_empty() {
            return (Vec::new(), false);
        }
        let settled_set: HashSet<&str> = completed_trigger_ids.iter().map(|s| s.trim()).collect();
        let key = normalize_session_key(session_id);
        let Some(list) = guard.pending_continuations.get_mut(key) else {
            return (Vec::new(), false);
        };

        let mut ready = Vec::new();
        let mut mutated_partial = false;
        for plan in list.iter_mut() {
            let matched = plan
                .trigger_ids
                .iter()
                .any(|t| settled_set.contains(t.as_str()));
            if !matched {
                continue;
            }
            let remaining_triggers: Vec<String> = plan
                .trigger_ids
                .iter()
                .filter(|t| !settled_set.contains(t.as_str()))
                .cloned()
                .collect();
            if remaining_triggers.is_empty() {
                // Ready to execute: peek only (do NOT delete until directive authorizes execution).
                ready.push(plan.clone());
            } else {
                // Partial multi-trigger completion: retire the completed trigger(s) while keeping
                // the continuation alive for the remaining active trigger(s).
                plan.trigger_ids = remaining_triggers;
                plan.updated_at = Utc::now().timestamp_millis();
                if let Some(ref db) = self.db {
                    let _ = db.upsert_pending_continuation(plan);
                }
                mutated_partial = true;
            }
        }
        (ready, mutated_partial)
    }

    /// Deletes the specific ready `PendingContinuation` entries (by ID) from `session_id`
    /// after autonomous continuation has been authorized.
    pub fn consume_ready_continuations_by_id(&self, session_id: &str, ids: &[String]) -> usize {
        if ids.is_empty() {
            return 0;
        }
        let id_set: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let Some(list) = guard.pending_continuations.get_mut(key) else {
            return 0;
        };
        let mut removed = 0usize;
        list.retain(|entry| {
            if id_set.contains(entry.id.as_str()) {
                if let Some(ref db) = self.db {
                    let _ = db.delete_pending_continuation(&entry.id);
                }
                removed += 1;
                false
            } else {
                true
            }
        });
        if list.is_empty() {
            guard.pending_continuations.remove(key);
        }
        removed
    }

    /// Consumes and returns any `PendingContinuation` entries in `session_id` whose triggers have
    /// all settled by `settled_ids` (matching partial multi-trigger sets retain remaining triggers).
    pub fn take_matching_continuations(
        &self,
        session_id: &str,
        settled_ids: &[String],
    ) -> Vec<PendingContinuation> {
        let (ready, _) =
            self.release_in_flight_and_peek_ready_continuations(session_id, settled_ids, &[]);
        if !ready.is_empty() {
            let ids: Vec<String> = ready.iter().map(|c| c.id.clone()).collect();
            self.consume_ready_continuations_by_id(session_id, &ids);
        }
        ready
    }

    /// Returns a snapshot of currently pending continuation intents for `session_id`
    /// (for `<LIVE_WORKSPACE_STATE>` injection and frontend UI).
    pub fn peek_pending_continuations(&self, session_id: &str) -> Vec<PendingContinuation> {
        let key = normalize_session_key(session_id);
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .pending_continuations
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns a snapshot of all currently pending continuation intents across all sessions
    /// (used by archive/disband preflight guards so session switches never bypass protection).
    pub fn peek_all_pending_continuations(&self) -> Vec<PendingContinuation> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .pending_continuations
            .values()
            .flat_map(|items| items.iter().cloned())
            .collect()
    }

    /// Returns the number of autonomous hops consumed so far for `session_id`.
    pub fn hops_used(&self, session_id: &str) -> u8 {
        let key = normalize_session_key(session_id);
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .hops_by_session
            .get(key)
            .copied()
            .unwrap_or(0)
    }

    /// Atomically attempts to consume one autonomous continuation hop against `max_hops`.
    ///
    /// - Returns `Ok(new_hop_number)` (1-indexed) when `current < max_hops`.
    /// - Returns `Err(current)` without incrementing when the circuit breaker is reached.
    pub fn try_consume_hop(&self, session_id: &str, max_hops: u8) -> Result<u8, u8> {
        let key = normalize_session_key(session_id);
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let current = guard.hops_by_session.get(key).copied().unwrap_or(0);
        if current >= max_hops {
            return Err(current);
        }
        let next = current.saturating_add(1);
        guard.hops_by_session.insert(key.to_string(), next);
        Ok(next)
    }

    /// Atomically evaluates callback continuation policy using the engine's tracked hop count
    /// and pause state, consuming one hop if (and only if) autonomous continuation is authorized.
    pub fn evaluate_and_consume_callback(
        &self,
        session_id: &str,
        mut ctx: CallbackContinuationContext,
    ) -> CallbackDirective {
        let effective_max = clamp_auto_orchestrator_hops(ctx.max_hops);
        ctx.max_hops = effective_max;
        ctx.hops_used = self.hops_used(session_id);
        ctx.paused_by_user = ctx.paused_by_user || self.is_paused_by_user(session_id);

        match decide_callback_mode(&ctx) {
            CallbackDirective::PassiveSummaryOnly { reason } => {
                CallbackDirective::PassiveSummaryOnly { reason }
            }
            CallbackDirective::AutonomousContinue {
                max_hops, autonomy, ..
            } => match self.try_consume_hop(session_id, max_hops) {
                Ok(hop_number) => CallbackDirective::AutonomousContinue {
                    hop_number,
                    max_hops,
                    autonomy,
                },
                Err(hops_used) => CallbackDirective::PassiveSummaryOnly {
                    reason: PassiveCallbackReason::HopBudgetExhausted {
                        hops_used,
                        max_hops,
                    },
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_continuation_engine_hop_tracking_circuit_breaker_and_reset() {
        let engine = MasterContinuationEngine::new();
        assert_eq!(engine.hops_used("sess-a"), 0);
        assert_eq!(engine.hops_used(""), 0);

        // Consume up to max_hops = 3
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(1));
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(2));
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(3));
        // Circuit breaker trips at 3
        assert_eq!(engine.try_consume_hop("sess-a", 3), Err(3));
        assert_eq!(engine.hops_used("sess-a"), 3);

        // Separate session has independent hop budget
        assert_eq!(engine.hops_used("sess-b"), 0);
        assert_eq!(engine.try_consume_hop("sess-b", 2), Ok(1));

        // New user turn resets session hop count
        engine.reset_hops("sess-a");
        assert_eq!(engine.hops_used("sess-a"), 0);
        assert_eq!(engine.try_consume_hop("sess-a", 3), Ok(1));

        // Blank session ID normalizes cleanly to global bucket
        assert_eq!(engine.try_consume_hop("   ", 1), Ok(1));
        assert_eq!(engine.try_consume_hop("", 1), Err(1));
        engine.reset_hops("");
        assert_eq!(engine.hops_used("  "), 0);
    }
}
