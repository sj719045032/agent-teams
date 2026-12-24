pub mod agy;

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
    Done {
        task_id: String,
        run_id: u64,
        response: String,
        total_tokens: Option<i64>,
        denied_actions: Vec<String>,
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

struct RunningEntry {
    run_id: u64,
    cancel_tx: Option<oneshot::Sender<()>>,
}

pub struct WorkerPool {
    next_run_id: AtomicU64,
    entries: Mutex<HashMap<String, RunningEntry>>,
}

impl WorkerPool {
    pub fn new() -> Self {
        Self {
            next_run_id: AtomicU64::new(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Allocates a new monotonically increasing run_id for `task_id` and cancels any previous run.
    pub fn start_new_run(&self, task_id: String, cancel_tx: oneshot::Sender<()>) -> u64 {
        let run_id = self.next_run_id.fetch_add(1, Ordering::SeqCst);
        let mut map = self.entries.lock().unwrap();
        if let Some(mut old) = map.insert(
            task_id,
            RunningEntry {
                run_id,
                cancel_tx: Some(cancel_tx),
            },
        ) {
            if let Some(tx) = old.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
        run_id
    }

    pub fn is_current_run(&self, task_id: &str, run_id: u64) -> bool {
        let map = self.entries.lock().unwrap();
        match map.get(task_id) {
            Some(entry) => entry.run_id == run_id,
            None => false,
        }
    }

    pub fn finish_run(&self, task_id: &str, run_id: u64) {
        let mut map = self.entries.lock().unwrap();
        if let Some(entry) = map.get(task_id) {
            if entry.run_id == run_id {
                map.remove(task_id);
            }
        }
    }

    pub fn stop(&self, task_id: &str) -> bool {
        let mut map = self.entries.lock().unwrap();
        if let Some(entry) = map.get_mut(task_id) {
            if let Some(tx) = entry.cancel_tx.take() {
                let _ = tx.send(());
                return true;
            }
        }
        false
    }

    pub fn stop_all(&self) {
        let mut map = self.entries.lock().unwrap();
        for (_, mut entry) in map.drain() {
            if let Some(tx) = entry.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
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
