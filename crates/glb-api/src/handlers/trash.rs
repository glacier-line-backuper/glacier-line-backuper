//! Deleting chats and messages, and the trash they wait in.

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Path, State};
use glb_store::{TrashListing, TrashedChat};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub(crate) struct Affected {
    chats: usize,
    messages: usize,
}

/// List the trash, first removing what has been in it longer than the retention time.
pub(crate) async fn list(State(state): State<AppState>) -> Result<Json<TrashListing>, ApiError> {
    let listing = state
        .with_store(|store| {
            store.purge_expired_trash()?;
            store.list_trash()
        })
        .await?;
    Ok(Json(listing))
}

#[derive(Deserialize, Default)]
pub(crate) struct DeleteChatRequest {
    /// Also stop the automatic backup from collecting this chat again.
    #[serde(default)]
    stop_backup: bool,
}

pub(crate) async fn delete_chat(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    body: Option<Json<DeleteChatRequest>>,
) -> Result<Json<TrashedChat>, ApiError> {
    let stop_backup = body.is_some_and(|Json(req)| req.stop_backup);
    let trashed = state
        .with_store(move |store| store.delete_chat(&chat_id))
        .await
        .map_err(ApiError::into_bad_request)?;
    if stop_backup {
        let collector = state.collector();
        let mut cfg = collector.status().config;
        let title = trashed.title.clone();
        if cfg.select_all_chats {
            if !cfg.excluded_chat_titles.contains(&title) {
                cfg.excluded_chat_titles.push(title);
            }
        } else {
            cfg.selected_chat_titles.retain(|t| *t != title);
        }
        collector.update_config(cfg)?;
    }
    Ok(Json(trashed))
}

#[derive(Deserialize)]
pub(crate) struct MessageIds {
    ids: Vec<String>,
}

pub(crate) async fn delete_messages(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(req): Json<MessageIds>,
) -> Result<Json<Affected>, ApiError> {
    let messages = state
        .with_store(move |store| store.delete_messages(&chat_id, &req.ids))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(Affected { chats: 0, messages }))
}

pub(crate) async fn restore_messages(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(req): Json<MessageIds>,
) -> Result<Json<Affected>, ApiError> {
    let messages = state
        .with_store(move |store| store.restore_messages(&chat_id, &req.ids))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(Affected { chats: 0, messages }))
}

pub(crate) async fn purge_messages(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(req): Json<MessageIds>,
) -> Result<Json<Affected>, ApiError> {
    let messages = state
        .with_store(move |store| store.purge_messages(&chat_id, &req.ids))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(Affected { chats: 0, messages }))
}

#[derive(Serialize)]
pub(crate) struct RestoredChat {
    chat_id: String,
}

pub(crate) async fn restore_chat(
    State(state): State<AppState>,
    Path(trash_id): Path<String>,
) -> Result<Json<RestoredChat>, ApiError> {
    let chat_id = state
        .with_store(move |store| store.restore_chat(&trash_id))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(RestoredChat { chat_id }))
}

pub(crate) async fn purge_chat(
    State(state): State<AppState>,
    Path(trash_id): Path<String>,
) -> Result<Json<Affected>, ApiError> {
    state
        .with_store(move |store| store.purge_chat(&trash_id))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(Affected {
        chats: 1,
        messages: 0,
    }))
}

pub(crate) async fn empty(State(state): State<AppState>) -> Result<Json<Affected>, ApiError> {
    let (chats, messages) = state.with_store(|store| store.empty_trash()).await?;
    Ok(Json(Affected { chats, messages }))
}
