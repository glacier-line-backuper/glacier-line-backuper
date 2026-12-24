//! Shared HTTP API (`glb-api`) powered by `axum`.
//!
//! Per `glacier-line-backuper.md` §8:
//! Both Desktop (Tauri WebView) and Server (Docker browser UI) talk exclusively to this HTTP API
//! so 100% of frontend and backend business logic is shared.

use anyhow::Result;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use glb_collector_bot::{
    BotConfig, WebhookIngestSummary, ingest_webhook_payload, verify_line_signature,
};
use glb_collector_chrome::CollectorManager;
use glb_collector_txt::{ParseOptions, parse_line_txt};
use glb_model::{
    BackupGap, Capabilities, ChatInfo, ChatLinkItem, ChatSummary, CollectorConfig, CollectorPhase,
    CollectorStatus, Edition, ImportResult, IntegrityReport, MediaItem, MessageRecord,
    RemoteChatEntry, SearchHit, SystemStatus,
};
use glb_store::{
    BackupStore, available_disk_bytes, guess_mime_from_filename, is_cloud_synced_path,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;
use tracing::info;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateCheckResult {
    pub supported: bool,
    pub configured: bool,
    pub update_available: bool,
    pub latest_version: Option<String>,
    pub release_notes: Option<String>,
}

/// Platform-specific host controls (implemented by `apps/desktop` via Tauri plugins;
/// `None` in headless `glb-server` mode so the frontend stays 100% HTTP-only).
pub trait HostControls: Send + Sync {
    fn get_autostart(&self) -> Result<bool>;
    fn set_autostart(&self, enabled: bool) -> Result<()>;
    fn save_to_downloads(&self, filename: &str, bytes: &[u8]) -> Result<PathBuf>;
    fn pick_folder(&self) -> Result<Option<PathBuf>> {
        Ok(None)
    }
    fn check_app_update(&self) -> Result<AppUpdateCheckResult> {
        Ok(AppUpdateCheckResult {
            supported: false,
            configured: false,
            update_available: false,
            latest_version: None,
            release_notes: None,
        })
    }
    fn set_persisted_backup_dir(&self, _path: &std::path::Path) -> Result<()> {
        Ok(())
    }
    fn recent_logs(&self) -> Vec<String> {
        Vec::new()
    }
}

pub struct ApiConfig {
    pub store: Arc<BackupStore>,
    pub collector: Arc<CollectorManager>,
    pub host: Option<Arc<dyn HostControls>>,
    pub session_token: Option<String>,
    /// Optional password for Server Edition web UI login (`GLB_AUTH_PASSWORD`).
    pub auth_password: Option<String>,
    pub loopback_host_guard: bool,
    pub static_web_dir: Option<PathBuf>,
}

#[derive(Clone)]
struct AppState {
    store: Arc<BackupStore>,
    collector: Arc<CollectorManager>,
    host: Option<Arc<dyn HostControls>>,
    session_token: Option<String>,
    auth_password_hash: Option<[u8; 32]>,
    loopback_host_guard: bool,
}

#[derive(Debug, Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    pub before_seq: Option<u64>,
    pub around_seq: Option<u64>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: String,
    pub chat_id: Option<String>,
    pub msg_type: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct RemoteChatsQuery {
    pub refresh: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ExportHtmlQuery {
    pub self_sender: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChatLinksQuery {
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SaveZipRequest {
    pub self_sender: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MediaListQuery {
    pub chat_id: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct AttachMediaRequest {
    pub target_seq: Option<u64>,
    pub filename: String,
    pub mime: Option<String>,
    pub data_base64: String,
}

#[derive(Debug, Deserialize)]
pub struct ImportTxtRequest {
    pub content: String,
    pub filename: Option<String>,
    pub chat_title: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RebuildResponse {
    pub chat_count: usize,
    pub message_count: usize,
}

#[derive(Debug, Serialize)]
pub struct HtmlExportJson {
    pub filename: String,
    pub html: String,
}

#[derive(Debug, Serialize)]
pub struct AutostartStatus {
    pub supported: bool,
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct SetAutostartRequest {
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct AuthLoginRequest {
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct AuthRequiredResponse {
    pub required: bool,
}

#[derive(Debug, Serialize)]
pub struct AuthLoginResponse {
    pub token: String,
}

#[derive(Debug, Serialize)]
pub struct RulePackMeta {
    pub rule_version: u32,
    pub min_app_version: String,
    pub target_extension_version: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRulesRequest {
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SaveMediaToDownloadsRequest {
    pub media_path: String,
    pub filename: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SaveTextToDownloadsRequest {
    pub filename: String,
    pub content: String,
}

#[derive(Debug, Serialize)]
pub struct SaveToDownloadsResponse {
    pub supported: bool,
    pub saved_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PickFolderResponse {
    pub supported: bool,
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SetBackupDirRequest {
    pub backup_dir: String,
}

#[derive(Debug, Deserialize)]
pub struct PauseCollectorRequest {
    /// `"1h"` | `"tomorrow"` | `"indefinite"` | `"resume"`
    pub mode: String,
}

#[derive(Debug, Serialize)]
pub struct DiagnosticBundle {
    pub app_version: &'static str,
    pub edition: Edition,
    pub os: &'static str,
    pub arch: &'static str,
    pub chat_count: usize,
    pub message_count: usize,
    pub is_cloud_synced: bool,
    pub line_pc_installed: bool,
    pub collector_phase: CollectorPhase,
    pub rule_pack: RulePackMeta,
    pub gaps: Vec<BackupGap>,
    pub recent_logs: Vec<String>,
    pub exported_at: String,
}

pub fn build_router(cfg: ApiConfig) -> Router {
    let auth_password_hash = cfg
        .auth_password
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| -> [u8; 32] { Sha256::digest(p.as_bytes()).into() });

    // If Server password auth is enabled without an explicit session_token, derive a deterministic
    // bearer token from the password hash so browser sessions survive container restarts.
    let session_token = cfg.session_token.or_else(|| {
        auth_password_hash.map(|h| {
            let mut hasher = Sha256::new();
            hasher.update(b"glb-session-v1:");
            hasher.update(h);
            hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
        })
    });

    let state = AppState {
        store: cfg.store,
        collector: cfg.collector,
        host: cfg.host,
        session_token,
        auth_password_hash,
        loopback_host_guard: cfg.loopback_host_guard,
    };

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            let Ok(s) = origin.to_str() else {
                return false;
            };
            s == "tauri://localhost"
                || s == "http://tauri.localhost"
                || s == "https://tauri.localhost"
                || s.starts_with("http://127.0.0.1:")
                || s.starts_with("http://localhost:")
        }))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::HeaderName::from_static("x-glb-token"),
        ]);

    let public_auth_routes = Router::new()
        .route("/auth/required", get(get_auth_required))
        .route("/auth/login", post(post_auth_login))
        .route("/webhook/line", post(post_line_webhook))
        .with_state(state.clone());

    let api_routes = Router::new()
        .route("/capabilities", get(get_capabilities))
        .route("/status", get(get_status))
        .route("/chats", get(list_chats))
        .route("/chats/{chat_id}", get(get_chat))
        .route("/chats/{chat_id}/messages", get(get_chat_messages))
        .route("/chats/{chat_id}/links", get(get_chat_links))
        .route("/chats/{chat_id}/export/html", get(export_chat_html))
        .route("/chats/{chat_id}/export/zip", get(export_chat_zip))
        .route(
            "/chats/{chat_id}/export/zip/save",
            post(save_chat_zip_to_downloads),
        )
        .route("/chats/{chat_id}/media", post(attach_chat_media))
        .route("/chats/{chat_id}/media/save", post(save_chat_media_to_downloads))
        .route("/chats/{chat_id}/media/{*media_path}", get(serve_chat_media))
        .route("/media", get(list_all_media))
        .route("/import/txt", post(import_txt))
        .route("/search", get(search_messages))
        .route("/index/rebuild", post(rebuild_index))
        .route("/integrity/verify", post(verify_integrity))
        .route("/diagnostics", get(get_diagnostics))
        .route("/system/save-text", post(save_text_to_downloads))
        .route("/system/pick-folder", post(pick_backup_folder))
        .route("/system/update-check", post(check_desktop_update))
        .route("/system/backup-dir", post(set_backup_dir))
        .route(
            "/system/autostart",
            get(get_autostart).post(set_autostart),
        )
        .route("/collector/status", get(get_collector_status))
        .route("/collector/login", post(start_collector_login))
        .route("/collector/logout", post(stop_collector_logout))
        .route("/collector/chats", get(list_collector_chats))
        .route("/collector/config", post(save_collector_config))
        .route("/collector/pause", post(pause_collector))
        .route("/collector/sync", post(trigger_collector_sync))
        .route("/collector/rules", get(get_collector_rules))
        .route("/collector/rules/update", post(update_collector_rules))
        // Allow up to 128 MB `.txt` or media uploads
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            security_guard_middleware,
        ))
        .with_state(state.clone());

    let mut app = Router::new()
        .route("/metrics", get(get_prometheus_metrics).with_state(state))
        .nest("/api", public_auth_routes.merge(api_routes))
        .layer(cors);

    if let Some(web_dir) = cfg.static_web_dir
        && web_dir.exists()
    {
        app = app.fallback_service(ServeDir::new(web_dir));
    }

    app
}

/// Bind and spawn the HTTP API server on `bind_addr` (pass `127.0.0.1:0` in Desktop mode for an
/// OS-assigned ephemeral port). Returns the actual bound `SocketAddr`.
pub async fn spawn_server(bind_addr: SocketAddr, cfg: ApiConfig) -> Result<SocketAddr> {
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let router = build_router(cfg);

    info!("glb-api listening on http://{local_addr}");
    tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, router).await {
            tracing::error!("glb-api server terminated with error: {err}");
        }
    });

    Ok(local_addr)
}

/// Bind and run the HTTP API server until shutdown (used by `glb-server` CLI / Docker).
pub async fn run_server(bind_addr: SocketAddr, cfg: ApiConfig) -> Result<()> {
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let router = build_router(cfg);
    info!("glb-api serving on http://{local_addr}");
    axum::serve(listener, router).await?;
    Ok(())
}

async fn security_guard_middleware(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(tq): Query<TokenQuery>,
    req: Request,
    next: Next,
) -> Response {
    // 1. DNS rebinding protection: verify Host header is localhost / 127.0.0.1
    if state.loopback_host_guard
        && let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok())
    {
        let host_only = host.split(':').next().unwrap_or(host);
        if host_only != "127.0.0.1" && host_only != "localhost" {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Invalid Host header" })),
            )
                .into_response();
        }
    }

    // 2. Session token verification (if configured)
    if let Some(expected) = state.session_token.as_deref() {
        let header_tok = headers
            .get("x-glb-token")
            .and_then(|v| v.to_str().ok())
            .or_else(|| {
                headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.strip_prefix("Bearer "))
            });

        let provided = header_tok.or(tq.token.as_deref());
        if provided != Some(expected) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({ "error": "Unauthorized session token" })),
            )
                .into_response();
        }
    }

    next.run(req).await
}

async fn get_capabilities(State(state): State<AppState>) -> Json<Capabilities> {
    let edition = state.store.edition();
    let collectors = match edition {
        Edition::Desktop => vec![
            "txt-import".to_string(),
            "chrome-ext".to_string(),
        ],
        Edition::Server => vec![
            "txt-import".to_string(),
            "chrome-ext".to_string(),
            "bot".to_string(),
        ],
    };

    Json(Capabilities {
        app_name: "Glacier for LINE".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        edition,
        collectors,
        multi_account: edition == Edition::Server,
        ai_enabled: false,
    })
}

async fn get_status(
    State(state): State<AppState>,
) -> Result<Json<SystemStatus>, ApiError> {
    let (chat_count, message_count) = state.store.stats()?;
    let bdir = state.store.backup_dir();
    Ok(Json(SystemStatus {
        is_cloud_synced: is_cloud_synced_path(&bdir),
        free_disk_bytes: available_disk_bytes(&bdir),
        backup_dir: bdir.display().to_string(),
        chat_count,
        message_count,
        line_pc_installed: detect_line_pc_installed(),
    }))
}

async fn pick_backup_folder(
    State(state): State<AppState>,
) -> Result<Json<PickFolderResponse>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(PickFolderResponse {
            supported: false,
            path: None,
        }));
    };
    let host_clone = Arc::clone(host);
    let picked = tokio::task::spawn_blocking(move || host_clone.pick_folder())
        .await
        .map_err(|e| anyhow::anyhow!("Folder picker task failed: {e}"))??;
    Ok(Json(PickFolderResponse {
        supported: true,
        path: picked.map(|p| p.display().to_string()),
    }))
}

async fn check_desktop_update(
    State(state): State<AppState>,
) -> Result<Json<AppUpdateCheckResult>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(AppUpdateCheckResult {
            supported: false,
            configured: false,
            update_available: false,
            latest_version: None,
            release_notes: None,
        }));
    };
    let host_clone = Arc::clone(host);
    let res = tokio::task::spawn_blocking(move || host_clone.check_app_update())
        .await
        .map_err(|e| anyhow::anyhow!("Update check task failed: {e}"))??;
    Ok(Json(res))
}

async fn set_backup_dir(
    State(state): State<AppState>,
    Json(payload): Json<SetBackupDirRequest>,
) -> Result<Json<SystemStatus>, ApiError> {
    let trimmed = payload.backup_dir.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("備份資料夾路徑不可為空"));
    }
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    let (chat_count, message_count) = state
        .store
        .relocate_backup_dir(expanded.clone())
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;

    if let Some(ref host) = state.host {
        let _ = host.set_persisted_backup_dir(&expanded);
    }

    Ok(Json(SystemStatus {
        is_cloud_synced: is_cloud_synced_path(&expanded),
        free_disk_bytes: available_disk_bytes(&expanded),
        backup_dir: expanded.display().to_string(),
        chat_count,
        message_count,
        line_pc_installed: detect_line_pc_installed(),
    }))
}

async fn list_chats(
    State(state): State<AppState>,
) -> Result<Json<Vec<ChatSummary>>, ApiError> {
    Ok(Json(state.store.list_chats()?))
}

async fn get_chat(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
) -> Result<Json<ChatInfo>, ApiError> {
    match state.store.get_chat(&chat_id)? {
        Some(chat) => Ok(Json(chat)),
        None => Err(ApiError::not_found("找不到該聊天室")),
    }
}

async fn get_chat_messages(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Query(q): Query<MessagesQuery>,
) -> Result<Json<Vec<MessageRecord>>, ApiError> {
    let limit = q.limit.unwrap_or(300);
    let msgs = state
        .store
        .query_messages(&chat_id, q.before_seq, q.around_seq, limit)?;
    Ok(Json(msgs))
}

async fn export_chat_html(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Query(q): Query<ExportHtmlQuery>,
) -> Result<Json<HtmlExportJson>, ApiError> {
    match state
        .store
        .export_chat_html(&chat_id, q.self_sender.as_deref())?
    {
        Some((filename, html)) => Ok(Json(HtmlExportJson { filename, html })),
        None => Err(ApiError::not_found("找不到該聊天室")),
    }
}

async fn get_chat_links(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Query(q): Query<ChatLinksQuery>,
) -> Result<Json<Vec<ChatLinkItem>>, ApiError> {
    let limit = q.limit.unwrap_or(200);
    Ok(Json(state.store.list_chat_links(&chat_id, limit)?))
}

async fn export_chat_zip(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Query(q): Query<ExportHtmlQuery>,
) -> Result<Response, ApiError> {
    let store = Arc::clone(&state.store);
    let self_sender = q.self_sender.clone();
    let exported =
        tokio::task::spawn_blocking(move || store.export_chat_zip(&chat_id, self_sender.as_deref()))
            .await
            .map_err(|e| anyhow::anyhow!("ZIP export task failed: {e}"))??;
    let Some((filename, zip_bytes)) = exported else {
        return Err(ApiError::not_found("找不到該聊天室"));
    };

    let mut resp = Response::new(axum::body::Body::from(zip_bytes));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, disp);
    }
    Ok(resp)
}

async fn save_chat_zip_to_downloads(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Json(payload): Json<SaveZipRequest>,
) -> Result<Json<SaveToDownloadsResponse>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(SaveToDownloadsResponse {
            supported: false,
            saved_path: None,
        }));
    };
    let store = Arc::clone(&state.store);
    let self_sender = payload.self_sender.clone();
    let exported =
        tokio::task::spawn_blocking(move || store.export_chat_zip(&chat_id, self_sender.as_deref()))
            .await
            .map_err(|e| anyhow::anyhow!("ZIP export task failed: {e}"))??;
    let Some((filename, zip_bytes)) = exported else {
        return Err(ApiError::not_found("找不到該聊天室"));
    };
    let saved = host.save_to_downloads(&filename, &zip_bytes)?;
    Ok(Json(SaveToDownloadsResponse {
        supported: true,
        saved_path: Some(saved.display().to_string()),
    }))
}

async fn verify_integrity(
    State(state): State<AppState>,
) -> Result<Json<IntegrityReport>, ApiError> {
    let store = Arc::clone(&state.store);
    let report = tokio::task::spawn_blocking(move || store.verify_backup_integrity())
        .await
        .map_err(|e| anyhow::anyhow!("Integrity verify task failed: {e}"))??;
    Ok(Json(report))
}

async fn attach_chat_media(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Json(payload): Json<AttachMediaRequest>,
) -> Result<Json<MessageRecord>, ApiError> {
    let bytes = BASE64
        .decode(payload.data_base64.trim())
        .map_err(|e| ApiError::bad_request(format!("媒體 Base64 解碼失敗: {e}")))?;

    let updated = state
        .store
        .attach_media_file(
            &chat_id,
            payload.target_seq,
            &payload.filename,
            payload.mime,
            &bytes,
        )
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    Ok(Json(updated))
}

async fn save_chat_media_to_downloads(
    State(state): State<AppState>,
    AxumPath(chat_id): AxumPath<String>,
    Json(payload): Json<SaveMediaToDownloadsRequest>,
) -> Result<Json<SaveToDownloadsResponse>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(SaveToDownloadsResponse {
            supported: false,
            saved_path: None,
        }));
    };
    let trimmed = payload.media_path.trim_start_matches('/');
    let rel_path = if trimmed.starts_with("media/") {
        trimmed.to_string()
    } else {
        format!("media/{trimmed}")
    };
    let Some(full_path) = state.store.resolve_media_file(&chat_id, &rel_path) else {
        return Err(ApiError::not_found("找不到媒體檔案"));
    };
    let bytes = tokio::fs::read(&full_path)
        .await
        .map_err(anyhow::Error::from)?;
    let fallback_name = full_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "media.bin".to_string());
    let fname = payload
        .filename
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_name);

    let saved = host.save_to_downloads(&fname, &bytes)?;
    Ok(Json(SaveToDownloadsResponse {
        supported: true,
        saved_path: Some(saved.display().to_string()),
    }))
}

async fn save_text_to_downloads(
    State(state): State<AppState>,
    Json(payload): Json<SaveTextToDownloadsRequest>,
) -> Result<Json<SaveToDownloadsResponse>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(SaveToDownloadsResponse {
            supported: false,
            saved_path: None,
        }));
    };
    let saved = host.save_to_downloads(&payload.filename, payload.content.as_bytes())?;
    Ok(Json(SaveToDownloadsResponse {
        supported: true,
        saved_path: Some(saved.display().to_string()),
    }))
}

async fn serve_chat_media(
    State(state): State<AppState>,
    AxumPath((chat_id, media_path)): AxumPath<(String, String)>,
) -> Result<Response, ApiError> {
    let trimmed = media_path.trim_start_matches('/');
    let rel_path = if trimmed.starts_with("media/") {
        trimmed.to_string()
    } else {
        format!("media/{trimmed}")
    };
    let Some(full_path) = state.store.resolve_media_file(&chat_id, &rel_path) else {
        return Err(ApiError::not_found("找不到媒體檔案"));
    };

    let bytes = tokio::fs::read(&full_path)
        .await
        .map_err(anyhow::Error::from)?;
    let mime = guess_mime_from_filename(&rel_path);

    let mut resp = Response::new(axum::body::Body::from(bytes));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(mime),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(resp)
}

async fn list_all_media(
    State(state): State<AppState>,
    Query(q): Query<MediaListQuery>,
) -> Result<Json<Vec<MediaItem>>, ApiError> {
    let chat_filter = q.chat_id.as_deref().filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(200);
    Ok(Json(state.store.list_media(chat_filter, limit)?))
}

async fn import_txt(
    State(state): State<AppState>,
    Json(payload): Json<ImportTxtRequest>,
) -> Result<Json<ImportResult>, ApiError> {
    let opts = ParseOptions {
        chat_title: payload
            .chat_title
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        ..Default::default()
    };
    let parsed = parse_line_txt(&payload.content, payload.filename.as_deref(), &opts)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    let result = state
        .store
        .ingest_chat_messages(parsed.chat, parsed.messages)?;
    Ok(Json(result))
}

async fn search_messages(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Vec<SearchHit>>, ApiError> {
    let chat_filter = q.chat_id.as_deref().filter(|s| !s.is_empty());
    let type_filter = q.msg_type.as_deref().filter(|s| !s.is_empty());
    let df = q.date_from.as_deref().filter(|s| !s.is_empty());
    let dt = q.date_to.as_deref().filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(100);
    let hits = state
        .store
        .search_messages(&q.q, chat_filter, type_filter, df, dt, limit)?;
    Ok(Json(hits))
}

async fn rebuild_index(
    State(state): State<AppState>,
) -> Result<Json<RebuildResponse>, ApiError> {
    let (chat_count, message_count) = state.store.rebuild_index_from_disk()?;
    Ok(Json(RebuildResponse {
        chat_count,
        message_count,
    }))
}

async fn get_diagnostics(
    State(state): State<AppState>,
) -> Result<Json<DiagnosticBundle>, ApiError> {
    let (chat_count, message_count) = state.store.stats()?;
    let bdir = state.store.backup_dir();
    let st = state.collector.status();
    let rules = state.collector.current_rules();
    let recent_logs = state
        .host
        .as_ref()
        .map(|h| h.recent_logs())
        .unwrap_or_default();

    Ok(Json(DiagnosticBundle {
        app_version: env!("CARGO_PKG_VERSION"),
        edition: state.store.edition(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        chat_count,
        message_count,
        is_cloud_synced: is_cloud_synced_path(&bdir),
        line_pc_installed: detect_line_pc_installed(),
        collector_phase: st.phase,
        rule_pack: RulePackMeta {
            rule_version: rules.rule_version,
            min_app_version: rules.min_app_version,
            target_extension_version: rules.target_extension_version,
        },
        gaps: st.gaps,
        recent_logs,
        exported_at: chrono::Local::now().fixed_offset().to_rfc3339(),
    }))
}

async fn get_autostart(
    State(state): State<AppState>,
) -> Result<Json<AutostartStatus>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(AutostartStatus {
            supported: false,
            enabled: false,
        }));
    };
    let enabled = host.get_autostart()?;
    Ok(Json(AutostartStatus {
        supported: true,
        enabled,
    }))
}

async fn set_autostart(
    State(state): State<AppState>,
    Json(payload): Json<SetAutostartRequest>,
) -> Result<Json<AutostartStatus>, ApiError> {
    let Some(ref host) = state.host else {
        return Ok(Json(AutostartStatus {
            supported: false,
            enabled: false,
        }));
    };
    host.set_autostart(payload.enabled)?;
    Ok(Json(AutostartStatus {
        supported: true,
        enabled: payload.enabled,
    }))
}

async fn post_line_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Result<Json<WebhookIngestSummary>, ApiError> {
    let Some(bot_cfg) = BotConfig::from_env() else {
        return Err(ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: "尚未設定 GLB_LINE_CHANNEL_SECRET 環境變數".to_string(),
        });
    };
    let sig = headers
        .get("x-line-signature")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "缺少 X-Line-Signature 標頭".to_string(),
        })?;

    if !verify_line_signature(&bot_cfg.channel_secret, &raw_body, sig) {
        return Err(ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "X-Line-Signature HMAC-SHA256 驗證失敗".to_string(),
        });
    }

    let summary = ingest_webhook_payload(&state.store, &bot_cfg, &raw_body).await?;
    Ok(Json(summary))
}

async fn get_prometheus_metrics(State(state): State<AppState>) -> Response {
    let (chats, messages) = state.store.stats().unwrap_or((0, 0));
    let st = state.collector.status();
    let collector_up = u8::from(matches!(
        st.phase,
        CollectorPhase::LoggedIn | CollectorPhase::Syncing
    ));
    let last_sync_epoch = st
        .last_sync
        .as_ref()
        .map(|s| s.finished_at.timestamp())
        .unwrap_or(0);
    let gaps_total = st.gaps.len();

    let body = format!(
        "# HELP glb_chats_total Total number of backed-up LINE chats.\n\
         # TYPE glb_chats_total gauge\n\
         glb_chats_total {chats}\n\
         # HELP glb_messages_total Total number of backed-up LINE messages.\n\
         # TYPE glb_messages_total gauge\n\
         glb_messages_total {messages}\n\
         # HELP glb_collector_up 1 if background Chrome Extension collector is authenticated, 0 otherwise.\n\
         # TYPE glb_collector_up gauge\n\
         glb_collector_up {collector_up}\n\
         # HELP glb_last_sync_timestamp_seconds Unix epoch timestamp of last completed collector sync.\n\
         # TYPE glb_last_sync_timestamp_seconds gauge\n\
         glb_last_sync_timestamp_seconds {last_sync_epoch}\n\
         # HELP glb_backup_gaps_total Number of detected session-logout backup gaps.\n\
         # TYPE glb_backup_gaps_total gauge\n\
         glb_backup_gaps_total {gaps_total}\n"
    );

    let mut resp = Response::new(axum::body::Body::from(body));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    resp
}

async fn get_auth_required(State(state): State<AppState>) -> Json<AuthRequiredResponse> {
    Json(AuthRequiredResponse {
        required: state.auth_password_hash.is_some(),
    })
}

async fn post_auth_login(
    State(state): State<AppState>,
    Json(payload): Json<AuthLoginRequest>,
) -> Result<Json<AuthLoginResponse>, ApiError> {
    let Some(expected_hash) = state.auth_password_hash else {
        return Ok(Json(AuthLoginResponse {
            token: state.session_token.unwrap_or_default(),
        }));
    };
    let provided_hash: [u8; 32] = Sha256::digest(payload.password.as_bytes()).into();
    // Constant-time byte comparison
    let mut diff = 0u8;
    for (a, b) in expected_hash.iter().zip(provided_hash.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err(ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "密碼錯誤".to_string(),
        });
    }
    Ok(Json(AuthLoginResponse {
        token: state.session_token.unwrap_or_default(),
    }))
}

async fn get_collector_rules(State(state): State<AppState>) -> Json<RulePackMeta> {
    let r = state.collector.current_rules();
    Json(RulePackMeta {
        rule_version: r.rule_version,
        min_app_version: r.min_app_version,
        target_extension_version: r.target_extension_version,
    })
}

async fn update_collector_rules(
    State(state): State<AppState>,
    Json(payload): Json<UpdateRulesRequest>,
) -> Result<Json<RulePackMeta>, ApiError> {
    let url = payload
        .url
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("GLB_RULES_URL").ok())
        .ok_or_else(|| {
            ApiError::bad_request(
                "尚未設定規則包更新網址（請於表單輸入或設定環境變數 GLB_RULES_URL）",
            )
        })?;
    let updated = state
        .collector
        .update_rules_from_url(&url)
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(RulePackMeta {
        rule_version: updated.rule_version,
        min_app_version: updated.min_app_version,
        target_extension_version: updated.target_extension_version,
    }))
}

async fn get_collector_status(State(state): State<AppState>) -> Json<CollectorStatus> {
    Json(state.collector.status())
}

async fn start_collector_login(State(state): State<AppState>) -> Json<CollectorStatus> {
    state.collector.start_login_flow();
    Json(state.collector.status())
}

async fn stop_collector_logout(
    State(state): State<AppState>,
) -> Result<Json<CollectorStatus>, ApiError> {
    state.collector.logout_and_stop().await?;
    Ok(Json(state.collector.status()))
}

async fn list_collector_chats(
    State(state): State<AppState>,
    Query(q): Query<RemoteChatsQuery>,
) -> Result<Json<Vec<RemoteChatEntry>>, ApiError> {
    let refresh = q.refresh.unwrap_or(false);
    let chats = state.collector.list_remote_chats(refresh).await?;
    Ok(Json(chats))
}

async fn save_collector_config(
    State(state): State<AppState>,
    Json(cfg): Json<CollectorConfig>,
) -> Result<Json<CollectorConfig>, ApiError> {
    Ok(Json(state.collector.update_config(cfg)?))
}

async fn pause_collector(
    State(state): State<AppState>,
    Json(payload): Json<PauseCollectorRequest>,
) -> Result<Json<CollectorStatus>, ApiError> {
    use chrono::{Duration as ChronoDuration, Local, NaiveTime, TimeZone};
    let now = Local::now();
    let until = match payload.mode.as_str() {
        "resume" => None,
        "1h" => Some((now + ChronoDuration::hours(1)).fixed_offset()),
        "tomorrow" => {
            let tomorrow_date = (now + ChronoDuration::days(1)).date_naive();
            let morning = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
            let target = Local
                .from_local_datetime(&tomorrow_date.and_time(morning))
                .single()
                .unwrap_or_else(|| now + ChronoDuration::hours(16));
            Some(target.fixed_offset())
        }
        "indefinite" => Some((now + ChronoDuration::days(3650)).fixed_offset()),
        other => {
            return Err(ApiError::bad_request(format!("不支援的暫停模式: {other}")));
        }
    };
    state.collector.set_paused_until(until)?;
    Ok(Json(state.collector.status()))
}

async fn trigger_collector_sync(State(state): State<AppState>) -> Json<CollectorStatus> {
    let collector = Arc::clone(&state.collector);
    tokio::spawn(async move {
        if let Err(err) = collector.run_sync_now().await {
            tracing::warn!("Manual collector sync failed: {err:#}");
        }
    });
    Json(state.collector.status())
}

pub fn detect_line_pc_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::path::Path::new("/Applications/LINE.app").exists()
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let p = std::path::Path::new(&local_app_data).join("LINE\\bin\\LINE.exe");
            if p.exists() {
                return true;
            }
        }
        false
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: format!("{err:#}"),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use tempfile::tempdir;
    use tower::ServiceExt;

    #[tokio::test]
    async fn enforces_security_guards_and_serves_import_search_and_metrics() {
        let dir = tempdir().unwrap();
        let store = Arc::new(
            BackupStore::open(
                dir.path().join("backup"),
                dir.path().join("index.db"),
                Edition::Desktop,
            )
            .unwrap(),
        );
        let collector = CollectorManager::new(dir.path().join("collector"), Arc::clone(&store));

        let app = build_router(ApiConfig {
            store,
            collector,
            host: None,
            session_token: Some("secret-tok-123".into()),
            auth_password: None,
            loopback_host_guard: true,
            static_web_dir: None,
        });

        // 1. DNS rebinding protection rejects external Host header
        let bad_host_resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/status")
                    .header("Host", "evil.example.com")
                    .header("X-GLB-Token", "secret-tok-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_host_resp.status(), StatusCode::FORBIDDEN);

        // 2. Missing token is rejected with 401
        let no_tok_resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/status")
                    .header("Host", "127.0.0.1:8080")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_tok_resp.status(), StatusCode::UNAUTHORIZED);

        // 3. Valid token imports TXT and searches with date filter
        let sample_txt = "2026.12.24 星期四\n10:30 王小明 測試整合搜尋關鍵字\n";
        let import_body = serde_json::json!({
            "content": sample_txt,
            "filename": "[LINE] 與專案群組的聊天.txt"
        });
        let import_resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/import/txt")
                    .header("Host", "127.0.0.1:8080")
                    .header("X-GLB-Token", "secret-tok-123")
                    .header("Content-Type", "application/json")
                    .body(Body::from(import_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(import_resp.status(), StatusCode::OK);

        let search_resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/search?q=%E6%95%B4%E5%90%88%E6%90%9C%E5%B0%8B&date_from=2026-12-24&date_to=2026-12-24")
                    .header("Host", "localhost:8080")
                    .header("X-GLB-Token", "secret-tok-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(search_resp.status(), StatusCode::OK);
        let bytes = search_resp.into_body().collect().await.unwrap().to_bytes();
        let hits: Vec<SearchHit> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(hits.len(), 1);

        // 4. Integrity check endpoint verifies JSONL & media hashes
        let integ_resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/integrity/verify")
                    .header("Host", "127.0.0.1:8080")
                    .header("X-GLB-Token", "secret-tok-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(integ_resp.status(), StatusCode::OK);
        let ibytes = integ_resp.into_body().collect().await.unwrap().to_bytes();
        let report: IntegrityReport = serde_json::from_slice(&ibytes).unwrap();
        assert!(report.healthy);
        assert_eq!(report.chats_checked, 1);

        // 5. Prometheus /metrics endpoint reports accurate counters
        let metrics_resp = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(metrics_resp.status(), StatusCode::OK);
        let m_text = String::from_utf8(
            metrics_resp
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(m_text.contains("glb_chats_total 1"));
        assert!(m_text.contains("glb_messages_total 1"));
    }
}
