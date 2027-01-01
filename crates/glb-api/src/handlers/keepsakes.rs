//! Albums and notes of a chat.

use super::non_blank;
use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Path, State};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::Local;
use glb_model::Keepsakes;
use glb_store::KeepsakeFile;
use serde::{Deserialize, Serialize};

pub(crate) async fn get(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
) -> Result<Json<Keepsakes>, ApiError> {
    let kept = state
        .with_store(move |store| {
            let there = store.get_chat(&chat_id)?.is_some();
            there.then(|| store.keepsakes(&chat_id)).transpose()
        })
        .await?;
    kept.map(Json).ok_or_else(ApiError::chat_not_found)
}

/// One file of an album: an album can be too big for one request.
#[derive(Deserialize)]
pub(crate) struct AlbumFile {
    /// The album, which is made if the chat has none of this name.
    name: String,
    filename: String,
    data_base64: String,
}

#[derive(Serialize)]
pub(crate) struct AlbumFileAdded {
    album_id: String,
    /// The album did not have the file yet.
    added: bool,
    /// How many items the album has now.
    items: usize,
}

pub(crate) async fn add_to_album(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(req): Json<AlbumFile>,
) -> Result<Json<AlbumFileAdded>, ApiError> {
    let name = non_blank(Some(req.name)).ok_or_else(|| ApiError::bad_request("請輸入相簿名稱"))?;
    let bytes = BASE64
        .decode(req.data_base64.trim())
        .map_err(|e| ApiError::bad_request(format!("檔案 Base64 解碼失敗: {e}")))?;
    let file = KeepsakeFile {
        filename: req.filename,
        bytes,
    };
    let now = Local::now().fixed_offset();
    let added = state
        .with_store(move |store| {
            if store.get_chat(&chat_id)?.is_none() {
                return Ok(None);
            }
            store.add_to_album(&chat_id, &name, file, now).map(Some)
        })
        .await
        .map_err(ApiError::into_bad_request)?;
    let (album, added) = added.ok_or_else(ApiError::chat_not_found)?;
    Ok(Json(AlbumFileAdded {
        album_id: album.id,
        added,
        items: album.items.len(),
    }))
}
