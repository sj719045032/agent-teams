//! Non-blocking, sanitized, structured file logger (`~/.agent-teams/logs/agent-teams.log`).
//!
//! Design:
//! - Callers never acquire a file I/O mutex or perform disk writes on Tokio worker threads.
//!   All log records are pushed via lock-free `try_send` into a bounded channel drained by a
//!   dedicated background OS thread (`agent-teams-logger`).
//! - Every message and structured field value is unconditionally sanitized via
//!   [`crate::diagnostics::sanitize_sensitive_text`] on the background thread before hitting
//!   disk or `stderr`, preventing secrets or raw subprocess stderr tokens from leaking.
//! - Supports `RUST_LOG`-style global and per-component level filtering (default `INFO`).
//! - Preserves size-based rotation at 5 MiB (`agent-teams.log` -> `.log.1` .. `.log.N`).

use crate::diagnostics::{is_sensitive_json_key, sanitize_sensitive_text};
use crate::models::data_dir;
use chrono::Local;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Default maximum size of a single log file before rotation (5 MiB).
pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
/// Default number of rotated log files kept alongside the active file (`.log.1` .. `.log.3`).
pub const DEFAULT_MAX_ROTATED_FILES: usize = 3;
/// Bounded channel capacity to cap memory usage under subprocess stderr bursts.
const DEFAULT_CHANNEL_CAPACITY: usize = 4096;
/// Maximum batch size drained before flushing the underlying `BufWriter`.
const BATCH_FLUSH_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl LogLevel {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "error" | "err" => Some(Self::Error),
            "warn" | "warning" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            "trace" => Some(Self::Trace),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

/// `RUST_LOG`-compatible global + per-component level filter.
///
/// Examples:
/// - `""` (unset) -> global `INFO`
/// - `"debug"` -> global `DEBUG`
/// - `"warn,mcp=debug,scheduler=trace"` -> global `WARN`, `mcp*` at `DEBUG`, `scheduler*` at `TRACE`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFilter {
    default_level: LogLevel,
    directives: Vec<(String, LogLevel)>,
}

impl Default for LogFilter {
    fn default() -> Self {
        Self {
            default_level: LogLevel::Info,
            directives: Vec::new(),
        }
    }
}

impl LogFilter {
    pub fn parse(spec: &str) -> Self {
        let mut filter = Self::default();
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return filter;
        }

        for raw_part in trimmed.split(',') {
            let part = raw_part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((target_raw, level_raw)) = part.split_once('=') {
                let target = normalize_target(target_raw);
                if target.is_empty() {
                    if let Some(level) = LogLevel::parse(level_raw) {
                        filter.default_level = level;
                    }
                } else if let Some(level) = LogLevel::parse(level_raw) {
                    if let Some(existing) = filter.directives.iter_mut().find(|(t, _)| t == &target)
                    {
                        existing.1 = level;
                    } else {
                        filter.directives.push((target, level));
                    }
                }
            } else if let Some(level) = LogLevel::parse(part) {
                filter.default_level = level;
            }
        }

        // Longest target prefix wins for deterministic specificity.
        filter
            .directives
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        filter
    }

    pub fn from_env() -> Self {
        match std::env::var("RUST_LOG") {
            Ok(val) => Self::parse(&val),
            Err(_) => Self::default(),
        }
    }

    pub fn effective_level(&self, component: &str) -> LogLevel {
        if self.directives.is_empty() {
            return self.default_level;
        }
        let norm = normalize_target(component);
        for (target, level) in &self.directives {
            if norm == *target || target_matches_prefix(&norm, target) {
                return *level;
            }
        }
        self.default_level
    }

    pub fn enabled(&self, level: LogLevel, component: &str) -> bool {
        if level == LogLevel::Off {
            return false;
        }
        let max_level = self.effective_level(component);
        max_level != LogLevel::Off && level <= max_level
    }
}

fn normalize_target(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let stripped = trimmed
        .strip_prefix("agent_teams_core::")
        .or_else(|| trimmed.strip_prefix("agent-teams-core::"))
        .unwrap_or(&trimmed);
    stripped.replace('_', "-")
}

fn target_matches_prefix(component: &str, prefix: &str) -> bool {
    if let Some(rest) = component.strip_prefix(prefix) {
        rest.starts_with('-') || rest.starts_with("::") || rest.starts_with('.')
    } else {
        false
    }
}

/// Configuration for a non-blocking [`AsyncLogger`] instance.
#[derive(Debug, Clone)]
pub struct LogConfig {
    pub path: PathBuf,
    pub max_file_bytes: u64,
    pub max_rotated_files: usize,
    pub channel_capacity: usize,
    pub filter: LogFilter,
    pub mirror_stderr: bool,
}

impl LogConfig {
    pub fn default_global() -> Self {
        Self {
            path: log_file_path(),
            max_file_bytes: DEFAULT_MAX_LOG_BYTES,
            max_rotated_files: DEFAULT_MAX_ROTATED_FILES,
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
            filter: LogFilter::from_env(),
            mirror_stderr: true,
        }
    }
}

#[derive(Debug)]
struct LogRecord {
    ts: String,
    level: LogLevel,
    component: String,
    message: String,
    fields: Vec<(String, String)>,
}

enum LogCommand {
    Write(LogRecord),
    Flush(mpsc::SyncSender<()>),
}

/// Non-blocking, bounded-queue, background-thread structured logger.
pub struct AsyncLogger {
    tx: SyncSender<LogCommand>,
    filter: LogFilter,
    dropped: Arc<AtomicU64>,
}

impl AsyncLogger {
    pub fn start(config: LogConfig) -> Self {
        let capacity = config.channel_capacity.max(1);
        let (tx, rx) = mpsc::sync_channel::<LogCommand>(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_for_thread = Arc::clone(&dropped);
        let filter = config.filter.clone();

        let _ = std::thread::Builder::new()
            .name("agent-teams-logger".to_string())
            .spawn(move || {
                run_writer_loop(config, rx, dropped_for_thread);
            });

        Self {
            tx,
            filter,
            dropped,
        }
    }

    pub fn is_enabled(&self, level: LogLevel, component: &str) -> bool {
        self.filter.enabled(level, component)
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn log(&self, level: LogLevel, component: &str, message: &str, fields: &[(&str, &str)]) {
        if !self.is_enabled(level, component) {
            return;
        }
        let record = LogRecord {
            ts: Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            level,
            component: component.to_string(),
            message: message.to_string(),
            fields: fields
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        };
        match self.tx.try_send(LogCommand::Write(record)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Blocks briefly until all log records enqueued prior to this call are flushed to disk.
    pub fn flush(&self, timeout: Duration) -> bool {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self.tx.send(LogCommand::Flush(ack_tx)).is_err() {
            return false;
        }
        ack_rx.recv_timeout(timeout).is_ok()
    }
}

struct FileSink {
    path: PathBuf,
    max_file_bytes: u64,
    max_rotated_files: usize,
    mirror_stderr: bool,
    writer: Option<BufWriter<File>>,
    current_size: u64,
}

impl FileSink {
    fn new(config: &LogConfig) -> Self {
        Self {
            path: config.path.clone(),
            max_file_bytes: config.max_file_bytes.max(1024),
            max_rotated_files: config.max_rotated_files.max(1),
            mirror_stderr: config.mirror_stderr,
            writer: None,
            current_size: 0,
        }
    }

    fn ensure_open(&mut self) -> Option<&mut BufWriter<File>> {
        if self.writer.is_none() {
            if let Some(parent) = self.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let existing_len = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
            if let Ok(file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
            {
                self.current_size = existing_len;
                self.writer = Some(BufWriter::new(file));
            }
        }
        self.writer.as_mut()
    }

    fn rotate_if_needed(&mut self, incoming_bytes: u64) {
        if self.current_size == 0 && self.writer.is_none() {
            if let Ok(meta) = std::fs::metadata(&self.path) {
                self.current_size = meta.len();
            }
        }
        if self.current_size == 0
            || self.current_size.saturating_add(incoming_bytes) <= self.max_file_bytes
        {
            return;
        }
        if let Some(mut w) = self.writer.take() {
            let _ = w.flush();
        }
        rotate_log_files(&self.path, self.max_rotated_files);
        self.current_size = 0;
    }

    fn write_formatted_line(&mut self, level: LogLevel, line: &str) {
        let line_bytes = (line.len() + 1) as u64;
        self.rotate_if_needed(line_bytes);
        if let Some(w) = self.ensure_open() {
            if writeln!(w, "{line}").is_ok() {
                self.current_size = self.current_size.saturating_add(line_bytes);
            } else {
                // Drop broken handle so the next record attempts a clean reopen.
                self.writer = None;
            }
        }
        if self.mirror_stderr && matches!(level, LogLevel::Error | LogLevel::Warn) {
            eprintln!("{line}");
        }
    }

    fn flush(&mut self) {
        if let Some(w) = self.writer.as_mut() {
            let _ = w.flush();
        }
    }
}

fn rotated_path(base: &Path, index: usize) -> PathBuf {
    let mut os = base.as_os_str().to_os_string();
    os.push(format!(".{index}"));
    PathBuf::from(os)
}

fn rotate_log_files(base: &Path, max_rotated_files: usize) {
    if !base.exists() {
        return;
    }
    for idx in (1..max_rotated_files).rev() {
        let src = rotated_path(base, idx);
        let dst = rotated_path(base, idx + 1);
        if src.exists() {
            let _ = std::fs::rename(&src, &dst);
        }
    }
    let first_rotated = rotated_path(base, 1);
    let _ = std::fs::rename(base, first_rotated);
}

fn format_and_sanitize_record(rec: &LogRecord) -> String {
    let clean_component = sanitize_single_line(&rec.component);
    let clean_msg = sanitize_single_line(&rec.message);

    let mut out = format!(
        "[{}] [{}] [{}] {}",
        rec.ts,
        rec.level.as_str(),
        clean_component,
        clean_msg
    );

    if !rec.fields.is_empty() {
        for (key, val) in &rec.fields {
            let clean_key = sanitize_field_key(key);
            if clean_key.is_empty() {
                continue;
            }
            let clean_val = if is_sensitive_json_key(&clean_key) {
                "[REDACTED]".to_string()
            } else {
                sanitize_single_line(val)
            };
            out.push(' ');
            out.push_str(&clean_key);
            out.push('=');
            append_logfmt_value(&mut out, &clean_val);
        }
    }

    out
}

fn sanitize_single_line(raw: &str) -> String {
    let sanitized = sanitize_sensitive_text(raw);
    sanitized.replace('\r', "").replace('\n', "\\n")
}

fn sanitize_field_key(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect()
}

fn append_logfmt_value(out: &mut String, value: &str) {
    let needs_quotes = value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '=' | '\\'));
    if !needs_quotes {
        out.push_str(value);
        return;
    }
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            other => out.push(other),
        }
    }
    out.push('"');
}

fn run_writer_loop(config: LogConfig, rx: mpsc::Receiver<LogCommand>, dropped: Arc<AtomicU64>) {
    let mut sink = FileSink::new(&config);
    let mut last_reported_dropped: u64 = 0;

    while let Ok(first) = rx.recv() {
        let mut processed = 0usize;
        let mut current = Some(first);

        while let Some(cmd) = current.take() {
            match cmd {
                LogCommand::Write(rec) => {
                    let cur_dropped = dropped.load(Ordering::Relaxed);
                    if cur_dropped > last_reported_dropped {
                        let delta = cur_dropped - last_reported_dropped;
                        last_reported_dropped = cur_dropped;
                        let notice = format!(
                            "[{}] [WARN] [logging] dropped_log_records count={} total_dropped={}",
                            rec.ts, delta, cur_dropped
                        );
                        sink.write_formatted_line(LogLevel::Warn, &notice);
                    }
                    let line = format_and_sanitize_record(&rec);
                    sink.write_formatted_line(rec.level, &line);
                    processed += 1;
                }
                LogCommand::Flush(ack) => {
                    sink.flush();
                    let _ = ack.send(());
                    processed = 0;
                }
            }

            if processed >= BATCH_FLUSH_LIMIT {
                sink.flush();
                processed = 0;
            }

            if let Ok(next) = rx.try_recv() {
                current = Some(next);
            }
        }

        sink.flush();
    }

    sink.flush();
}

static GLOBAL_LOGGER: OnceLock<AsyncLogger> = OnceLock::new();

fn global_logger() -> &'static AsyncLogger {
    GLOBAL_LOGGER.get_or_init(|| AsyncLogger::start(LogConfig::default_global()))
}

pub fn log_file_path() -> PathBuf {
    data_dir().join("logs").join("agent-teams.log")
}

/// Flushes buffered global log records to disk (best-effort, bounded by a 2s timeout).
pub fn flush() {
    if let Some(logger) = GLOBAL_LOGGER.get() {
        let _ = logger.flush(Duration::from_secs(2));
    }
}

/// Returns total number of global log records dropped due to channel backpressure.
pub fn dropped_log_count() -> u64 {
    GLOBAL_LOGGER
        .get()
        .map(AsyncLogger::dropped_count)
        .unwrap_or(0)
}

pub fn log_line(level: &str, component: &str, message: &str) {
    let parsed = LogLevel::parse(level).unwrap_or(LogLevel::Info);
    global_logger().log(parsed, component, message, &[]);
}

pub fn log_event(level: LogLevel, component: &str, event: &str, fields: &[(&str, &str)]) {
    global_logger().log(level, component, event, fields);
}

pub fn trace(component: &str, message: &str) {
    global_logger().log(LogLevel::Trace, component, message, &[]);
}

pub fn debug(component: &str, message: &str) {
    global_logger().log(LogLevel::Debug, component, message, &[]);
}

pub fn info(component: &str, message: &str) {
    global_logger().log(LogLevel::Info, component, message, &[]);
}

pub fn warn(component: &str, message: &str) {
    global_logger().log(LogLevel::Warn, component, message, &[]);
}

pub fn error(component: &str, message: &str) {
    global_logger().log(LogLevel::Error, component, message, &[]);
}

pub fn debug_fields(component: &str, event: &str, fields: &[(&str, &str)]) {
    global_logger().log(LogLevel::Debug, component, event, fields);
}

pub fn info_fields(component: &str, event: &str, fields: &[(&str, &str)]) {
    global_logger().log(LogLevel::Info, component, event, fields);
}

pub fn warn_fields(component: &str, event: &str, fields: &[(&str, &str)]) {
    global_logger().log(LogLevel::Warn, component, event, fields);
}

pub fn error_fields(component: &str, event: &str, fields: &[(&str, &str)]) {
    global_logger().log(LogLevel::Error, component, event, fields);
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn test_log_filter_parses_rust_log_directives_and_component_specificity() {
        let default_f = LogFilter::parse("");
        assert!(default_f.enabled(LogLevel::Error, "mcp"));
        assert!(default_f.enabled(LogLevel::Warn, "mcp"));
        assert!(default_f.enabled(LogLevel::Info, "mcp"));
        assert!(!default_f.enabled(LogLevel::Debug, "mcp"));

        let f = LogFilter::parse("warn,mcp=debug,mcp-team=trace,scheduler=off");
        assert!(f.enabled(LogLevel::Warn, "orchestrator"));
        assert!(!f.enabled(LogLevel::Info, "orchestrator"));
        assert!(f.enabled(LogLevel::Debug, "mcp"));
        assert!(f.enabled(LogLevel::Debug, "mcp-master"));
        assert!(!f.enabled(LogLevel::Trace, "mcp-master"));
        assert!(f.enabled(LogLevel::Trace, "mcp-team"));
        assert!(!f.enabled(LogLevel::Error, "scheduler"));
    }

    #[test]
    fn test_async_logger_redacts_secrets_and_formats_structured_fields_single_line() {
        let dir = std::env::temp_dir().join(format!("agent-teams-log-redact-{}", Uuid::new_v4()));
        let path = dir.join("agent-teams.log");
        let logger = AsyncLogger::start(LogConfig {
            path: path.clone(),
            max_file_bytes: 64 * 1024,
            max_rotated_files: 2,
            channel_capacity: 128,
            filter: LogFilter::parse("debug"),
            mirror_stderr: false,
        });

        logger.log(
            LogLevel::Warn,
            "worker-acp-stderr",
            "Authorization: Bearer super_secret_jwt_12345\nOPENAI_API_KEY=sk-proj-SecretKey9876543210 /Users/tinystone/repo",
            &[
                ("mcp_url", "http://127.0.0.1:54321/mcp/0123456789abcdef0123456789abcdef/"),
                ("token", "plain_unprefixed_secret_value"),
                ("auth-token", "raw_hyphen_auth_secret"),
                ("client-secret", "raw_hyphen_client_secret"),
                ("api_key", "ghp_1234567890abcdefABCDEF123456"),
                ("duration_ms", "42"),
            ],
        );
        logger.log(LogLevel::Trace, "worker-acp-stderr", "should be filtered out", &[]);

        assert!(logger.flush(Duration::from_secs(2)));
        let content = std::fs::read_to_string(&path).expect("read log file");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 1, "expected strictly single-line sanitized log record");

        let line = lines[0];
        for forbidden in [
            "super_secret_jwt_12345",
            "SecretKey9876543210",
            "tinystone",
            "0123456789abcdef0123456789abcdef",
            "plain_unprefixed_secret_value",
            "raw_hyphen_auth_secret",
            "raw_hyphen_client_secret",
            "1234567890abcdefABCDEF123456",
            "should be filtered out",
        ] {
            assert!(
                !line.contains(forbidden),
                "sensitive or filtered value '{forbidden}' leaked into log line: {line}"
            );
        }
        assert!(line.contains("[WARN] [worker-acp-stderr]"));
        assert!(line.contains("Bearer [REDACTED]"));
        assert!(line.contains("OPENAI_API_KEY=[REDACTED]"));
        assert!(line.contains("~/repo"));
        assert!(line.contains("http://127.0.0.1:54321/mcp/[REDACTED]"));
        assert!(line.contains("duration_ms=42"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_async_logger_rotates_files_and_handles_concurrent_nonblocking_writes() {
        let dir = std::env::temp_dir().join(format!("agent-teams-log-rotate-{}", Uuid::new_v4()));
        let path = dir.join("agent-teams.log");
        let logger = Arc::new(AsyncLogger::start(LogConfig {
            path: path.clone(),
            max_file_bytes: 1024, // 1 KiB threshold to trigger multi-generation rotation
            max_rotated_files: 2,
            channel_capacity: 512,
            filter: LogFilter::parse("info"),
            mirror_stderr: false,
        }));

        let mut handles = Vec::new();
        for worker_idx in 0..4 {
            let l = Arc::clone(&logger);
            handles.push(std::thread::spawn(move || {
                for i in 0..25 {
                    let msg = format!(
                        "concurrent_event worker={} seq={} payload={}",
                        worker_idx,
                        i,
                        "x".repeat(48)
                    );
                    l.log(
                        LogLevel::Info,
                        "scheduler",
                        &msg,
                        &[("worker", &worker_idx.to_string())],
                    );
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert!(logger.flush(Duration::from_secs(2)));
        assert_eq!(logger.dropped_count(), 0);

        let rot1 = rotated_path(&path, 1);
        let rot2 = rotated_path(&path, 2);
        let rot3 = rotated_path(&path, 3);
        assert!(path.exists(), "active log file must exist");
        assert!(rot1.exists(), "first rotated log (.log.1) must exist");
        assert!(rot2.exists(), "second rotated log (.log.2) must exist");
        assert!(!rot3.exists(), "rotations beyond max_rotated_files must not exist");

        let active_len = std::fs::metadata(&path).unwrap().len();
        assert!(
            active_len <= 1024,
            "active log size ({active_len}) should stay within max_file_bytes"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_async_logger_does_not_rotate_empty_file_on_oversized_single_line() {
        let dir =
            std::env::temp_dir().join(format!("agent-teams-log-oversized-{}", Uuid::new_v4()));
        let path = dir.join("agent-teams.log");
        let logger = AsyncLogger::start(LogConfig {
            path: path.clone(),
            max_file_bytes: 1024,
            max_rotated_files: 2,
            channel_capacity: 16,
            filter: LogFilter::parse("info"),
            mirror_stderr: false,
        });

        let oversized = "a".repeat(2048);
        logger.log(LogLevel::Info, "test", &oversized, &[]);
        assert!(logger.flush(Duration::from_secs(2)));

        assert!(path.exists(), "oversized first record must write to active log");
        assert!(
            !rotated_path(&path, 1).exists(),
            "empty log file must not trigger bogus rotation on an oversized first line"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
