//! Embedded Streamable HTTP MCP Server with physical security plane isolation:
//! - Orchestration Plane (`/mcp/{token}`) -> `master_tools`
//! - Collaboration Plane (`/mcp/team/{token}/{team_id}/{task_id}`) -> `team_tools`

pub mod master_tools;
pub mod result;
pub mod team_tools;

use crate::orchestrator::Orchestrator;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::net::TcpListener;
use uuid::Uuid;

#[derive(Clone)]
struct McpAppState {
    orch: Arc<Orchestrator>,
    secret: String,
}

pub async fn start_mcp_server(orch: Arc<Orchestrator>) -> anyhow::Result<String> {
    let secret = Uuid::new_v4().to_string();
    let state = McpAppState {
        orch,
        secret: secret.clone(),
    };

    let app = Router::new()
        .route("/mcp/{token}", post(handle_mcp_post))
        .route(
            "/mcp/team/{token}/{team_id}/{task_id}",
            post(handle_team_mcp_post),
        )
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let url = format!("http://127.0.0.1:{}/mcp/{}", port, secret);

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(url)
}

async fn handle_mcp_post(
    State(state): State<McpAppState>,
    Path(token): Path<String>,
    Json(req): Json<Value>,
) -> Response {
    if token != state.secret {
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
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let orch = Arc::clone(&state.orch);
            let exec_res = tokio::task::spawn_blocking(move || {
                master_tools::execute_tool(&orch, &tool_name, &args)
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
                Err(join_err) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("内部执行异常: {}", join_err) }],
                    "isError": true
                })),
            }
        }
        other => Err(format!("Unsupported method: {}", other)),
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

/// Strictly isolated Worker-only MCP endpoint (`/mcp/team/{token}/{team_id}/{task_id}`).
/// Exposes ONLY the 3 team collaboration tools (`team_roster`, `team_read`, `team_post`)
/// and NEVER exposes control-plane tools (`dispatch_task`, `update_settings`, `delete_project`, etc.).
async fn handle_team_mcp_post(
    State(state): State<McpAppState>,
    Path((token, team_id, task_id)): Path<(String, String, String)>,
    Json(req): Json<Value>,
) -> Response {
    if token != state.secret {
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
            let exec_res = tokio::task::spawn_blocking(move || {
                team_tools::execute_team_worker_tool(&orch, &tid, &worker_tid, &tool_name, &args)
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
                Err(join_err) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("内部执行异常: {}", join_err) }],
                    "isError": true
                })),
            }
        }
        other => Err(format!("Unsupported method: {}", other)),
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

