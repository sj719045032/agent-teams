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
    /// Internal follow-up emitted after non-blocking `git::get_diff` completes off the event loop.
    DoneSettled {
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
        diff_opt: Option<crate::models::DiffResult>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveToolCall {
    pub call_id: String,
    pub tool_name: String,
    pub title: String,
    pub started_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkerRuntimeActivity {
    pub active_tools: Vec<ActiveToolCall>,
    pub last_prose_flushed_at_ms: Option<i64>,
}

struct RunningEntry {
    run_id: u64,
    pid: Option<u32>,
    cancel_tx: Option<oneshot::Sender<()>>,
    active_tools: Vec<ActiveToolCall>,
    last_prose_flushed_at_ms: Option<i64>,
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
                last_prose_flushed_at_ms: None,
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

    pub fn record_tool_started(
        &self,
        task_id: &str,
        run_id: u64,
        call_id: &str,
        tool_name: &str,
        title: &str,
        started_at_ms: i64,
    ) {
        let trimmed_id = call_id.trim();
        if trimmed_id.is_empty() {
            return;
        }
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id != run_id {
                return;
            }
            if let Some(existing) = entry.active_tools.iter_mut().find(|t| t.call_id == trimmed_id)
            {
                if !title.trim().is_empty() {
                    existing.title = title.trim().to_string();
                }
                return;
            }
            if entry.active_tools.len() >= 64 {
                entry.active_tools.remove(0);
            }
            entry.active_tools.push(ActiveToolCall {
                call_id: trimmed_id.to_string(),
                tool_name: tool_name.trim().to_string(),
                title: title.trim().to_string(),
                started_at_ms,
            });
        }
    }

    pub fn record_tool_finished(&self, task_id: &str, run_id: u64, call_id: &str) {
        let trimmed_id = call_id.trim();
        if trimmed_id.is_empty() {
            return;
        }
        let mut map = self.lock_entries();
        if let Some(entry) = map.get_mut(task_id) {
            if entry.run_id == run_id {
                entry.active_tools.retain(|t| t.call_id != trimmed_id);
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
    let mut parts: Vec<String> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        parts.push(home.join(".local/bin").to_string_lossy().to_string());
        parts.push(home.join(".cargo/bin").to_string_lossy().to_string());
    }
    parts.push("/opt/homebrew/bin".to_string());
    parts.push("/usr/local/bin".to_string());
    parts.push("/usr/bin".to_string());
    parts.push("/bin".to_string());
    if let Ok(existing) = std::env::var("PATH") {
        if !existing.is_empty() {
            parts.push(existing);
        }
    }
    parts.join(":")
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
}
