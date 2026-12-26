//! Multi-account listing, creation, switching, and removal.

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Path, State};
use glb_model::AccountProfile;
use serde::Deserialize;

pub(crate) async fn list(State(state): State<AppState>) -> Json<Vec<AccountProfile>> {
    Json(state.accounts.list_profiles())
}

#[derive(Deserialize)]
pub(crate) struct CreateAccountRequest {
    #[serde(default)]
    label: String,
}

pub(crate) async fn create(
    State(state): State<AppState>,
    Json(req): Json<CreateAccountRequest>,
) -> Result<Json<Vec<AccountProfile>>, ApiError> {
    let profiles = state
        .accounts
        .create_and_switch(&req.label)
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(profiles))
}

#[derive(Deserialize)]
pub(crate) struct SwitchAccountRequest {
    account_id: String,
}

pub(crate) async fn switch(
    State(state): State<AppState>,
    Json(req): Json<SwitchAccountRequest>,
) -> Result<Json<Vec<AccountProfile>>, ApiError> {
    let profiles = state
        .accounts
        .switch_to(&req.account_id)
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(profiles))
}

pub(crate) async fn remove(
    State(state): State<AppState>,
    Path(account_id): Path<String>,
) -> Result<Json<Vec<AccountProfile>>, ApiError> {
    let profiles = state
        .accounts
        .remove_account(&account_id)
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(profiles))
}
