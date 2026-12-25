use crate::models::data_dir;
use chrono::Local;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn log_file_path() -> PathBuf {
    data_dir().join("logs").join("agent-teams.log")
}

pub fn log_line(level: &str, component: &str, message: &str) {
    let _guard = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = log_file_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    // Simple size-based rotation at 5 MB
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 5 * 1024 * 1024 {
            let rotated = path.with_extension("log.1");
            let _ = std::fs::rename(&path, rotated);
        }
    }

    let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    let clean_msg = message.replace('\r', "");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{}] [{}] [{}] {}", ts, level, component, clean_msg);
    }
    if level == "ERROR" || level == "WARN" {
        eprintln!("[{}] [{}] [{}] {}", ts, level, component, clean_msg);
    }
}

pub fn info(component: &str, message: &str) {
    log_line("INFO", component, message);
}

pub fn warn(component: &str, message: &str) {
    log_line("WARN", component, message);
}

pub fn error(component: &str, message: &str) {
    log_line("ERROR", component, message);
}
