//! Media files attached to messages, shared sticker pool, and sender avatars.

use super::{SaveToDownloadsResponse, attachment_disposition, non_blank};
use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use glb_model::{MediaItem, MessageRecord, guess_mime_from_filename, sniff_mime_from_bytes};
use glb_store::MediaUpload;
use serde::Deserialize;
use std::io::{Cursor, Read};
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
    let limit = q.limit.unwrap_or(2000);
    let items = state
        .with_store(move |store| store.list_media(chat_id.as_deref(), limit))
        .await?;
    Ok(Json(items))
}

/// Serve a sender's saved profile avatar (`GET /api/avatars/{sender_id}`).
pub(crate) async fn avatar(
    State(state): State<AppState>,
    Path(sender_id): Path<String>,
) -> Result<Response, ApiError> {
    let Some((mime, bytes)) = state
        .with_store(move |store| store.read_avatar(&sender_id))
        .await?
    else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "找不到大頭照"));
    };
    let mut resp = Body::from(bytes).into_response();
    let headers = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(&mime) {
        headers.insert(header::CONTENT_TYPE, ct);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=600"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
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

fn normalize_rel_media_path(media_path: &str) -> String {
    let path = media_path.trim_start_matches('/');
    let folders = ["stickers/", "media/", "screens/"];
    if folders.iter().any(|folder| path.starts_with(folder)) {
        path.to_string()
    } else {
        format!("media/{path}")
    }
}

fn resolve(
    state: &AppState,
    chat_id: &str,
    media_path: &str,
) -> Result<(String, PathBuf), ApiError> {
    let rel = normalize_rel_media_path(media_path);
    let path = state
        .store()
        .resolve_media_file(chat_id, &rel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "找不到媒體檔案"))?;
    Ok((rel, path))
}

/// Serve a media file (supporting both plaintext streaming and decrypted AES-256-GCM vault serving
/// with HTTP Range requests for video/audio playback).
pub(crate) async fn serve(
    State(state): State<AppState>,
    Path((chat_id, media_path)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let store = state.store();
    if store.is_locked() {
        return Err(ApiError::new(
            StatusCode::LOCKED,
            "備份資料庫已加密鎖定，請先輸入密碼解鎖",
        ));
    }

    let (rel, path) = resolve(&state, &chat_id, &media_path)?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();

    if store.encryption_status().encrypted {
        let range_hdr = req
            .headers()
            .get(header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = state
            .with_store(move |s| s.read_media_bytes(&chat_id, &rel))
            .await?
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "找不到媒體檔案"))?;
        let mime = sniff_mime_from_bytes(&bytes).unwrap_or_else(|| guess_mime_from_filename(&name));
        return Ok(build_in_memory_media_response(
            bytes,
            mime,
            &name,
            range_hdr.as_deref(),
        ));
    }

    let mut head = [0u8; 32];
    let head_len = std::fs::File::open(&path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let mime =
        sniff_mime_from_bytes(&head[..head_len]).unwrap_or_else(|| guess_mime_from_filename(&name));

    let mut resp = ServeFile::new(&path)
        .try_call(req)
        .await
        .map_err(anyhow::Error::from)?
        .into_response();

    apply_media_security_headers(resp.headers_mut(), mime, &name);
    Ok(resp)
}

fn build_in_memory_media_response(
    bytes: Vec<u8>,
    mime: &'static str,
    name: &str,
    range_hdr: Option<&str>,
) -> Response {
    let total = bytes.len();
    if let Some(range) = range_hdr.and_then(|h| parse_byte_range(h, total)) {
        let (start, end) = range;
        let slice = bytes[start..=end].to_vec();
        let len = slice.len();
        let mut resp = (StatusCode::PARTIAL_CONTENT, Body::from(slice)).into_response();
        let headers = resp.headers_mut();
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
            headers.insert(header::CONTENT_RANGE, cr);
        }
        headers.insert(header::CONTENT_LENGTH, len.into());
        apply_media_security_headers(headers, mime, name);
        return resp;
    }

    let mut resp = Body::from(bytes).into_response();
    let headers = resp.headers_mut();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CONTENT_LENGTH, total.into());
    apply_media_security_headers(headers, mime, name);
    resp
}

fn parse_byte_range(hdr: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let spec = hdr.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    if start_s.is_empty() {
        let suffix: usize = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: usize = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        end_s.parse::<usize>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

fn apply_media_security_headers(
    headers: &mut axum::http::HeaderMap,
    mime: &'static str,
    name: &str,
) {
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
        headers.insert(header::CONTENT_DISPOSITION, attachment_disposition(name));
    }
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
    let (rel, path) = resolve(&state, &chat_id, &req.media_path)?;
    let filename = non_blank(req.filename).unwrap_or_else(|| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    });
    let bytes = state
        .with_store(move |store| store.read_media_bytes(&chat_id, &rel))
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "找不到媒體檔案"))?;
    let saved = state
        .with_host(move |host| host.save_to_downloads(&filename, &mut Cursor::new(bytes)))
        .await?;
    Ok(Json(saved.into()))
}
