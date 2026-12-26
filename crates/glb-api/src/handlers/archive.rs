//! Cold storage: monthly archives in a folder of the user's choice.

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Path, State};
use glb_store::{ArchiveEntry, ArchiveImport, ArchiveOverview};
use serde::{Deserialize, Serialize};

pub(crate) async fn overview(
    State(state): State<AppState>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    Ok(Json(
        state.with_store(|store| store.archive_overview()).await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct Settings {
    target_dir: Option<String>,
    #[serde(default)]
    auto: bool,
}

pub(crate) async fn save_settings(
    State(state): State<AppState>,
    Json(req): Json<Settings>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    let overview = state
        .with_store(move |store| {
            store.set_archive_settings(req.target_dir, req.auto)?;
            // Turning it on archives what is due now, not at the next round of housekeeping.
            store.archive_due_months()?;
            store.archive_overview()
        })
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(overview))
}

pub(crate) async fn archive_month(
    State(state): State<AppState>,
    Path(month): Path<String>,
) -> Result<Json<ArchiveEntry>, ApiError> {
    let entry = state
        .with_store(move |store| store.archive_month(&month))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(entry))
}

#[derive(Serialize)]
pub(crate) struct Removed {
    messages: usize,
}

pub(crate) async fn remove_local(
    State(state): State<AppState>,
    Path(month): Path<String>,
) -> Result<Json<Removed>, ApiError> {
    let messages = state
        .with_store(move |store| store.remove_archived_month(&month))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(Removed { messages }))
}

#[derive(Deserialize)]
pub(crate) struct ImportRequest {
    file: String,
    /// For an encrypted archive made under another password than the backup has now.
    #[serde(default)]
    password: Option<String>,
}

pub(crate) async fn import(
    State(state): State<AppState>,
    Json(req): Json<ImportRequest>,
) -> Result<Json<ArchiveImport>, ApiError> {
    let result = state
        .with_store(move |store| store.import_archive(&req.file, req.password.as_deref()))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(result))
}
