use crate::migrations::{
    self, MasterTelemetryStats, McpTelemetryStats, WorkerTelemetryStats,
};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const DEFAULT_RECENT_LOG_LINES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub os: String,
    pub arch: String,
    pub family: String,
    pub app_version: String,
    pub generated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbTableStats {
    pub table_name: String,
    pub row_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbDiagnosticStats {
    pub schema_version: u32,
    pub tables: Vec<DbTableStats>,
    pub task_status_counts: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTelemetryStat {
    pub provider: String,
    pub run_count: i64,
    pub total_tokens: i64,
    pub total_duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryDiagnosticStats {
    pub total_runs: i64,
    pub success_runs: i64,
    pub error_runs: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_tokens: i64,
    pub total_duration_ms: i64,
    pub avg_duration_ms: i64,
    pub by_provider: Vec<ProviderTelemetryStat>,
    pub worker: WorkerTelemetryStats,
    pub master: MasterTelemetryStats,
    pub mcp_tools: McpTelemetryStats,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticBundle {
    pub system: SystemInfo,
    pub database: DbDiagnosticStats,
    pub telemetry: TelemetryDiagnosticStats,
    pub providers: Value,
    pub recent_logs: Vec<String>,
    pub log_source: String,
    pub log_total_lines_read: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticExportResult {
    pub markdown_path: PathBuf,
    pub json_path: PathBuf,
    pub bundle: DiagnosticBundle,
}

// ---------- Secret & Local Path Redaction ----------

/// Redacts common API keys, tokens, Bearer headers, tokenized MCP URLs,
/// secret key-value pairs, and local user home paths from arbitrary UTF-8 text.
pub fn sanitize_sensitive_text(raw: &str) -> String {
    let pass1 = redact_auth_headers(raw);
    let pass2 = redact_mcp_tokenized_urls(&pass1);
    let pass3 = redact_kv_secrets(&pass2);
    let pass4 = redact_prefixed_secrets(&pass3);
    redact_user_home_paths(&pass4)
}

fn is_url_segment_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn take_url_segment(input: &str) -> usize {
    input
        .char_indices()
        .take_while(|&(_, c)| is_url_segment_char(c))
        .last()
        .map(|(idx, c)| idx + c.len_utf8())
        .unwrap_or(0)
}

/// Redacts embedded tokenized MCP endpoint URLs:
/// - `/mcp/team/<token>/<team_id>/<task_id>` -> `/mcp/team/[REDACTED]/<team_id>/<task_id>`
/// - Truncated `/mcp/team/<hex-token>` (when `<hex-token>` is >= 32 ASCII hex chars) -> `/mcp/team/[REDACTED]`
/// - `/mcp/<token>` or `/mcp/<token>/` -> `/mcp/[REDACTED]` (when `<token>` is >= 16 chars)
fn redact_mcp_tokenized_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < input.len() {
        let rest = &input[i..];

        if let Some(after) = rest.strip_prefix("/mcp/team/") {
            if !after.starts_with("[REDACTED]") {
                let seg1_len = take_url_segment(after);
                let is_three_segments = if seg1_len >= 16 && after[seg1_len..].starts_with('/') {
                    let after_seg1 = &after[seg1_len + 1..];
                    let seg2_len = take_url_segment(after_seg1);
                    if seg2_len > 0 && after_seg1[seg2_len..].starts_with('/') {
                        let after_seg2 = &after_seg1[seg2_len + 1..];
                        take_url_segment(after_seg2) > 0
                    } else {
                        false
                    }
                } else {
                    false
                };
                // Derived team worker HMAC tokens are 64-char hex strings; catching >= 32 pure hex
                // chars also protects truncated URLs (e.g. `/mcp/team/<token>/team-1` or `/mcp/team/<token>`)
                // without false-positiving on UUID team IDs in Bearer routes (UUIDs contain `-`).
                let is_hex_team_token = seg1_len >= 32
                    && after[..seg1_len]
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit());
                if is_three_segments || is_hex_team_token {
                    out.push_str("/mcp/team/[REDACTED]");
                    i += "/mcp/team/".len() + seg1_len;
                    continue;
                }
            }
        } else if let Some(after) = rest.strip_prefix("/mcp/") {
            if !after.starts_with("[REDACTED]") && !after.starts_with("team/") {
                let token_len = take_url_segment(after);
                let ends_master_segment = after[token_len..]
                    .strip_prefix('/')
                    .is_none_or(|r| take_url_segment(r) == 0);
                if token_len >= 16 && ends_master_segment {
                    out.push_str("/mcp/[REDACTED]");
                    i += "/mcp/".len() + token_len;
                    continue;
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

fn is_boundary_before(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => !(c.is_ascii_alphanumeric() || c == '_'),
    }
}

fn is_kv_boundary_before(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric(),
    }
}

fn is_path_segment_char(c: char) -> bool {
    !(c.is_whitespace()
        || matches!(
            c,
            '/' | '\\' | '"' | '\'' | '`' | ')' | ']' | '}' | '>' | ',' | ';' | ':'
        ))
}

fn redact_prefixed_secrets(input: &str) -> String {
    const PREFIXES: &[(&str, usize)] = &[
        ("github_pat_", 10),
        ("sk-proj-", 8),
        ("sk-ant-", 8),
        ("sk-or-", 8),
        ("sk_live_", 8),
        ("sk_test_", 8),
        ("sk-", 8),
        ("ghp_", 8),
        ("gho_", 8),
        ("ghu_", 8),
        ("ghs_", 8),
        ("ghr_", 8),
        ("AIza", 16),
        ("xoxb-", 8),
        ("xoxp-", 8),
        ("xoxa-", 8),
        ("xoxr-", 8),
        ("AKIA", 12),
    ];

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut prev_char: Option<char> = None;

    while i < input.len() {
        let rest = &input[i..];
        let mut matched: Option<(usize, &str)> = None;

        if is_boundary_before(prev_char) {
            for &(prefix, min_suffix) in PREFIXES {
                if let Some(after_prefix) = rest.strip_prefix(prefix) {
                    let suffix_len: usize = after_prefix
                        .char_indices()
                        .take_while(|&(_, c)| is_token_char(c))
                        .last()
                        .map(|(idx, c)| idx + c.len_utf8())
                        .unwrap_or(0);
                    if suffix_len >= min_suffix {
                        matched = Some((prefix.len() + suffix_len, prefix));
                        break;
                    }
                }
            }
        }

        if let Some((total_len, prefix)) = matched {
            out.push_str(prefix);
            out.push_str("[REDACTED]");
            prev_char = Some(']');
            i += total_len;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            prev_char = Some(ch);
            i += ch.len_utf8();
        }
    }

    out
}

fn redact_auth_headers(input: &str) -> String {
    const SCHEMES: &[&str] = &["Bearer ", "Basic "];

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut prev_char: Option<char> = None;

    while i < input.len() {
        let rest = &input[i..];
        let mut matched: Option<(usize, &str)> = None;

        if is_boundary_before(prev_char) {
            for &scheme in SCHEMES {
                if rest.len() >= scheme.len()
                    && rest.is_char_boundary(scheme.len())
                    && rest[..scheme.len()].eq_ignore_ascii_case(scheme)
                {
                    let original_scheme = &rest[..scheme.len()];
                    let after = &rest[scheme.len()..];
                    let ws_len: usize = after
                        .char_indices()
                        .take_while(|&(_, c)| c == ' ' || c == '\t')
                        .last()
                        .map(|(idx, c)| idx + c.len_utf8())
                        .unwrap_or(0);
                    let token_part = &after[ws_len..];
                    if token_part.starts_with("[REDACTED]") {
                        break;
                    }
                    let token_len: usize = token_part
                        .char_indices()
                        .take_while(|&(_, c)| is_token_char(c))
                        .last()
                        .map(|(idx, c)| idx + c.len_utf8())
                        .unwrap_or(0);
                    if token_len >= 1 {
                        matched = Some((scheme.len() + ws_len + token_len, original_scheme));
                        break;
                    }
                }
            }
        }

        if let Some((total_len, scheme_text)) = matched {
            out.push_str(scheme_text);
            out.push_str("[REDACTED]");
            prev_char = Some(']');
            i += total_len;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            prev_char = Some(ch);
            i += ch.len_utf8();
        }
    }

    out
}

fn redact_kv_secrets(input: &str) -> String {
    // Ordered longest-first so compound keys match before shorter suffixes.
    const SECRET_KEYS: &[&str] = &[
        "access_token",
        "refresh_token",
        "client_secret",
        "private_key",
        "auth_token",
        "api_token",
        "api_key",
        "api-key",
        "apikey",
        "password",
        "passwd",
        "secret",
        "token",
    ];

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut prev_char: Option<char> = None;

    while i < input.len() {
        let rest = &input[i..];
        let mut matched: Option<(usize, String)> = None;

        if is_kv_boundary_before(prev_char) {
            for &key in SECRET_KEYS {
                if rest.len() > key.len()
                    && rest.is_char_boundary(key.len())
                    && rest[..key.len()].eq_ignore_ascii_case(key)
                {
                    let mut pos = key.len();
                    // Allow optional closing quote if key was JSON-quoted, e.g. "api_key": "..."
                    let mut had_closing_quote = false;
                    if matches!(rest[pos..].chars().next(), Some('"' | '\'')) && prev_char == rest[pos..].chars().next() {
                        pos += 1;
                        had_closing_quote = true;
                    }

                    // Skip horizontal whitespace before separator.
                    while let Some(c) = rest[pos..].chars().next() {
                        if c == ' ' || c == '\t' {
                            pos += c.len_utf8();
                        } else {
                            break;
                        }
                    }

                    // Require `=` or `:` immediately after key.
                    let sep = match rest[pos..].chars().next() {
                        Some(c @ ('=' | ':')) => {
                            pos += 1;
                            c
                        }
                        _ => continue,
                    };

                    // Skip horizontal whitespace after separator.
                    while let Some(c) = rest[pos..].chars().next() {
                        if c == ' ' || c == '\t' {
                            pos += c.len_utf8();
                        } else {
                            break;
                        }
                    }

                    let prefix_verbatim = &rest[..pos];
                    let val_rest = &rest[pos..];

                    // Handle quoted value vs unquoted value.
                    if let Some(quote @ ('"' | '\'')) = val_rest.chars().next() {
                        let inner = &val_rest[1..];
                        if let Some(close_idx) = inner.find(quote) {
                            let val_slice = &inner[..close_idx];
                            if !val_slice.is_empty() && val_slice != "[REDACTED]" {
                                let replacement = format!("{prefix_verbatim}{quote}[REDACTED]{quote}");
                                matched = Some((pos + 1 + close_idx + 1, replacement));
                                break;
                            }
                        }
                    } else if !had_closing_quote || sep == ':' {
                        if val_rest.starts_with("[REDACTED]") {
                            break;
                        }
                        let val_len: usize = val_rest
                            .char_indices()
                            .take_while(|&(_, c)| {
                                !(c.is_whitespace()
                                    || matches!(
                                        c,
                                        '&' | ';' | ',' | '"' | '\'' | ')' | ']' | '}' | '>' | '\n' | '\r'
                                    ))
                            })
                            .last()
                            .map(|(idx, c)| idx + c.len_utf8())
                            .unwrap_or(0);
                        if val_len > 0 {
                            let replacement = format!("{prefix_verbatim}[REDACTED]");
                            matched = Some((pos + val_len, replacement));
                            break;
                        }
                    }
                }
            }
        }

        if let Some((consumed, replacement)) = matched {
            out.push_str(&replacement);
            prev_char = replacement.chars().last();
            i += consumed;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            prev_char = Some(ch);
            i += ch.len_utf8();
        }
    }

    out
}

fn redact_user_home_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < input.len() {
        let rest = &input[i..];

        // macOS `/Users/<name>` or Linux `/home/<name>`
        let unix_prefix = if rest.starts_with("/Users/") {
            Some("/Users/")
        } else if rest.starts_with("/home/") {
            Some("/home/")
        } else {
            None
        };

        if let Some(prefix) = unix_prefix {
            let after = &rest[prefix.len()..];
            let user_len: usize = after
                .char_indices()
                .take_while(|&(_, c)| is_path_segment_char(c))
                .last()
                .map(|(idx, c)| idx + c.len_utf8())
                .unwrap_or(0);
            if user_len > 0 {
                let consumed = prefix.len() + user_len;
                if rest[consumed..].starts_with('/') {
                    out.push_str("~/");
                    i += consumed + 1;
                } else {
                    out.push('~');
                    i += consumed;
                }
                continue;
            }
        }

        // Windows `<Drive>:\Users\<name>` or `<Drive>:/Users/<name>`
        if rest.len() >= 10 {
            let bytes = rest.as_bytes();
            if bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                let win_prefix = if rest[2..].starts_with("\\Users\\") {
                    Some(("\\Users\\", '\\'))
                } else if rest[2..].starts_with("/Users/") {
                    Some(("/Users/", '/'))
                } else {
                    None
                };

                if let Some((mid, sep)) = win_prefix {
                    let prefix_len = 2 + mid.len();
                    let after = &rest[prefix_len..];
                    let user_len: usize = after
                        .char_indices()
                        .take_while(|&(_, c)| is_path_segment_char(c))
                        .last()
                        .map(|(idx, c)| idx + c.len_utf8())
                        .unwrap_or(0);
                    if user_len > 0 {
                        let consumed = prefix_len + user_len;
                        if rest[consumed..].starts_with(sep) {
                            out.push('~');
                            out.push(sep);
                            i += consumed + 1;
                        } else {
                            out.push('~');
                            i += consumed;
                        }
                        continue;
                    }
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

pub(crate) fn is_sensitive_json_key(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase().replace('-', "_");
    if normalized.contains("tokens") || normalized == "token_count" || normalized == "tokencount" {
        return false;
    }
    matches!(
        normalized.as_str(),
        "apikey"
            | "api_key"
            | "token"
            | "accesstoken"
            | "access_token"
            | "refreshtoken"
            | "refresh_token"
            | "secret"
            | "clientsecret"
            | "client_secret"
            | "password"
            | "passwd"
            | "authorization"
            | "privatekey"
            | "private_key"
    ) || normalized.ends_with("_api_key")
        || normalized.ends_with("_token")
        || normalized.ends_with("_secret")
        || normalized.ends_with("_password")
}

/// Recursively sanitizes all strings and secret-named fields in a JSON value.
pub fn sanitize_json_value(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(sanitize_sensitive_text(s)),
        Value::Array(items) => Value::Array(items.iter().map(sanitize_json_value).collect()),
        Value::Object(map) => {
            let mut next = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_json_key(k) {
                    match v {
                        Value::Null | Value::Bool(_) => next.insert(k.clone(), v.clone()),
                        _ => next.insert(k.clone(), Value::String("[REDACTED]".to_string())),
                    };
                } else {
                    next.insert(k.clone(), sanitize_json_value(v));
                }
            }
            Value::Object(next)
        }
        other => other.clone(),
    }
}

// ---------- Diagnostic Collection & Export ----------

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn collect_db_stats(conn: &Connection) -> Result<DbDiagnosticStats> {
    let schema_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let schema_version = u32::try_from(schema_version).unwrap_or(0);

    const KNOWN_TABLES: &[&str] = &[
        "projects",
        "tasks",
        "task_events",
        "teams",
        "team_messages",
        "master_messages",
        "master_sessions",
        "attachments",
        "app_settings",
        "task_dependencies",
        "task_context_refs",
        "audit_logs",
        "telemetry_runs",
        "telemetry_tool_calls",
    ];

    let mut tables = Vec::new();
    for &table in KNOWN_TABLES {
        if table_exists(conn, table)? {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            let count: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
            tables.push(DbTableStats {
                table_name: table.to_string(),
                row_count: count,
            });
        }
    }

    let mut task_status_counts = BTreeMap::new();
    if table_exists(conn, "tasks")? {
        let mut stmt = conn.prepare(
            "SELECT status, COUNT(*) FROM tasks GROUP BY status ORDER BY status ASC",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        for row in rows {
            let (status, count) = row?;
            task_status_counts.insert(status, count);
        }
    }

    Ok(DbDiagnosticStats {
        schema_version,
        tables,
        task_status_counts,
    })
}

fn collect_telemetry_stats(conn: &Connection) -> Result<TelemetryDiagnosticStats> {
    if table_exists(conn, "telemetry_runs")? {
        let summary = migrations::summarize_telemetry(conn, None)?;
        let by_provider = summary
            .by_provider
            .into_iter()
            .map(|p| ProviderTelemetryStat {
                provider: p.key,
                run_count: p.run_count,
                total_tokens: p.total_tokens,
                total_duration_ms: p.total_duration_ms,
            })
            .collect();

        return Ok(TelemetryDiagnosticStats {
            total_runs: summary.total_runs,
            success_runs: summary.success_runs,
            error_runs: summary.error_runs,
            total_input_tokens: summary.total_input_tokens,
            total_output_tokens: summary.total_output_tokens,
            total_tokens: summary.total_tokens,
            total_duration_ms: summary.total_duration_ms,
            avg_duration_ms: summary.avg_duration_ms,
            by_provider,
            worker: summary.worker,
            master: summary.master,
            mcp_tools: summary.mcp_tools,
        });
    }

    // Fallback for pre-v4 DBs that only have `tasks.total_tokens`.
    if table_exists(conn, "tasks")? {
        let (task_count, total_tokens): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(total_tokens), 0) FROM tasks",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        return Ok(TelemetryDiagnosticStats {
            total_runs: task_count,
            success_runs: 0,
            error_runs: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_tokens,
            total_duration_ms: 0,
            avg_duration_ms: 0,
            by_provider: Vec::new(),
            worker: WorkerTelemetryStats::default(),
            master: MasterTelemetryStats::default(),
            mcp_tools: McpTelemetryStats::default(),
        });
    }

    Ok(TelemetryDiagnosticStats {
        total_runs: 0,
        success_runs: 0,
        error_runs: 0,
        total_input_tokens: 0,
        total_output_tokens: 0,
        total_tokens: 0,
        total_duration_ms: 0,
        avg_duration_ms: 0,
        by_provider: Vec::new(),
        worker: WorkerTelemetryStats::default(),
        master: MasterTelemetryStats::default(),
        mcp_tools: McpTelemetryStats::default(),
    })
}

fn read_tail_sanitized_lines(path: &Path, max_lines: usize) -> Result<(Vec<String>, usize)> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut ring = VecDeque::with_capacity(max_lines.min(1024));
    let mut total_lines = 0usize;

    for line_res in reader.lines() {
        let line = line_res?;
        total_lines += 1;
        if max_lines > 0 {
            if ring.len() == max_lines {
                ring.pop_front();
            }
            ring.push_back(sanitize_sensitive_text(&line));
        }
    }

    Ok((ring.into_iter().collect(), total_lines))
}

/// Collects a fully sanitized diagnostic bundle without touching disk outside `log_path`.
pub fn collect_diagnostic_bundle(
    conn: &Connection,
    log_path: Option<&Path>,
    providers_json: &Value,
) -> Result<DiagnosticBundle> {
    let system = SystemInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        family: std::env::consts::FAMILY.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        generated_at: Utc::now().to_rfc3339(),
    };

    let database = collect_db_stats(conn)?;
    let telemetry = collect_telemetry_stats(conn)?;
    let providers = sanitize_json_value(providers_json);

    let (recent_logs, log_source, log_total_lines_read) = match log_path {
        Some(path) if path.exists() => {
            let (lines, total) = read_tail_sanitized_lines(path, DEFAULT_RECENT_LOG_LINES)?;
            (
                lines,
                sanitize_sensitive_text(&path.to_string_lossy()),
                total,
            )
        }
        Some(path) => (
            Vec::new(),
            format!(
                "{} (not found)",
                sanitize_sensitive_text(&path.to_string_lossy())
            ),
            0,
        ),
        None => (Vec::new(), "<none>".to_string(), 0),
    };

    Ok(DiagnosticBundle {
        system,
        database,
        telemetry,
        providers,
        recent_logs,
        log_source,
        log_total_lines_read,
    })
}

/// Renders a human-readable Markdown diagnostic report from a `DiagnosticBundle`.
pub fn render_diagnostic_markdown(bundle: &DiagnosticBundle) -> String {
    let mut md = String::new();
    md.push_str("# Agent Teams Diagnostic Report\n\n");

    md.push_str("## 1. System Information\n");
    md.push_str(&format!("- **Generated At**: `{}`\n", bundle.system.generated_at));
    md.push_str(&format!("- **App Version**: `{}`\n", bundle.system.app_version));
    md.push_str(&format!(
        "- **Platform**: `{}` / `{}` ({})\n\n",
        bundle.system.os, bundle.system.arch, bundle.system.family
    ));

    md.push_str("## 2. Database Summary\n");
    md.push_str(&format!(
        "- **Schema Version (`PRAGMA user_version`)**: `v{}`\n\n",
        bundle.database.schema_version
    ));
    md.push_str("| Table | Rows |\n|---|---:|\n");
    for t in &bundle.database.tables {
        md.push_str(&format!("| `{}` | {} |\n", t.table_name, t.row_count));
    }
    if !bundle.database.task_status_counts.is_empty() {
        md.push_str("\n### Task Status Distribution\n");
        md.push_str("| Status | Count |\n|---|---:|\n");
        for (status, count) in &bundle.database.task_status_counts {
            md.push_str(&format!("| `{}` | {} |\n", status, count));
        }
    }
    md.push('\n');

    md.push_str("## 3. Telemetry & Token / Latency Report\n");
    md.push_str(&format!(
        "- **Total Runs**: {} (success: {}, error: {})\n",
        bundle.telemetry.total_runs, bundle.telemetry.success_runs, bundle.telemetry.error_runs
    ));
    md.push_str(&format!(
        "- **Total Tokens**: {} (input: {}, output: {})\n",
        bundle.telemetry.total_tokens,
        bundle.telemetry.total_input_tokens,
        bundle.telemetry.total_output_tokens
    ));
    md.push_str(&format!(
        "- **Total Duration**: {} ms (avg: {} ms)\n\n",
        bundle.telemetry.total_duration_ms, bundle.telemetry.avg_duration_ms
    ));

    let w = &bundle.telemetry.worker;
    if w.total_runs > 0 {
        md.push_str("### Worker Execution Metrics\n");
        md.push_str(&format!(
            "- **Runs**: {} (success: {}, error: {}, stopped: {}, failure rate: {:.1}%)\n",
            w.total_runs,
            w.success_runs,
            w.error_runs,
            w.stopped_runs,
            w.failure_rate * 100.0
        ));
        md.push_str(&format!(
            "- **Duration**: total {} ms | avg {} ms | max {} ms\n",
            w.total_duration_ms, w.avg_duration_ms, w.max_duration_ms
        ));
        md.push_str(&format!(
            "- **Reliability**: stalls {} ({} runs, {} auto-settled) | retries {} ({} runs)\n\n",
            w.total_stalls, w.stalled_runs, w.auto_settled_runs, w.total_retries, w.retried_runs
        ));
    }

    let m = &bundle.telemetry.master;
    if m.total_turns > 0 {
        md.push_str("### Master Orchestrator Metrics\n");
        md.push_str(&format!(
            "- **Turns**: {} (success: {}, error: {}, cancelled: {}, failure rate: {:.1}%)\n",
            m.total_turns,
            m.success_turns,
            m.error_turns,
            m.cancelled_turns,
            m.failure_rate * 100.0
        ));
        md.push_str(&format!(
            "- **Duration & Retries**: avg {} ms | max {} ms | retries {} | tokens {}\n\n",
            m.avg_duration_ms, m.max_duration_ms, m.total_retries, m.total_tokens
        ));
    }

    let mcp = &bundle.telemetry.mcp_tools;
    if mcp.total_calls > 0 {
        md.push_str("### MCP Tool Call Metrics\n");
        md.push_str(&format!(
            "- **Calls**: {} (success: {}, error: {}, validation/policy errors: {}, failure rate: {:.1}%)\n",
            mcp.total_calls,
            mcp.success_calls,
            mcp.error_calls,
            mcp.validation_error_calls,
            mcp.failure_rate * 100.0
        ));
        md.push_str(&format!(
            "- **Latency**: total {} ms | avg {} ms | max {} ms\n\n",
            mcp.total_duration_ms, mcp.avg_duration_ms, mcp.max_duration_ms
        ));
        if !mcp.by_tool.is_empty() {
            md.push_str("| Plane | Tool | Calls | Errors | Validation Errors | Failure Rate | Avg (ms) | Max (ms) |\n|---|---|---:|---:|---:|---:|---:|---:|\n");
            for t in &mcp.by_tool {
                md.push_str(&format!(
                    "| `{}` | `{}` | {} | {} | {} | {:.1}% | {} | {} |\n",
                    t.plane,
                    t.tool_name,
                    t.call_count,
                    t.error_count,
                    t.validation_error_count,
                    t.failure_rate * 100.0,
                    t.avg_duration_ms,
                    t.max_duration_ms
                ));
            }
            md.push('\n');
        }
    }

    if !bundle.telemetry.by_provider.is_empty() {
        md.push_str("| Provider | Runs | Total Tokens | Total Duration (ms) |\n|---|---:|---:|---:|\n");
        for p in &bundle.telemetry.by_provider {
            md.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                p.provider, p.run_count, p.total_tokens, p.total_duration_ms
            ));
        }
        md.push('\n');
    }

    md.push_str("## 4. Provider Health (Sanitized)\n");
    let providers_pretty =
        serde_json::to_string_pretty(&bundle.providers).unwrap_or_else(|_| "{}".to_string());
    md.push_str("```json\n");
    md.push_str(&providers_pretty);
    md.push_str("\n```\n\n");

    md.push_str(&format!(
        "## 5. Recent Logs (last {} of {} lines from `{}`)\n",
        bundle.recent_logs.len(),
        bundle.log_total_lines_read,
        bundle.log_source
    ));
    md.push_str("```log\n");
    for line in &bundle.recent_logs {
        md.push_str(line);
        md.push('\n');
    }
    md.push_str("```\n");

    sanitize_sensitive_text(&md)
}

/// Collects a sanitized diagnostic bundle and writes both `.md` and `.json` files to `output_dir`.
pub fn export_diagnostic_bundle(
    conn: &Connection,
    log_path: Option<&Path>,
    providers_json: &Value,
    output_dir: &Path,
) -> Result<DiagnosticExportResult> {
    std::fs::create_dir_all(output_dir)?;

    let bundle = collect_diagnostic_bundle(conn, log_path, providers_json)?;
    let ts = Utc::now().format("%Y%m%d-%H%M%S");
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let stem = format!("agent-teams-diagnostic-{ts}-{suffix}");

    let markdown_path = output_dir.join(format!("{stem}.md"));
    let json_path = output_dir.join(format!("{stem}.json"));

    let markdown = render_diagnostic_markdown(&bundle);
    let json_str = serde_json::to_string_pretty(&bundle)?;

    std::fs::write(&markdown_path, markdown)?;
    std::fs::write(&json_path, json_str)?;

    Ok(DiagnosticExportResult {
        markdown_path,
        json_path,
        bundle,
    })
}
