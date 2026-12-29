//! Pure Rust core engine for **Agent Teams**.
//!
//! Compile-time isolated from Tauri / WebView so any native GUI (SwiftUI, GPUI, Iced, Slint)
//! or headless daemon can embed `agent-teams-core` directly by implementing `host::HostBridge`.

pub mod attachments;
pub mod dag;
pub mod db;
pub mod diagnostics;
pub mod directives;
pub mod git;
pub mod guardrails;
pub mod host;
pub mod i18n;
pub mod logging;
pub mod master;
pub mod mcp;
pub mod migrations;
pub mod models;
pub mod orchestrator;
pub mod recovery;
pub mod scheduler;
pub mod services;
pub mod shell_env;
pub mod skills;
pub mod system_profile;
pub mod worker;
