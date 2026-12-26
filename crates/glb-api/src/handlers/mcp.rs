//! Local Model Context Protocol (MCP) status, opt-in toggle, and Streamable HTTP JSON-RPC endpoint.

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize)]
pub(crate) struct McpStatusResponse {
    enabled: bool,
    executable_path: String,
    backup_dir: String,
    vault_encrypted: bool,
}

fn build_status(state: &AppState) -> McpStatusResponse {
    let store = state.store();
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "glb-desktop".to_string());
    McpStatusResponse {
        enabled: state.accounts.mcp_enabled(),
        executable_path: exe,
        backup_dir: store.backup_dir().display().to_string(),
        vault_encrypted: store.encryption_status().encrypted,
    }
}

pub(crate) async fn status(State(state): State<AppState>) -> Json<McpStatusResponse> {
    Json(build_status(&state))
}

#[derive(Deserialize)]
pub(crate) struct SetMcpConfigRequest {
    enabled: bool,
}

pub(crate) async fn set_config(
    State(state): State<AppState>,
    Json(req): Json<SetMcpConfigRequest>,
) -> Json<McpStatusResponse> {
    state.accounts.set_mcp_enabled(req.enabled);
    Json(build_status(&state))
}

pub(crate) async fn jsonrpc(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Result<Response, ApiError> {
    if !state.accounts.mcp_enabled() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "請先於 Glacier Line Backuper「設定」頁面開啟「本機 MCP Server」存取開關",
        ));
    }
    let resp = state
        .with_store(move |store| Ok(glb_mcp::handle_jsonrpc(store, payload)))
        .await?;
    Ok(match resp {
        Some(msg) => Json(msg).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    })
}
