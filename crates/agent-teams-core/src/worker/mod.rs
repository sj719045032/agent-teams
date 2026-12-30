pub mod agy_provider;
pub mod approval;
pub mod claude_provider;
pub mod codex_provider;
pub mod interactive;
pub mod permission;
pub mod provider;
pub mod registry;

pub use permission::build_autonomy_worker_guidance;

use crate::worker::approval::PendingApproval;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Init {
        task_id: String,
        run_id: u64,
        conversation_id: String,
        model: Option<String>,
    },
    /// Lightweight live card progress preview (throttled, does NOT spam task_events DB)
    Preview {
        task_id: String,
        run_id: u64,
        summary_text: String,
        /// Semantic kind of this preview: `"step"` (default) or `"thinking"`.
        step_kind: String,
        total_tokens: Option<i64>,
    },
    /// Pure in-memory live text stream for the focused Task modal (zero DB writes!)
    Stream {
        task_id: String,
        run_id: u64,
        active: bool,
        text: String,
    },
    /// Durable completed step / tool call written to task_events
    Step {
        task_id: String,
        run_id: u64,
        step_index: Option<i64>,
        step_type: String,
        summary_text: String,
        raw_content: String,
        total_tokens: Option<i64>,
    },
    /// Live real-time permission approval requested by an interactive worker
    ApprovalRequested {
        run_id: u64,
        approval: PendingApproval,
    },
    /// Live permission approval resolved (allowed or denied) so the worker resumes
    ApprovalResolved {
        task_id: String,
        run_id: u64,
        approval_id: String,
        allowed: bool,
        allow_task: bool,
        title: String,
    },
    /// Security guardrail audit record emitted by interactive runners for ShellExec checks
    AuditLog {
        task_id: String,
        action: String,
        target: String,
        decision: String,
        detail: String,
    },
    Done {
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
    },
    /// Internal follow-up emitted after non-blocking `git::get_diff_since_baseline` completes off the event loop.
    DoneSettled {
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
        diff_opt: Option<crate::models::DiffResult>,
        workspace_mutated: Option<bool>,
    },
    Error {
        task_id: String,
        run_id: u64,
        message: String,
    },
    Stopped {
        task_id: String,
        run_id: u64,
    },
}

/// Maximum wall-clock gap between sibling tool calls in the same execution scope to still
/// be treated as a single parallel model-turn batch (when no intervening thinking, prose,
/// or tool-completion boundary occurred).
pub(crate) const TOOL_PARALLEL_BATCH_WINDOW_MS: i64 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveToolCall {
    pub call_id: String,
    pub tool_name: String,
    pub title: String,
    pub started_at_ms: i64,
    /// Execution scope (`None` for root turn, `Some(id)` for a nested subagent/thread)
    /// so parallel subagents do not supersede each other's in-flight tools.
    pub scope: Option<String>,
    /// Turn/wave generation within `scope`.
    pub wave: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkerRuntimeActivity {
    pub active_tools: Vec<ActiveToolCall>,
    pub last_prose_flushed_at_ms: Option<i64>,
    /// Latest in-memory activity timestamp (stream output, thoughts, previews, steps, tool events).
    pub last_activity_at_ms: Option<i64>,
    /// Latest timestamp at which any tool call started or finished in this run.
    pub last_tool_activity_at_ms: Option<i64>,
}

#[derive(Debug, Default)]
struct ScopeToolWave {
    current_wave: u64,
    /// Set once thinking, prose, or a tool completion occurs after tools in `current_wave`,
    /// signaling that a subsequent new tool call starts a new turn wave and supersedes any
    /// unclosed tools left behind in earlier waves of the same scope.
    advance_on_next_tool: bool,
    last_tool_started_at_ms: Option<i64>,
}

struct RunningEntry {
    run_id: u64,
    pid: Option<u32>,
    cancel_tx: Option<oneshot::Sender<()>>,
    active_tools: Vec<ActiveToolCall>,
    tool_waves: HashMap<Option<String>, ScopeToolWave>,
    last_prose_flushed_at_ms: Option<i64>,
    last_activity_at_ms: Option<i64>,
    last_tool_activity_at_ms: Option<i64>,
    approval_paused_since_ms: Option<i64>,
}

pub struct WorkerPool {
    next_run_id: AtomicU64,
    entries: Mutex<HashMap<String, RunningEntry>>,
}

/// Synchronously terminate a process group (POSIX) or process so no grandchild/orphan survives.
pub fn kill_process_group(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    unsafe {
        let pgid = -(pid as libc::pid_t);
        let _ = libc::kill(pgid, libc::SIGTERM);
        let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
        std::thread::sleep(std::time::Duration::from_millis(80));
        let _ = libc::kill(pgid, libc::SIGKILL);
        let _ = libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

/// Async-friendly process group termination for Tokio tasks: avoids blocking async worker
/// threads with `std::thread::sleep` and exits early once the process group terminates.
/// Callers must still await `child.wait()` *after* this returns so the PID cannot be reused
/// before `SIGKILL` is delivered.
pub async fn kill_process_group_async(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let pgid = -(pid as libc::pid_t);
        unsafe {
            let _ = libc::kill(pgid, libc::SIGTERM);
            let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        for _ in 0..4 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let alive = unsafe {
                libc::kill(pgid, 0) == 0 || libc::kill(pid as libc::pid_t, 0) == 0
            };
            if !alive {
                return;
            }
        }
        unsafe {
            let _ = libc::kill(pgid, libc::SIGKILL);
            let _ = libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

impl Default for WorkerPool {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerPool {
    pub fn new() -> Self {
        Self {
            next_run_id: AtomicU64::new(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock_entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, RunningEntry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Allocates a new monotonically increasing run_id for `task_id` and cancels any previous run.
    pub fn start_new_run(&self, task_id: String, cancel_tx: oneshot::Sender<()>) -> u64 {
        let run_id = self.next_run_id.fetch_add(1, Ordering::SeqCst);
        let mut map = self.lock_entries();
        if let Some(mut old) = map.insert(
            task_id,
            RunningEntry {
                run_id,
                pid: None,
                cancel_tx: Some(cancel_tx),
                active_tools: Vec::new(),
                tool_waves: HashMap::new(),
                last_prose_flushed_at_ms: None,
                last_activity_at_ms: None,
                last_tool_activity_at_ms: None,
                approval_paused_since_ms: None,
            },
        ) {
            if let Some(tx) = old.cancel_tx.take() {
                let _ = tx.send(());
            }
            if let Some(pid) = old.pid {
                kill_process_group(pid);
            }
        }
        run_id
    }

    pub fn set_pid(&self, task_id: &str, run_id: u64, pid: u32) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                entry.pid = Some(pid);
            }
        }
    }

    fn bump_opt_ts(slot: &mut Option<i64>, ts_ms: i64) {
        *slot = Some(slot.map_or(ts_ms, |prev| prev.max(ts_ms)));
    }

    pub fn record_activity(&self, task_id: &str, run_id: u64, activity_at_ms: i64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                Self::bump_opt_ts(&mut entry.last_activity_at_ms, activity_at_ms);
            }
        }
    }

    /// Marks the start of a user approval / interactive question wait (`waiting_input`)
    /// so wall-clock wait duration can be excluded from active tool elapsed timers on resume.
    pub fn mark_approval_paused(&self, task_id: &str, run_id: u64, paused_at_ms: i64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                entry.approval_paused_since_ms.get_or_insert(paused_at_ms);
                Self::bump_opt_ts(&mut entry.last_activity_at_ms, paused_at_ms);
            }
        }
    }

    /// Ends a user approval / interactive question wait, shifting in-flight tool timestamps
    /// forward by the paused wait duration (capped at `resumed_at_ms`) so waiting for human
    /// input never triggers an immediate false-positive `stalled` alert after approval.
    pub fn mark_approval_resumed(&self, task_id: &str, run_id: u64, resumed_at_ms: i64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id != run_id {
                return;
            }
            Self::bump_opt_ts(&mut entry.last_activity_at_ms, resumed_at_ms);
            if let Some(paused_since) = entry.approval_paused_since_ms.take() {
                let paused_ms = resumed_at_ms.saturating_sub(paused_since).max(0);
                if paused_ms > 0 {
                    for tool in &mut entry.active_tools {
                        tool.started_at_ms = tool
                            .started_at_ms
                            .saturating_add(paused_ms)
                            .min(resumed_at_ms);
                    }
                    if let Some(ref mut last_tool_ts) = entry.last_tool_activity_at_ms {
                        *last_tool_ts = last_tool_ts.saturating_add(paused_ms).min(resumed_at_ms);
                    }
                    for wave in entry.tool_waves.values_mut() {
                        if let Some(ref mut ts) = wave.last_tool_started_at_ms {
                            *ts = ts.saturating_add(paused_ms).min(resumed_at_ms);
                        }
                    }
                }
            }
        }
    }

    /// Marks that the model has moved past the current tool-call wave in `scope`
    /// (e.g. emitted thinking/prose). Does not drop currently active tools immediately
    /// so genuinely orphaned background tools after a final prose flush are still tracked;
    /// once a *new* tool call starts in `scope`, earlier-wave tools are retired as superseded.
    pub fn mark_tool_wave_boundary(&self, task_id: &str, run_id: u64, scope: Option<&str>) {
        let scope_key = scope
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id != run_id {
                return;
            }
            if entry.active_tools.iter().any(|t| t.scope == scope_key) {
                entry
                    .tool_waves
                    .entry(scope_key)
                    .or_default()
                    .advance_on_next_tool = true;
            }
        }
    }

    pub fn record_tool_started(
        &self,
        task_id: &str,
        run_id: u64,
        call_id: &str,
        tool_name: &str,
        title: &str,
        started_at_ms: i64,
    ) {
        self.record_tool_started_in_scope(
            task_id,
            run_id,
            None,
            call_id,
            tool_name,
            title,
            started_at_ms,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_tool_started_in_scope(
        &self,
        task_id: &str,
        run_id: u64,
        scope: Option<&str>,
        call_id: &str,
        tool_name: &str,
        title: &str,
        started_at_ms: i64,
    ) {
        let trimmed_id = call_id.trim();
        if trimmed_id.is_empty() {
            return;
        }
        let scope_key = scope
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id != run_id {
                return;
            }
            Self::bump_opt_ts(&mut entry.last_activity_at_ms, started_at_ms);
            if let Some(existing) = entry.active_tools.iter_mut().find(|t| t.call_id == trimmed_id)
            {
                if !title.trim().is_empty() {
                    existing.title = title.trim().to_string();
                }
                return;
            }
            Self::bump_opt_ts(&mut entry.last_tool_activity_at_ms, started_at_ms);

            let wave_state = entry.tool_waves.entry(scope_key.clone()).or_default();
            let gap_exceeded = wave_state
                .last_tool_started_at_ms
                .map(|prev| started_at_ms.saturating_sub(prev) >= TOOL_PARALLEL_BATCH_WINDOW_MS)
                .unwrap_or(false);
            if wave_state.advance_on_next_tool || gap_exceeded {
                wave_state.current_wave = wave_state.current_wave.saturating_add(1);
                wave_state.advance_on_next_tool = false;
                let new_wave = wave_state.current_wave;
                // Retire any unclosed tools from earlier waves in the same scope so
                // superseded commands (or missed terminal updates) never linger as "running".
                entry
                    .active_tools
                    .retain(|t| t.scope != scope_key || t.wave >= new_wave);
            }
            Self::bump_opt_ts(&mut wave_state.last_tool_started_at_ms, started_at_ms);
            let current_wave = wave_state.current_wave;

            if entry.active_tools.len() >= 64 {
                entry.active_tools.remove(0);
            }
            entry.active_tools.push(ActiveToolCall {
                call_id: trimmed_id.to_string(),
                tool_name: tool_name.trim().to_string(),
                title: title.trim().to_string(),
                started_at_ms,
                scope: scope_key,
                wave: current_wave,
            });
        }
    }

    pub fn record_tool_finished(&self, task_id: &str, run_id: u64, call_id: &str) {
        self.record_tool_finished_at(
            task_id,
            run_id,
            call_id,
            chrono::Utc::now().timestamp_millis(),
        );
    }

    pub fn record_tool_finished_at(
        &self,
        task_id: &str,
        run_id: u64,
        call_id: &str,
        finished_at_ms: i64,
    ) {
        let trimmed_id = call_id.trim();
        if trimmed_id.is_empty() {
            return;
        }
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                Self::bump_opt_ts(&mut entry.last_activity_at_ms, finished_at_ms);
                Self::bump_opt_ts(&mut entry.last_tool_activity_at_ms, finished_at_ms);
                let mut touched_scopes: Vec<Option<String>> = Vec::new();
                entry.active_tools.retain(|t| {
                    if t.call_id == trimmed_id {
                        touched_scopes.push(t.scope.clone());
                        false
                    } else {
                        true
                    }
                });
                for sc in touched_scopes {
                    if entry.active_tools.iter().any(|t| t.scope == sc) {
                        entry.tool_waves.entry(sc).or_default().advance_on_next_tool = true;
                    }
                }
            }
        }
    }

    /// Fallback tool completion matcher when a CLI emits a terminal update without `call_id`.
    /// Removes the oldest matching `(tool_name, title)` (or `tool_name`) entry in `scope`.
    pub fn record_tool_finished_by_name(
        &self,
        task_id: &str,
        run_id: u64,
        scope: Option<&str>,
        tool_name: &str,
        title: &str,
    ) {
        let trimmed_name = tool_name.trim();
        let trimmed_title = title.trim();
        if trimmed_name.is_empty() && trimmed_title.is_empty() {
            return;
        }
        let scope_key = scope
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id != run_id {
                return;
            }
            Self::bump_opt_ts(&mut entry.last_activity_at_ms, now_ms);
            Self::bump_opt_ts(&mut entry.last_tool_activity_at_ms, now_ms);
            let idx = entry
                .active_tools
                .iter()
                .position(|t| {
                    t.scope == scope_key
                        && !trimmed_title.is_empty()
                        && t.tool_name.eq_ignore_ascii_case(trimmed_name)
                        && t.title == trimmed_title
                })
                .or_else(|| {
                    entry.active_tools.iter().position(|t| {
                        t.scope == scope_key
                            && !trimmed_name.is_empty()
                            && t.tool_name.eq_ignore_ascii_case(trimmed_name)
                    })
                })
                .or_else(|| {
                    if !trimmed_title.is_empty()
                        && (trimmed_name.is_empty() || trimmed_name.eq_ignore_ascii_case("tool"))
                    {
                        entry
                            .active_tools
                            .iter()
                            .position(|t| t.scope == scope_key && t.title == trimmed_title)
                    } else {
                        None
                    }
                });
            if let Some(i) = idx {
                entry.active_tools.remove(i);
                if entry.active_tools.iter().any(|t| t.scope == scope_key) {
                    entry
                        .tool_waves
                        .entry(scope_key)
                        .or_default()
                        .advance_on_next_tool = true;
                }
            }
        }
    }

    /// Clears all in-flight tools belonging to a completed subagent/thread scope.
    pub fn finish_tools_for_scope(&self, task_id: &str, run_id: u64, scope: &str) {
        let trimmed = scope.trim();
        if trimmed.is_empty() {
            return;
        }
        let scope_key = Some(trimmed.to_string());
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                let before = entry.active_tools.len();
                entry.active_tools.retain(|t| t.scope != scope_key);
                entry.tool_waves.remove(&scope_key);
                if entry.active_tools.len() != before {
                    Self::bump_opt_ts(&mut entry.last_activity_at_ms, now_ms);
                    Self::bump_opt_ts(&mut entry.last_tool_activity_at_ms, now_ms);
                }
            }
        }
    }

    /// Clears all active tools for a run (e.g. when the CLI reports turn completion).
    pub fn clear_active_tools(&self, task_id: &str, run_id: u64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                entry.active_tools.clear();
                entry.tool_waves.clear();
            }
        }
    }

    pub fn record_prose_flushed(&self, task_id: &str, run_id: u64, flushed_at_ms: i64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                entry.last_prose_flushed_at_ms = Some(flushed_at_ms);
            }
        }
    }

    pub fn clear_prose_flushed(&self, task_id: &str, run_id: u64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                entry.last_prose_flushed_at_ms = None;
            }
        }
    }

    pub fn runtime_activity(&self, task_id: &str) -> Option<WorkerRuntimeActivity> {
        let map = self.lock_entries();
        map.get(task_id).map(|entry| WorkerRuntimeActivity {
            active_tools: entry.active_tools.clone(),
            last_prose_flushed_at_ms: entry.last_prose_flushed_at_ms,
            last_activity_at_ms: entry.last_activity_at_ms,
            last_tool_activity_at_ms: entry.last_tool_activity_at_ms,
        })
    }

    pub fn is_current_run(&self, task_id: &str, run_id: u64) -> bool {
        let map = self.lock_entries();
        match map.get(task_id) {
            Some(entry) => entry.run_id == run_id,
            None => false,
        }
    }

    pub fn finish_run(&self, task_id: &str, run_id: u64) {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get(task_id) {
            if entry.run_id == run_id {
                map.remove(task_id);
            }
        }
    }

    /// Returns a snapshot of all task IDs that currently have an active in-memory worker run.
    pub fn active_task_ids(&self) -> std::collections::HashSet<String> {
        self.lock_entries().keys().cloned().collect()
    }

    /// Stops a running task while keeping its run_id registered until Stopped event arrives.
    pub fn stop(&self, task_id: &str) -> bool {
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            let pid = entry.pid.take();
            let sent = if let Some(tx) = entry.cancel_tx.take() {
                let _ = tx.send(());
                true
            } else {
                false
            };
            drop(map);
            if let Some(p) = pid {
                kill_process_group(p);
                return true;
            }
            return sent;
        }
        false
    }

    /// Detaches the run immediately (so late Stopped events cannot overwrite archived/deleted status)
    /// and terminates its process group.
    pub fn detach_and_stop(&self, task_id: &str) -> bool {
        let mut map = self.lock_entries();
        if let Some(mut entry) = map.remove(task_id) {
            let pid = entry.pid.take();
            if let Some(tx) = entry.cancel_tx.take() {
                let _ = tx.send(());
            }
            drop(map);
            if let Some(p) = pid {
                kill_process_group(p);
            }
            return true;
        }
        false
    }

    /// Non-blocking variant of [`Self::detach_and_stop`]: detaches the run, fires `cancel_tx`,
    /// and immediately delivers `SIGTERM` to the process group (zero `sleep`).
    ///
    /// Returns `Some(pid)` ONLY when no live interactive runner received `cancel_tx` (so the
    /// caller can run async `SIGKILL` escalation via [`kill_process_group_async`]). When
    /// `cancel_tx.send(())` succeeds, the runner owns `Child` and exclusively executes
    /// `kill_process_group_async(pid)` BEFORE `child.wait()`, preventing any PID reuse race.
    pub fn detach_and_send_sigterm(&self, task_id: &str) -> Option<u32> {
        let mut map = self.lock_entries();
        if let Some(mut entry) = map.remove(task_id) {
            let pid = entry.pid.take();
            let runner_notified = entry
                .cancel_tx
                .take()
                .is_some_and(|tx| tx.send(()).is_ok());
            drop(map);
            if let Some(p) = pid {
                if p != 0 {
                    #[cfg(unix)]
                    unsafe {
                        let pgid = -(p as libc::pid_t);
                        let _ = libc::kill(pgid, libc::SIGTERM);
                        let _ = libc::kill(p as libc::pid_t, libc::SIGTERM);
                    }
                    if !runner_notified {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    pub fn stop_all(&self) {
        let drained: Vec<RunningEntry> = {
            let mut map = self.lock_entries();
            map.drain().map(|(_, v)| v).collect()
        };
        for mut entry in drained {
            if let Some(tx) = entry.cancel_tx.take() {
                let _ = tx.send(());
            }
            if let Some(pid) = entry.pid.take() {
                kill_process_group(pid);
            }
        }
    }
}

/// Detects CLI errors indicating that a persisted session/rollout cannot be resumed
/// (e.g. Codex empty rollout `.jsonl` after an interrupted first run, or deleted Claude session).
pub(crate) fn is_broken_session_resume_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("thread/resume")
        || (lower.contains("rollout") && lower.contains("is empty"))
        || lower.contains("failed to read session metadata")
        || lower.contains("session not found")
        || lower.contains("no conversation found")
        || lower.contains("conversation not found")
        || lower.contains("invalid session")
        || lower.contains("cannot resume")
}

/// Attaches transient runtime guidance (e.g. `build_autonomy_worker_guidance`) to a worker
/// prompt right before CLI dispatch without mutating the persisted user instruction.
///
/// Preserves leading native slash commands (such as `/swarm ...`, `/batch ...`, `/feature-dev ...`)
/// at position 0 so CLI slash-command parsers still activate native orchestration modes.
pub fn prepend_transient_worker_preamble(guidance: Option<&str>, prompt: &str) -> String {
    let Some(g) = guidance.map(str::trim).filter(|s| !s.is_empty()) else {
        return prompt.to_string();
    };
    if prompt.trim_start().starts_with('/') {
        format!("{}\n\n{}", prompt.trim_end(), g)
    } else {
        format!("{}\n\n{}", g, prompt)
    }
}

pub fn enriched_path_env() -> String {
    crate::shell_env::enriched_path_env()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_worker_pool_tracks_active_tools_and_prose_flushed_per_run_id() {
        let pool = WorkerPool::new();
        let (tx1, _rx1) = oneshot::channel();
        let run1 = pool.start_new_run("task-a".to_string(), tx1);

        pool.record_tool_started(
            "task-a",
            run1,
            "call_1",
            "run_command",
            "grep -rn foo crates/",
            1_000,
        );
        pool.record_prose_flushed("task-a", run1, 5_000);

        // Stale run_id updates must be ignored
        pool.record_tool_finished("task-a", run1 + 99, "call_1");
        pool.clear_prose_flushed("task-a", run1 + 99);

        let snap = pool.runtime_activity("task-a").expect("active run snapshot");
        assert_eq!(snap.active_tools.len(), 1);
        assert_eq!(snap.active_tools[0].call_id, "call_1");
        assert_eq!(snap.active_tools[0].started_at_ms, 1_000);
        assert_eq!(snap.last_prose_flushed_at_ms, Some(5_000));

        // Finishing tool and clearing prose updates snapshot cleanly
        pool.record_tool_finished("task-a", run1, "call_1");
        pool.clear_prose_flushed("task-a", run1);
        let snap2 = pool.runtime_activity("task-a").expect("active run snapshot");
        assert!(snap2.active_tools.is_empty());
        assert_eq!(snap2.last_prose_flushed_at_ms, None);

        // finish_run drops runtime state
        pool.finish_run("task-a", run1);
        assert!(pool.runtime_activity("task-a").is_none());
    }

    #[test]
    fn test_worker_pool_supersedes_earlier_wave_tools_and_isolates_subagent_scopes() {
        let pool = WorkerPool::new();
        let (tx, _rx) = oneshot::channel();
        let run1 = pool.start_new_run("task-waves".to_string(), tx);

        // Same-turn parallel batch (within 5s window, no wave boundary) stays active together
        pool.record_tool_started("task-waves", run1, "c1", "run_command", "cmd1", 10_000);
        pool.record_tool_started("task-waves", run1, "c2", "read_file", "a.rs", 10_500);
        // Subagent tool in isolated scope does not interfere with root wave
        pool.record_tool_started_in_scope(
            "task-waves",
            run1,
            Some("sub-1"),
            "sub_c1",
            "Bash",
            "cargo test",
            10_600,
        );
        let snap1 = pool.runtime_activity("task-waves").unwrap();
        assert_eq!(snap1.active_tools.len(), 3);

        // Wave boundary (e.g. model thought/prose) does NOT drop active tools until next tool starts
        pool.mark_tool_wave_boundary("task-waves", run1, None);
        assert_eq!(
            pool.runtime_activity("task-waves").unwrap().active_tools.len(),
            3
        );

        // Next root tool call retires earlier-wave root tools (c1, c2), keeping sub-1 intact
        pool.record_tool_started("task-waves", run1, "c3", "edit_file", "b.rs", 12_000);
        let snap2 = pool.runtime_activity("task-waves").unwrap();
        let ids: Vec<&str> = snap2.active_tools.iter().map(|t| t.call_id.as_str()).collect();
        assert_eq!(ids, vec!["sub_c1", "c3"]);

        // Gap >= 5s without explicit boundary also starts a new wave in the same scope
        pool.record_tool_started("task-waves", run1, "c4", "run_command", "cmd4", 20_000);
        let snap3 = pool.runtime_activity("task-waves").unwrap();
        let ids3: Vec<&str> = snap3.active_tools.iter().map(|t| t.call_id.as_str()).collect();
        assert_eq!(ids3, vec!["sub_c1", "c4"]);

        // Completing subagent scope clears only sub-1 tools
        pool.finish_tools_for_scope("task-waves", run1, "sub-1");
        let snap4 = pool.runtime_activity("task-waves").unwrap();
        let ids4: Vec<&str> = snap4.active_tools.iter().map(|t| t.call_id.as_str()).collect();
        assert_eq!(ids4, vec!["c4"]);

        // Fallback finish by tool_name clears un-ID'd terminal updates
        pool.record_tool_finished_by_name("task-waves", run1, None, "run_command", "cmd4");
        assert!(pool
            .runtime_activity("task-waves")
            .unwrap()
            .active_tools
            .is_empty());

        // Fallback finish by title when terminal update omits both call_id and concrete tool name
        pool.record_tool_started("task-waves", run1, "c5", "run_command", "cargo clippy", 30_000);
        pool.record_tool_finished_by_name("task-waves", run1, None, "tool", "cargo clippy");
        assert!(pool
            .runtime_activity("task-waves")
            .unwrap()
            .active_tools
            .is_empty());
    }

    #[test]
    fn test_worker_pool_duplicate_tool_update_and_approval_pause_resume() {
        let pool = WorkerPool::new();
        let (tx, _rx) = oneshot::channel();
        let run1 = pool.start_new_run("task-pause".to_string(), tx);

        // Duplicate status update for the same call_id updates last_activity_at_ms
        // WITHOUT advancing last_tool_activity_at_ms.
        pool.record_tool_started("task-pause", run1, "c1", "run_command", "cargo test", 1_000);
        pool.record_tool_started(
            "task-pause",
            run1,
            "c1",
            "run_command",
            "cargo test --workspace",
            1_050,
        );
        let snap1 = pool.runtime_activity("task-pause").unwrap();
        assert_eq!(snap1.active_tools.len(), 1);
        assert_eq!(snap1.active_tools[0].title, "cargo test --workspace");
        assert_eq!(snap1.last_activity_at_ms, Some(1_050));
        assert_eq!(snap1.last_tool_activity_at_ms, Some(1_000));

        // Approval pause for 10 minutes shifts active tool start forward by 10m on resume.
        let min_ms = 60_000_i64;
        pool.mark_approval_paused("task-pause", run1, 2_000);
        pool.mark_approval_resumed("task-pause", run1, 2_000 + 10 * min_ms);
        let snap2 = pool.runtime_activity("task-pause").unwrap();
        assert_eq!(snap2.active_tools[0].started_at_ms, 1_000 + 10 * min_ms);
        assert_eq!(snap2.last_tool_activity_at_ms, Some(1_000 + 10 * min_ms));
        assert_eq!(snap2.last_activity_at_ms, Some(2_000 + 10 * min_ms));
    }

    #[test]
    fn test_prepend_transient_worker_preamble_preserves_native_slash_commands() {
        let guidance = build_autonomy_worker_guidance(
            crate::models::AutonomyLevel::Milestone,
            "en-US",
        );
        let g = guidance.as_deref();

        // Supervised / None returns original prompt untouched
        assert_eq!(
            prepend_transient_worker_preamble(None, "Fix login bug"),
            "Fix login bug"
        );

        // Normal prompt gets guidance prepended cleanly
        let normal = prepend_transient_worker_preamble(g, "Fix login bug");
        assert!(normal.starts_with("[Autonomous Execution Guidance"));
        assert!(normal.ends_with("Fix login bug"));

        // Native slash command MUST stay at byte 0
        let slash = prepend_transient_worker_preamble(g, "/swarm refactor auth module");
        assert!(slash.starts_with("/swarm refactor auth module"));
        assert!(slash.contains("[Autonomous Execution Guidance"));
    }

    #[test]
    fn test_detach_and_send_sigterm_defers_sigkill_to_live_runner_and_returns_pid_only_when_unowned(
    ) {
        let pool = WorkerPool::new();

        // Case 1: Live runner still holds `cancel_rx` -> returns None so runner exclusively runs
        // `kill_process_group_async(pid)` before `child.wait()` (zero PID reuse risk).
        let (tx_live, mut rx_live) = oneshot::channel();
        let run_live = pool.start_new_run("task-live".to_string(), tx_live);
        // Use a non-existent high PID (never matches a real user process; kill() returns ESRCH safely)
        pool.set_pid("task-live", run_live, u32::MAX / 2);
        let fallback_pid = pool.detach_and_send_sigterm("task-live");
        assert_eq!(
            fallback_pid, None,
            "live runner notified via cancel_tx must own delayed SIGKILL + child.wait()"
        );
        assert!(rx_live.try_recv().is_ok());
        assert!(!pool.is_current_run("task-live", run_live));

        // Case 2: `cancel_rx` was already dropped -> returns Some(pid) for caller fallback cleanup.
        let (tx_dropped, rx_dropped) = oneshot::channel();
        let run_orphan = pool.start_new_run("task-orphan".to_string(), tx_dropped);
        drop(rx_dropped);
        let dummy_pid = u32::MAX / 2;
        pool.set_pid("task-orphan", run_orphan, dummy_pid);
        let orphan_pid = pool.detach_and_send_sigterm("task-orphan");
        assert_eq!(orphan_pid, Some(dummy_pid));
        assert!(!pool.is_current_run("task-orphan", run_orphan));
    }
}
