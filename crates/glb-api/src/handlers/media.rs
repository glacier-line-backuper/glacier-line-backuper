//! Media files attached to messages.

use super::{SaveToDownloadsResponse, attachment_disposition, non_blank};
use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use glb_model::{MediaItem, MessageRecord, guess_mime_from_filename};
use glb_store::MediaUpload;
use serde::Deserialize;
use std::path::PathBuf;
use tower_http::services::ServeFile;

#[derive(Deserialize)]
pub(crate) struct ListQuery {
    chat_id: Option<String>,
    limit: Option<usize>,
}

pub(crate) async fn list(
    State(state): State<AppState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<MediaItem>>, ApiError> {
    let chat_id = non_blank(q.chat_id);
    let limit = q.limit.unwrap_or(200);
    let items = state
        .with_store(move |store| store.list_media(chat_id.as_deref(), limit))
        .await?;
    Ok(Json(items))
}

#[derive(Deserialize)]
pub(crate) struct AttachRequest {
    target_id: Option<String>,
    target_seq: Option<u64>,
    filename: String,
    mime: Option<String>,
    data_base64: String,
}

pub(crate) async fn attach(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(req): Json<AttachRequest>,
) -> Result<Json<MessageRecord>, ApiError> {
    let bytes = BASE64
        .decode(req.data_base64.trim())
        .map_err(|e| ApiError::bad_request(format!("媒體 Base64 解碼失敗: {e}")))?;
    let upload = MediaUpload {
        target_id: non_blank(req.target_id),
        target_seq: req.target_seq,
        filename: req.filename,
        mime: req.mime,
        bytes,
    };
    let updated = state
        .with_store(move |store| store.attach_media_file(&chat_id, upload))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(updated))
}

fn resolve(state: &AppState, chat_id: &str, media_path: &str) -> Result<PathBuf, ApiError> {
    let path = media_path.trim_start_matches('/');
    let path = path.strip_prefix("media/").unwrap_or(path);
    state
        .store
        .resolve_media_file(chat_id, &format!("media/{path}"))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "找不到媒體檔案"))
}

/// Serve a media file. Range requests are supported, which video players rely on.
pub(crate) async fn serve(
    State(state): State<AppState>,
    Path((chat_id, media_path)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let path = resolve(&state, &chat_id, &media_path)?;
    let mut resp = ServeFile::new(&path)
        .try_call(req)
        .await
        .map_err(anyhow::Error::from)?
        .into_response();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mime = guess_mime_from_filename(&name);

    let headers = resp.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if !is_safe_inline(mime) {
        headers.insert(header::CONTENT_DISPOSITION, attachment_disposition(&name));
    }
    Ok(resp)
}

/// Attachments come from other people. A document that can contain scripts would run them with
/// access to this API, so only passive formats are shown in the browser.
fn is_safe_inline(mime: &str) -> bool {
    let kind = mime.split('/').next().unwrap_or_default();
    mime == "application/pdf"
        || (matches!(kind, "image" | "video" | "audio") && mime != "image/svg+xml")
}

#[derive(Deserialize)]
pub(crate) struct SaveRequest {
    media_path: String,
    filename: Option<String>,
}

pub(crate) async fn save(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(req): Json<SaveRequest>,
) -> Result<Json<SaveToDownloadsResponse>, ApiError> {
    let path = resolve(&state, &chat_id, &req.media_path)?;
    let filename = non_blank(req.filename).unwrap_or_else(|| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    });
    let saved = state
        .with_host(move |host| host.save_to_downloads(&filename, &mut std::fs::File::open(&path)?))
        .await?;
    Ok(Json(saved.into()))
}
