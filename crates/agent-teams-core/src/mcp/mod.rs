//! Embedded Streamable HTTP MCP Server with physical security plane isolation:
//! - Orchestration Plane (`/mcp/{token}`) -> `master_tools` (authenticated with `master_secret`)
//! - Collaboration Plane (`/mcp/team/{token}/{team_id}/{task_id}`) -> `team_tools`
//!   (authenticated with per-worker HMAC-SHA256 token bound to `(team_signing_secret, team_id, task_id)`)

pub mod master_tools;
pub mod result;
pub mod team_tools;

use crate::logging;
use crate::migrations::McpToolCallTelemetry;
use crate::orchestrator::Orchestrator;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use uuid::Uuid;

pub const CODEX_MCP_TOKEN_ENV_VAR: &str = "AGENT_TEAMS_MCP_TOKEN";
const MCP_MASTER_SECRET_KEY: &str = "mcp_master_secret";
const MCP_TEAM_SIGNING_SECRET_KEY: &str = "mcp_team_signing_secret";
const MCP_PREFERRED_PORT_KEY: &str = "mcp_preferred_port";

/// Computes a non-reversible SHA-256 fingerprint binding a Master CLI session to a specific
/// `(mcp_url, master_workspace)` pair without persisting raw tokens in settings/logs.
pub fn compute_mcp_binding_fingerprint(mcp_url: &str, workspace: &std::path::Path) -> String {
    let canonical_ws = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let payload = format!(
        "mcp-bind-v1:{}:{}",
        mcp_url.trim(),
        canonical_ws.to_string_lossy()
    );
    hex_encode(&sha256(payload.as_bytes()))
}

fn load_or_create_persistent_secret(db: &crate::db::Database, key: &str) -> String {
    if let Ok(Some(existing)) = db.get_setting(key) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return trimmed.to_string();
        }
    }
    let fresh = generate_secret();
    let _ = db.set_setting(key, &fresh);
    fresh
}

async fn bind_preferred_loopback_listener(db: &crate::db::Database) -> anyhow::Result<TcpListener> {
    if let Ok(Some(raw_port)) = db.get_setting(MCP_PREFERRED_PORT_KEY) {
        if let Ok(port) = raw_port.trim().parse::<u16>() {
            if port >= 1024 {
                if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                    return Ok(listener);
                }
            }
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let _ = db.set_setting(MCP_PREFERRED_PORT_KEY, &port.to_string());
    Ok(listener)
}

/// Splits a tokenized embedded MCP URL into `(tokenless_url, token)`:
/// - `http://127.0.0.1:<port>/mcp/<token>` -> `("http://127.0.0.1:<port>/mcp", "<token>")`
/// - `http://127.0.0.1:<port>/mcp/team/<token>/<team_id>/<task_id>` ->
///   `("http://127.0.0.1:<port>/mcp/team/<team_id>/<task_id>", "<token>")`
pub fn split_mcp_url_and_token(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim().trim_end_matches('/');
    if let Some((origin, rest)) = trimmed.split_once("/mcp/team/") {
        let mut parts = rest.split('/');
        let token = parts.next()?.trim();
        let team_id = parts.next()?.trim();
        let task_id = parts.next()?.trim();
        if parts.next().is_some()
            || token.is_empty()
            || team_id.is_empty()
            || task_id.is_empty()
        {
            return None;
        }
        return Some((
            format!("{}/mcp/team/{}/{}", origin, team_id, task_id),
            token.to_string(),
        ));
    }
    if let Some((origin, token)) = trimmed.split_once("/mcp/") {
        let token = token.trim();
        if !token.is_empty() && !token.contains('/') {
            return Some((format!("{}/mcp", origin), token.to_string()));
        }
    }
    None
}

/// RAII guard for a private (`0600`) temporary MCP JSON config file passed via `--mcp-config <path>`.
#[derive(Debug)]
pub struct TempMcpConfigGuard {
    path: Option<PathBuf>,
}

impl TempMcpConfigGuard {
    pub fn path(&self) -> &std::path::Path {
        self.path.as_deref().unwrap_or_else(|| std::path::Path::new(""))
    }

    /// Consumes the guard without deleting the file, returning its path for caller-managed cleanup.
    pub fn into_path(mut self) -> PathBuf {
        self.path.take().unwrap_or_default()
    }
}

impl Drop for TempMcpConfigGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Writes a private (`0600` on Unix) temporary MCP JSON config file so tokenized URLs
/// never appear in child process `argv`.
pub fn write_secure_mcp_config_file(
    server_name: &str,
    mcp_url: &str,
) -> anyhow::Result<TempMcpConfigGuard> {
    let cfg = json!({
        "mcpServers": {
            server_name: {
                "type": "http",
                "url": mcp_url
            }
        }
    });
    let serialized = serde_json::to_string(&cfg)?;
    let path = std::env::temp_dir().join(format!("agent-teams-mcp-{}.json", Uuid::new_v4()));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path)?;
    file.write_all(serialized.as_bytes())?;
    file.flush()?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(TempMcpConfigGuard { path: Some(path) })
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let val = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = val.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("Bearer") {
        let token = token.trim();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

#[derive(Clone)]
struct McpAppState {
    orch: Arc<Orchestrator>,
    master_secret: String,
    team_signing_secret: String,
}

fn generate_secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Constant-time byte-slice comparison to prevent timing side-channels on token verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// Pure-Rust FIPS 180-4 SHA-256 (zero external crate dependencies).
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Pure-Rust RFC 2104 HMAC-SHA256.
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0u8; 64];
    let mut opad = [0u8; 64];
    for i in 0..64 {
        ipad[i] = k_block[i] ^ 0x36;
        opad[i] = k_block[i] ^ 0x5c;
    }

    let mut inner_input = Vec::with_capacity(64 + msg.len());
    inner_input.extend_from_slice(&ipad);
    inner_input.extend_from_slice(msg);
    let inner_hash = sha256(&inner_input);

    let mut outer_input = [0u8; 96];
    outer_input[..64].copy_from_slice(&opad);
    outer_input[64..].copy_from_slice(&inner_hash);
    sha256(&outer_input)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Derives a per-worker collaboration token cryptographically bound to
/// `(team_signing_secret, team_id, task_id)` using length-prefixed HMAC-SHA256.
pub fn derive_team_worker_token(
    team_signing_secret: &str,
    team_id: &str,
    task_id: &str,
) -> String {
    let tid = team_id.trim();
    let wid = task_id.trim();
    let message = format!("team-token-v1:{}:{}:{}:{}", tid.len(), tid, wid.len(), wid);
    let mac = hmac_sha256(team_signing_secret.as_bytes(), message.as_bytes());
    hex_encode(&mac)
}

/// Validates that an HTTP `Host` header or URI authority targets a loopback address only
/// (`127.0.0.1`, `localhost`, or `[::1]`, with optional numeric port).
pub(crate) fn is_allowed_loopback_host(raw: &str) -> bool {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return false;
    }
    let (host, port_opt) = if let Some(rest) = raw.strip_prefix('[') {
        let Some(end_bracket) = rest.find(']') else {
            return false;
        };
        let ipv6 = &rest[..end_bracket];
        let after = &rest[end_bracket + 1..];
        let port = if after.is_empty() {
            None
        } else if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        if ipv6 != "::1" {
            return false;
        }
        ("[::1]", port)
    } else {
        match raw.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (raw, None),
        }
    };

    if let Some(port) = port_opt {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err()
        {
            return false;
        }
    }

    host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "[::1]"
}

/// Validates that a present HTTP `Origin` header is strictly loopback or Tauri localhost:
/// `http(s)://localhost[:port]`, `http(s)://127.0.0.1[:port]`, `http(s)://[::1][:port]`,
/// or `tauri://localhost[:port]`.
pub(crate) fn is_allowed_loopback_origin(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if let Some(rest) = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))
    {
        return is_allowed_loopback_host(rest);
    }
    if let Some(rest) = raw.strip_prefix("tauri://") {
        let (host, port_opt) = match rest.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        };
        if !host.eq_ignore_ascii_case("localhost") {
            return false;
        }
        if let Some(port) = port_opt {
            if port.is_empty()
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return false;
            }
        }
        return true;
    }
    false
}

/// Enforces loopback-only `Host` and `Origin` headers to defend against DNS rebinding and CSRF.
pub(crate) fn validate_loopback_request(
    headers: &HeaderMap,
    uri_authority: Option<&str>,
) -> Result<(), &'static str> {
    // Reject multiple Host headers (request smuggling defense) and any non-loopback Host
    let mut host_iter = headers.get_all(header::HOST).iter();
    if let Some(first_host) = host_iter.next() {
        if host_iter.next().is_some() {
            return Err("forbidden: duplicate Host header");
        }
        let Ok(host_str) = first_host.to_str() else {
            return Err("forbidden: invalid Host header");
        };
        if !is_allowed_loopback_host(host_str) {
            return Err("forbidden: non-loopback Host header");
        }
    }

    if let Some(auth) = uri_authority {
        if !is_allowed_loopback_host(auth) {
            return Err("forbidden: non-loopback authority");
        }
    }

    // Origin is optional (native CLI clients omit it); when present, it must be strictly loopback/tauri
    let mut origin_iter = headers.get_all(header::ORIGIN).iter();
    if let Some(first_origin) = origin_iter.next() {
        if origin_iter.next().is_some() {
            return Err("forbidden: duplicate Origin header");
        }
        let Ok(origin_str) = first_origin.to_str() else {
            return Err("forbidden: invalid Origin header");
        };
        if !is_allowed_loopback_origin(origin_str) {
            return Err("forbidden: non-loopback Origin header");
        }
    }

    Ok(())
}

/// Classifies an MCP tool error message into a low-cardinality telemetry bucket.
pub(crate) fn classify_mcp_error_kind(err_msg: &str) -> &'static str {
    let trimmed = err_msg.trim();
    if trimmed.contains("控制面隔离") {
        "control_plane"
    } else if trimmed.starts_with("未知工具") || trimmed.starts_with("未知团队协作工具")
    {
        "unknown_tool"
    } else if trimmed.contains("缺少")
        || trimmed.contains("不能为空")
        || trimmed.contains("过短")
        || trimmed.contains("歧义")
        || trimmed.contains("无效")
        || trimmed.contains("非法")
        || trimmed.contains("格式")
        || trimmed.contains("参数")
    {
        "validation"
    } else {
        "execution"
    }
}

fn record_mcp_tool_observability(
    orch: &Orchestrator,
    plane: &str,
    tool_name: &str,
    task_id: Option<&str>,
    team_id: Option<&str>,
    ok: bool,
    error_kind: &str,
    duration_ms: i64,
    err_detail: Option<&str>,
) {
    let duration_str = duration_ms.to_string();
    let ok_str = if ok { "true" } else { "false" };
    let tool_label = if tool_name.trim().is_empty() {
        "<empty>"
    } else {
        tool_name.trim()
    };

    if ok {
        let mut fields = vec![
            ("plane", plane),
            ("tool", tool_label),
            ("ok", ok_str),
            ("duration_ms", duration_str.as_str()),
        ];
        if let Some(tid) = team_id {
            fields.push(("team_id", tid));
        }
        if let Some(wid) = task_id {
            fields.push(("task_id", wid));
        }
        logging::info_fields("mcp", "tool_call", &fields);
    } else {
        let preview: String = err_detail
            .unwrap_or("")
            .trim()
            .chars()
            .take(240)
            .collect();
        let mut fields = vec![
            ("plane", plane),
            ("tool", tool_label),
            ("ok", ok_str),
            ("error_kind", error_kind),
            ("duration_ms", duration_str.as_str()),
            ("error", preview.as_str()),
        ];
        if let Some(tid) = team_id {
            fields.push(("team_id", tid));
        }
        if let Some(wid) = task_id {
            fields.push(("task_id", wid));
        }
        if error_kind == "internal" {
            logging::error_fields("mcp", "tool_call_failed", &fields);
        } else {
            logging::warn_fields("mcp", "tool_call_failed", &fields);
        }
    }

    let rec = McpToolCallTelemetry {
        id: Uuid::new_v4().to_string(),
        plane: plane.to_string(),
        tool_name: tool_label.to_string(),
        task_id: task_id.map(str::to_string),
        team_id: team_id.map(str::to_string),
        ok,
        error_kind: error_kind.to_string(),
        duration_ms,
        created_at: Utc::now().timestamp_millis(),
    };
    if let Err(e) = orch.db.record_mcp_tool_call(&rec) {
        logging::warn("telemetry", &format!("记录 MCP 工具遥测失败: {}", e));
    }
}

async fn loopback_guard_middleware(req: Request, next: Next) -> Response {
    let authority = req.uri().authority().map(|a| a.as_str());
    if let Err(msg) = validate_loopback_request(req.headers(), authority) {
        logging::warn_fields("mcp", "loopback_rejected", &[("reason", msg)]);
        return (StatusCode::FORBIDDEN, msg).into_response();
    }
    next.run(req).await
}

fn build_mcp_router(state: McpAppState) -> Router {
    Router::new()
        .route("/mcp", post(handle_mcp_post_bearer))
        .route("/mcp/{token}", post(handle_mcp_post))
        .route(
            "/mcp/team/{team_id}/{task_id}",
            post(handle_team_mcp_post_bearer),
        )
        .route(
            "/mcp/team/{token}/{team_id}/{task_id}",
            post(handle_team_mcp_post),
        )
        .layer(middleware::from_fn(loopback_guard_middleware))
        .with_state(state)
}

pub async fn start_mcp_server(orch: Arc<Orchestrator>) -> anyhow::Result<String> {
    // Persist the per-installation loopback port and 256-bit secrets so resumed Master
    // and Team Worker CLI sessions stay connected cleanly across app restarts & updates.
    let master_secret = load_or_create_persistent_secret(&orch.db, MCP_MASTER_SECRET_KEY);
    let team_signing_secret =
        load_or_create_persistent_secret(&orch.db, MCP_TEAM_SIGNING_SECRET_KEY);
    orch.set_team_mcp_secret(team_signing_secret.clone());

    let listener = bind_preferred_loopback_listener(&orch.db).await?;
    let port = listener.local_addr()?.port();

    let state = McpAppState {
        orch,
        master_secret: master_secret.clone(),
        team_signing_secret,
    };

    let app = build_mcp_router(state);
    let url = format!("http://127.0.0.1:{}/mcp/{}", port, master_secret);

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(url)
}

async fn handle_mcp_post_bearer(
    State(state): State<McpAppState>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        logging::warn_fields(
            "mcp",
            "auth_rejected",
            &[("plane", "master"), ("reason", "missing_bearer")],
        );
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    dispatch_master_mcp_post(state, token, req).await
}

async fn handle_mcp_post(
    State(state): State<McpAppState>,
    Path(token): Path<String>,
    Json(req): Json<Value>,
) -> Response {
    dispatch_master_mcp_post(state, &token, req).await
}

async fn dispatch_master_mcp_post(state: McpAppState, token: &str, req: Value) -> Response {
    if state.master_secret.is_empty()
        || !constant_time_eq(token.as_bytes(), state.master_secret.as_bytes())
    {
        logging::warn_fields(
            "mcp",
            "auth_rejected",
            &[("plane", "master"), ("reason", "invalid_token")],
        );
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

    if method == "notifications/initialized" || id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    let req_id = id.unwrap_or(Value::Null);

    let result_val = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {
                "tools": {}
            },
            "serverInfo": {
                "name": "agent-teams-orchestrator",
                "version": "0.2.0"
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": master_tools::tool_definitions() })),
        "tools/call" => {
            let started = Instant::now();
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let orch = Arc::clone(&state.orch);
            let tool_name_for_exec = tool_name.clone();
            let exec_res = if master_tools::is_async_tool(&tool_name) {
                let res = master_tools::execute_async_tool_structured(&orch, &tool_name, &args)
                    .await
                    .map(|r| r.into_mcp_content(&orch));
                let duration_ms = started.elapsed().as_millis() as i64;
                let (ok, err_kind, err_detail) = match &res {
                    Ok(_) => (true, "", None),
                    Err(err) => {
                        let msg = err.to_string();
                        (false, classify_mcp_error_kind(&msg), Some(msg))
                    }
                };
                let orch_obs = Arc::clone(&orch);
                let tn = tool_name.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    record_mcp_tool_observability(
                        &orch_obs,
                        "master",
                        &tn,
                        None,
                        None,
                        ok,
                        err_kind,
                        duration_ms,
                        err_detail.as_deref(),
                    );
                })
                .await;
                Ok(res)
            } else {
                tokio::task::spawn_blocking(move || {
                    let res = master_tools::execute_tool_structured(
                        &orch,
                        &tool_name_for_exec,
                        &args,
                    )
                    .map(|r| r.into_mcp_content(&orch));
                    let duration_ms = started.elapsed().as_millis() as i64;
                    match &res {
                        Ok(_) => record_mcp_tool_observability(
                            &orch,
                            "master",
                            &tool_name_for_exec,
                            None,
                            None,
                            true,
                            "",
                            duration_ms,
                            None,
                        ),
                        Err(err) => {
                            let msg = err.to_string();
                            record_mcp_tool_observability(
                                &orch,
                                "master",
                                &tool_name_for_exec,
                                None,
                                None,
                                false,
                                classify_mcp_error_kind(&msg),
                                duration_ms,
                                Some(&msg),
                            );
                        }
                    }
                    res
                })
                .await
            };
            match exec_res {
                Ok(Ok(content_blocks)) => Ok(json!({
                    "content": content_blocks,
                    "isError": false
                })),
                Ok(Err(err)) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("错误: {}", err) }],
                    "isError": true
                })),
                Err(join_err) => {
                    let duration_ms = started.elapsed().as_millis() as i64;
                    let err_msg = join_err.to_string();
                    let orch_obs = Arc::clone(&state.orch);
                    let tn = tool_name.clone();
                    let err_for_obs = err_msg.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        record_mcp_tool_observability(
                            &orch_obs,
                            "master",
                            &tn,
                            None,
                            None,
                            false,
                            "internal",
                            duration_ms,
                            Some(&err_for_obs),
                        );
                    })
                    .await;
                    Ok(json!({
                        "content": [{ "type": "text", "text": format!("内部执行异常: {}", err_msg) }],
                        "isError": true
                    }))
                }
            }
        }
        other => {
            logging::warn_fields(
                "mcp",
                "unsupported_method",
                &[("plane", "master"), ("method", other)],
            );
            Err(format!("Unsupported method: {}", other))
        }
    };

    let body = match result_val {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": res
        }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": msg
            }
        }),
    };

    (StatusCode::OK, Json(body)).into_response()
}

async fn handle_team_mcp_post_bearer(
    State(state): State<McpAppState>,
    Path((team_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        logging::warn_fields(
            "mcp",
            "auth_rejected",
            &[
                ("plane", "team"),
                ("team_id", &team_id),
                ("task_id", &task_id),
                ("reason", "missing_bearer"),
            ],
        );
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    dispatch_team_mcp_post(state, token, team_id, task_id, req).await
}

/// Strictly isolated Worker-only MCP endpoint (`/mcp/team/{token}/{team_id}/{task_id}` or
/// header-authenticated `/mcp/team/{team_id}/{task_id}`).
/// Exposes ONLY the 3 team collaboration tools (`team_roster`, `team_read`, `team_post`)
/// and NEVER exposes control-plane tools (`dispatch_task`, `update_settings`, `delete_project`, etc.).
/// Token MUST match the HMAC-SHA256 derived token for `(team_signing_secret, team_id, task_id)`.
async fn handle_team_mcp_post(
    State(state): State<McpAppState>,
    Path((token, team_id, task_id)): Path<(String, String, String)>,
    Json(req): Json<Value>,
) -> Response {
    dispatch_team_mcp_post(state, &token, team_id, task_id, req).await
}

async fn dispatch_team_mcp_post(
    state: McpAppState,
    token: &str,
    team_id: String,
    task_id: String,
    req: Value,
) -> Response {
    if state.team_signing_secret.is_empty()
        || team_id.trim().is_empty()
        || task_id.trim().is_empty()
    {
        logging::warn_fields(
            "mcp",
            "auth_rejected",
            &[
                ("plane", "team"),
                ("team_id", &team_id),
                ("task_id", &task_id),
                ("reason", "invalid_context"),
            ],
        );
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let expected = derive_team_worker_token(&state.team_signing_secret, &team_id, &task_id);
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        logging::warn_fields(
            "mcp",
            "auth_rejected",
            &[
                ("plane", "team"),
                ("team_id", &team_id),
                ("task_id", &task_id),
                ("reason", "invalid_token"),
            ],
        );
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    if method == "notifications/initialized" || id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let req_id = id.unwrap_or(Value::Null);

    let result_val = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "agent-teams-board",
                "version": "0.1.0"
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": team_tools::team_worker_tool_definitions() })),
        "tools/call" => {
            let started = Instant::now();
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let orch = Arc::clone(&state.orch);
            let tid = team_id.clone();
            let worker_tid = task_id.clone();
            let tool_name_for_exec = tool_name.clone();
            let exec_res = tokio::task::spawn_blocking(move || {
                let res = team_tools::execute_team_worker_tool(
                    &orch,
                    &tid,
                    &worker_tid,
                    &tool_name_for_exec,
                    &args,
                );
                let duration_ms = started.elapsed().as_millis() as i64;
                match &res {
                    Ok(_) => record_mcp_tool_observability(
                        &orch,
                        "team",
                        &tool_name_for_exec,
                        Some(&worker_tid),
                        Some(&tid),
                        true,
                        "",
                        duration_ms,
                        None,
                    ),
                    Err(err) => {
                        let msg = err.to_string();
                        record_mcp_tool_observability(
                            &orch,
                            "team",
                            &tool_name_for_exec,
                            Some(&worker_tid),
                            Some(&tid),
                            false,
                            classify_mcp_error_kind(&msg),
                            duration_ms,
                            Some(&msg),
                        );
                    }
                }
                res
            })
            .await;
            match exec_res {
                Ok(Ok(text)) => Ok(json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": false
                })),
                Ok(Err(err)) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("错误: {}", err) }],
                    "isError": true
                })),
                Err(join_err) => {
                    let duration_ms = started.elapsed().as_millis() as i64;
                    let err_msg = join_err.to_string();
                    let orch_obs = Arc::clone(&state.orch);
                    let tn = tool_name.clone();
                    let tid = team_id.clone();
                    let wid = task_id.clone();
                    let err_for_obs = err_msg.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        record_mcp_tool_observability(
                            &orch_obs,
                            "team",
                            &tn,
                            Some(&wid),
                            Some(&tid),
                            false,
                            "internal",
                            duration_ms,
                            Some(&err_for_obs),
                        );
                    })
                    .await;
                    Ok(json!({
                        "content": [{ "type": "text", "text": format!("内部执行异常: {}", err_msg) }],
                        "isError": true
                    }))
                }
            }
        }
        other => {
            logging::warn_fields(
                "mcp",
                "unsupported_method",
                &[("plane", "team"), ("method", other)],
            );
            Err(format!("Unsupported method: {}", other))
        }
    };

    let body = match result_val {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": req_id, "result": res }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": msg }
        }),
    };

    (StatusCode::OK, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::host::HostBridge;
    use axum::http::HeaderValue;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    struct NoopHost;
    impl HostBridge for NoopHost {
        fn emit_event(&self, _event: &str, _payload: serde_json::Value) {}
        fn notify(&self, _title: &str, _body: &str) {}
    }

    #[test]
    fn test_sha256_and_hmac_sha256_standard_vectors() {
        // FIPS 180-4 SHA-256 test vectors
        assert_eq!(
            hex_encode(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_encode(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        // RFC 4231 Test Case 1: key = 0x0b * 20, data = "Hi There"
        let tc1_key = [0x0bu8; 20];
        assert_eq!(
            hex_encode(&hmac_sha256(&tc1_key, b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );

        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        assert_eq!(
            hex_encode(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn test_constant_time_eq_and_worker_token_binding() {
        assert!(constant_time_eq(b"abc123", b"abc123"));
        assert!(!constant_time_eq(b"abc123", b"abc124"));
        assert!(!constant_time_eq(b"abc", b"abcd"));

        let t1 = derive_team_worker_token("team-secret-1", "team-a", "task-1");
        let t2 = derive_team_worker_token("team-secret-1", "team-a", "task-2");
        let t3 = derive_team_worker_token("team-secret-1", "team-b", "task-1");
        let t4 = derive_team_worker_token("team-secret-2", "team-a", "task-1");
        assert_eq!(t1.len(), 64);
        assert_ne!(t1, t2);
        assert_ne!(t1, t3);
        assert_ne!(t1, t4);
        assert_ne!(t1, "team-secret-1");
    }

    #[test]
    fn test_loopback_host_and_origin_validation() {
        // Allowed Host values
        for h in [
            "127.0.0.1",
            "127.0.0.1:54321",
            "localhost",
            "LOCALHOST:8080",
            "[::1]",
            "[::1]:54321",
        ] {
            assert!(is_allowed_loopback_host(h), "expected allowed host: {}", h);
        }

        // Rejected Host values (DNS rebinding, non-loopback, smuggling)
        for h in [
            "",
            "evil.com",
            "evil.com:54321",
            "localhost.evil.com",
            "127.0.0.1.evil.com:80",
            "127.0.0.1@evil.com",
            "0.0.0.0:54321",
            "192.168.1.10:54321",
            "127.0.0.1:99999",
            "127.0.0.1:abc",
            "[::2]:54321",
        ] {
            assert!(!is_allowed_loopback_host(h), "expected rejected host: {}", h);
        }

        // Allowed Origin values
        for o in [
            "http://localhost",
            "http://localhost:5173",
            "https://localhost:8443",
            "http://127.0.0.1",
            "http://127.0.0.1:54321",
            "https://127.0.0.1:8443",
            "http://[::1]:5173",
            "tauri://localhost",
            "tauri://localhost:1420",
        ] {
            assert!(
                is_allowed_loopback_origin(o),
                "expected allowed origin: {}",
                o
            );
        }

        // Rejected Origin values (CSRF, null origin, prefix bypasses)
        for o in [
            "",
            "null",
            "https://evil.com",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "http://localhost@evil.com",
            "http://localhost:5173/extra",
            "tauri://evil.com",
            "file://localhost",
        ] {
            assert!(
                !is_allowed_loopback_origin(o),
                "expected rejected origin: {}",
                o
            );
        }

        // HeaderMap validation (missing Origin is allowed for CLI clients)
        let mut ok_headers = HeaderMap::new();
        ok_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:54321"));
        assert!(validate_loopback_request(&ok_headers, None).is_ok());

        let mut bad_origin = ok_headers.clone();
        bad_origin.insert(header::ORIGIN, HeaderValue::from_static("https://evil.com"));
        assert!(validate_loopback_request(&bad_origin, None).is_err());

        let mut bad_host = HeaderMap::new();
        bad_host.insert(header::HOST, HeaderValue::from_static("rebind.evil.com:54321"));
        assert!(validate_loopback_request(&bad_host, None).is_err());
    }

    async fn send_raw_http_post(
        port: u16,
        path: &str,
        host_header: &str,
        origin_header: Option<&str>,
        body: &str,
    ) -> u16 {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let origin_line = origin_header
            .map(|o| format!("Origin: {}\r\n", o))
            .unwrap_or_default();
        let req = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            path,
            host_header,
            origin_line,
            body.len(),
            body
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        let status_line = resp.lines().next().unwrap_or("");
        status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn test_mcp_http_plane_isolation_identity_binding_and_loopback_guard() {
        let tmp = std::env::temp_dir().join(format!("agent-teams-mcp-sec-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );

        let master_url = start_mcp_server(Arc::clone(&orch)).await.unwrap();
        orch.set_mcp_url(master_url.clone());

        let (prefix, master_secret) = master_url.rsplit_once("/mcp/").unwrap();
        let port: u16 = prefix.rsplit_once(':').unwrap().1.parse().unwrap();
        let team_secret = orch.get_team_mcp_secret();
        assert!(!team_secret.is_empty());
        assert_ne!(master_secret, team_secret);

        let worker_url = orch.team_mcp_url_for_task("team-alpha", "task-1").unwrap();
        assert!(!worker_url.contains(master_secret));
        let worker_token = derive_team_worker_token(&team_secret, "team-alpha", "task-1");
        assert!(worker_url.ends_with(&format!("/mcp/team/{}/team-alpha/task-1", worker_token)));

        let ping_body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let loopback_host = format!("127.0.0.1:{}", port);

        // 1. Legitimate master call succeeds
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/{}", master_secret),
                &loopback_host,
                None,
                ping_body
            )
            .await,
            200
        );

        // 2. Legitimate worker call succeeds
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/team/{}/team-alpha/task-1", worker_token),
                &loopback_host,
                None,
                ping_body
            )
            .await,
            200
        );

        // 3. Worker token CANNOT access master plane -> 401
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/{}", worker_token),
                &loopback_host,
                None,
                ping_body
            )
            .await,
            401
        );

        // 4. Master secret CANNOT be used directly as worker token -> 401
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/team/{}/team-alpha/task-1", master_secret),
                &loopback_host,
                None,
                ping_body
            )
            .await,
            401
        );

        // 5. Worker token CANNOT spoof another task_id or team_id -> 401
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/team/{}/team-alpha/task-2", worker_token),
                &loopback_host,
                None,
                ping_body
            )
            .await,
            401
        );
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/team/{}/team-beta/task-1", worker_token),
                &loopback_host,
                None,
                ping_body
            )
            .await,
            401
        );

        // 6. DNS rebinding (non-loopback Host) is rejected with 403 even with valid secret
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/{}", master_secret),
                &format!("evil.example.com:{}", port),
                None,
                ping_body
            )
            .await,
            403
        );

        // 7. Cross-origin CSRF (non-loopback Origin) is rejected with 403 even with valid secret
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/{}", master_secret),
                &loopback_host,
                Some("https://evil.example.com"),
                ping_body
            )
            .await,
            403
        );

        // 8. Allowed Origin (tauri://localhost) succeeds -> 200
        assert_eq!(
            send_raw_http_post(
                port,
                &format!("/mcp/{}", master_secret),
                &loopback_host,
                Some("tauri://localhost"),
                ping_body
            )
            .await,
            200
        );

        let _ = std::fs::remove_file(tmp);
    }

    async fn send_raw_http_post_with_auth(
        port: u16,
        path: &str,
        host_header: &str,
        auth_header: Option<&str>,
        body: &str,
    ) -> u16 {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let auth_line = auth_header
            .map(|a| format!("Authorization: {}\r\n", a))
            .unwrap_or_default();
        let req = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            path,
            host_header,
            auth_line,
            body.len(),
            body
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        let status_line = resp.lines().next().unwrap_or("");
        status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn test_bearer_header_auth_and_secure_mcp_config_file() {
        // 1. split_mcp_url_and_token covers both master & team URLs
        assert_eq!(
            split_mcp_url_and_token("http://127.0.0.1:9000/mcp/secret123"),
            Some(("http://127.0.0.1:9000/mcp".to_string(), "secret123".to_string()))
        );
        assert_eq!(
            split_mcp_url_and_token("http://127.0.0.1:9000/mcp/team/hmac999/t1/w1"),
            Some((
                "http://127.0.0.1:9000/mcp/team/t1/w1".to_string(),
                "hmac999".to_string()
            ))
        );
        assert_eq!(split_mcp_url_and_token("http://127.0.0.1:9000/mcp"), None);

        // 2. write_secure_mcp_config_file writes 0600 temp file and removes it on Drop
        let saved_path = {
            let guard = write_secure_mcp_config_file(
                "agent-teams-board",
                "http://127.0.0.1:9000/mcp/team/tok/t1/w1",
            )
            .unwrap();
            let p = guard.path().to_path_buf();
            assert!(p.exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
            p
        };
        assert!(!saved_path.exists());

        // 3. HTTP Bearer header auth on /mcp and /mcp/team/{team_id}/{task_id}
        let tmp = std::env::temp_dir().join(format!("agent-teams-mcp-bearer-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let master_url = start_mcp_server(Arc::clone(&orch)).await.unwrap();
        orch.set_mcp_url(master_url.clone());

        let (clean_master, master_secret) = split_mcp_url_and_token(&master_url).unwrap();
        let port: u16 = clean_master
            .strip_prefix("http://127.0.0.1:")
            .unwrap()
            .strip_suffix("/mcp")
            .unwrap()
            .parse()
            .unwrap();
        let worker_url = orch.team_mcp_url_for_task("team-b", "task-b").unwrap();
        let (_clean_worker, worker_token) = split_mcp_url_and_token(&worker_url).unwrap();

        let ping_body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let host = format!("127.0.0.1:{}", port);

        // Valid Bearer master
        assert_eq!(
            send_raw_http_post_with_auth(port, "/mcp", &host, Some(&format!("Bearer {}", master_secret)), ping_body).await,
            200
        );
        // Missing Bearer -> 401
        assert_eq!(
            send_raw_http_post_with_auth(port, "/mcp", &host, None, ping_body).await,
            401
        );
        // Worker token against master plane -> 401
        assert_eq!(
            send_raw_http_post_with_auth(port, "/mcp", &host, Some(&format!("Bearer {}", worker_token)), ping_body).await,
            401
        );
        // Valid Bearer worker
        assert_eq!(
            send_raw_http_post_with_auth(
                port,
                "/mcp/team/team-b/task-b",
                &host,
                Some(&format!("Bearer {}", worker_token)),
                ping_body
            )
            .await,
            200
        );
        // Spoofed task_id with worker Bearer -> 401
        assert_eq!(
            send_raw_http_post_with_auth(
                port,
                "/mcp/team/team-b/task-other",
                &host,
                Some(&format!("Bearer {}", worker_token)),
                ping_body
            )
            .await,
            401
        );

        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_persistent_mcp_secret_and_preferred_port_with_busy_fallback() {
        use crate::db::Database;
        use uuid::Uuid;

        let tmp = std::env::temp_dir().join(format!("baton-mcp-persist-{}.db", Uuid::new_v4()));
        let db = Database::open(tmp.clone()).unwrap();

        // Persistent secret stays identical across calls
        let s1 = load_or_create_persistent_secret(&db, MCP_MASTER_SECRET_KEY);
        let s2 = load_or_create_persistent_secret(&db, MCP_MASTER_SECRET_KEY);
        assert_eq!(s1, s2);
        assert!(s1.len() >= 32);

        // Preferred port is persisted and reused once freed.
        // Pick a free port outside the OS sequential ephemeral cursor so parallel tests
        // cannot race to grab it between drop and rebind.
        let mut chosen_port = None;
        for candidate in 39_100u16..39_900u16 {
            if let Ok(probe) = tokio::net::TcpListener::bind(("127.0.0.1", candidate)).await {
                chosen_port = Some(probe.local_addr().unwrap().port());
                drop(probe);
                break;
            }
        }
        let port1 = chosen_port.expect("find free test port in 39100..39900");
        db.set_setting(MCP_PREFERRED_PORT_KEY, &port1.to_string())
            .unwrap();

        let l2 = bind_preferred_loopback_listener(&db).await.unwrap();
        assert_eq!(l2.local_addr().unwrap().port(), port1);

        // While port1 is held busy, fallback picks a new free port and updates saved preference
        let l3 = bind_preferred_loopback_listener(&db).await.unwrap();
        let port3 = l3.local_addr().unwrap().port();
        assert_ne!(port3, port1);
        assert_eq!(
            db.get_setting(MCP_PREFERRED_PORT_KEY).unwrap().as_deref(),
            Some(port3.to_string().as_str())
        );

        drop(l2);
        drop(l3);
        let _ = std::fs::remove_file(tmp);
    }

    #[tokio::test]
    async fn test_mcp_tool_calls_record_latency_and_error_telemetry() {
        let tmp = std::env::temp_dir().join(format!("baton-mcp-telemetry-{}.db", Uuid::new_v4()));
        let db = Arc::new(Database::open(tmp.clone()).unwrap());
        let orch = Orchestrator::new(
            Arc::clone(&db),
            Arc::new(NoopHost),
            tokio::runtime::Handle::current(),
        );
        let url = start_mcp_server(Arc::clone(&orch)).await.unwrap();
        let (clean_url, secret) = split_mcp_url_and_token(&url).unwrap();
        let port: u16 = clean_url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|s| s.strip_suffix("/mcp"))
            .and_then(|p| p.parse().ok())
            .unwrap();
        let host = format!("127.0.0.1:{}", port);
        let auth = format!("Bearer {}", secret);

        // 1. Valid tool call: list_projects
        let ok_call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "list_projects", "arguments": {} }
        })
        .to_string();
        assert_eq!(
            send_raw_http_post_with_auth(port, "/mcp", &host, Some(&auth), &ok_call).await,
            200
        );

        // 2. Parameter validation error: get_task_detail with empty task_id
        let bad_param_call = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "get_task_detail", "arguments": { "task_id": "" } }
        })
        .to_string();
        assert_eq!(
            send_raw_http_post_with_auth(port, "/mcp", &host, Some(&auth), &bad_param_call).await,
            200
        );

        // 3. Control-plane rejection: update_settings with protected mode field
        let cp_call = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "update_settings", "arguments": { "default_worker_mode": "turbo" } }
        })
        .to_string();
        assert_eq!(
            send_raw_http_post_with_auth(port, "/mcp", &host, Some(&auth), &cp_call).await,
            200
        );

        let summary = orch.get_telemetry_summary(None).unwrap();
        assert_eq!(summary.mcp_tools.total_calls, 3);
        assert_eq!(summary.mcp_tools.success_calls, 1);
        assert_eq!(summary.mcp_tools.error_calls, 2);
        assert_eq!(summary.mcp_tools.validation_error_calls, 2);
        assert!((summary.mcp_tools.failure_rate - (2.0 / 3.0)).abs() < 1e-6);
        assert_eq!(summary.mcp_tools.by_tool.len(), 3);

        let _ = std::fs::remove_file(tmp);
    }
}

