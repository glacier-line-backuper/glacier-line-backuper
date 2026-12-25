//! Shared HTTP API (`glb-api`) powered by `axum`.
//!
//! Both Desktop (Tauri WebView) and Server (Docker browser UI) talk exclusively to this HTTP API,
//! so frontend and backend logic is shared.

mod auth;
mod error;
mod handlers;
#[cfg(test)]
mod tests;

use crate::error::ApiError;
use anyhow::{Context, Result};
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, Method, header};
use axum::routing::{get, post};
use axum::{Router, middleware};
use glb_collector_chrome::CollectorManager;
use glb_store::BackupStore;
use handlers::{chats, collector, media, public, system};
use serde::Serialize;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;
use tracing::info;

/// Allows `.txt` and Base64-encoded media uploads.
const MAX_UPLOAD_BYTES: usize = 128 * 1024 * 1024;
/// LINE webhook bodies are small JSON documents.
const MAX_PUBLIC_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize)]
pub struct AppUpdateCheckResult {
    pub supported: bool,
    pub configured: bool,
    pub update_available: bool,
    pub latest_version: Option<String>,
    pub release_notes: Option<String>,
}

/// Platform-specific host controls, implemented by `apps/desktop`. `glb-server` has none, so the
/// frontend stays HTTP-only. Methods may block; the API calls them outside the async runtime.
pub trait HostControls: Send + Sync {
    fn get_autostart(&self) -> Result<bool>;
    fn set_autostart(&self, enabled: bool) -> Result<()>;
    /// Save a new file to the user's Downloads folder and return its path.
    fn save_to_downloads(&self, filename: &str, content: &mut dyn Read) -> Result<PathBuf>;
    fn pick_folder(&self) -> Result<Option<PathBuf>>;
    fn check_app_update(&self) -> Result<AppUpdateCheckResult>;
    fn set_persisted_backup_dir(&self, path: &Path) -> Result<()>;
    fn recent_logs(&self) -> Vec<String>;
}

pub struct ApiConfig {
    pub store: Arc<BackupStore>,
    pub collector: Arc<CollectorManager>,
    pub host: Option<Arc<dyn HostControls>>,
    /// Token required for API access; derived from `auth_password` if only that is set.
    pub session_token: Option<String>,
    /// Optional password for Server Edition web UI login (`GLB_AUTH_PASSWORD`).
    pub auth_password: Option<String>,
    /// Only accept requests addressed to this machine; protects against DNS rebinding.
    pub loopback_host_guard: bool,
    pub static_web_dir: Option<PathBuf>,
}

#[derive(Clone)]
struct AppState {
    store: Arc<BackupStore>,
    collector: Arc<CollectorManager>,
    host: Option<Arc<dyn HostControls>>,
    session_token: Option<String>,
    auth_password: Option<String>,
    loopback_host_guard: bool,
}

impl AppState {
    /// Run a blocking store operation without stalling the async runtime.
    async fn with_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&BackupStore) -> Result<T> + Send + 'static,
    ) -> Result<T, ApiError> {
        let store = Arc::clone(&self.store);
        blocking(move || f(&store)).await
    }

    /// Run a host operation; `None` if this edition has no host controls.
    async fn with_host<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn HostControls) -> Result<T> + Send + 'static,
    ) -> Result<Option<T>, ApiError> {
        match self.host.clone() {
            Some(host) => blocking(move || f(host.as_ref())).await.map(Some),
            None => Ok(None),
        }
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    let result = tokio::task::spawn_blocking(f)
        .await
        .context("Background task failed")?;
    Ok(result?)
}

pub fn build_router(cfg: ApiConfig) -> Router {
    let auth_password = cfg.auth_password.filter(|p| !p.is_empty());
    let state = AppState {
        store: cfg.store,
        collector: cfg.collector,
        host: cfg.host,
        session_token: cfg
            .session_token
            .or_else(|| auth_password.as_deref().map(auth::derive_session_token)),
        auth_password,
        loopback_host_guard: cfg.loopback_host_guard,
    };

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin, _| {
            auth::is_trusted_origin(origin)
        }))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static(auth::TOKEN_HEADER),
        ]);

    let login_routes = Router::new()
        .route("/auth/required", get(auth::get_auth_required))
        .route("/auth/login", post(auth::post_auth_login));

    let mut app = Router::new()
        .route("/metrics", get(public::prometheus_metrics))
        .nest("/api", login_routes.merge(protected_routes(&state)));
    if let Some(web_dir) = cfg.static_web_dir.filter(|dir| dir.exists()) {
        app = app.fallback_service(ServeDir::new(web_dir));
    }

    app.layer(cors)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::browser_guard,
        ))
        // LINE calls the webhook under the public host name; its signature authenticates it.
        .merge(
            Router::new()
                .route("/api/webhook/line", post(public::line_webhook))
                .layer(DefaultBodyLimit::max(MAX_PUBLIC_BODY_BYTES)),
        )
        .with_state(state)
}

fn protected_routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/capabilities", get(system::capabilities))
        .route("/status", get(system::status))
        .route("/index/rebuild", post(system::rebuild_index))
        .route("/integrity/verify", post(system::verify_integrity))
        .route("/diagnostics", get(system::diagnostics))
        .route("/system/save-text", post(system::save_text))
        .route("/system/pick-folder", post(system::pick_folder))
        .route("/system/update-check", post(system::check_update))
        .route("/system/backup-dir", post(system::set_backup_dir))
        .route(
            "/system/autostart",
            get(system::get_autostart).post(system::set_autostart),
        )
        .route("/chats", get(chats::list))
        .route("/chats/{chat_id}", get(chats::get))
        .route("/chats/{chat_id}/messages", get(chats::messages))
        .route("/chats/{chat_id}/links", get(chats::links))
        .route("/chats/{chat_id}/export/html", get(chats::export_html))
        .route("/chats/{chat_id}/export/zip", get(chats::export_zip))
        .route("/chats/{chat_id}/export/zip/save", post(chats::save_zip))
        .route("/import/txt", post(chats::import_txt))
        .route("/search", get(chats::search))
        .route("/media", get(media::list))
        .route("/chats/{chat_id}/media", post(media::attach))
        .route("/chats/{chat_id}/media/save", post(media::save))
        .route("/chats/{chat_id}/media/{*media_path}", get(media::serve))
        .route("/collector/status", get(collector::status))
        .route("/collector/login", post(collector::login))
        .route("/collector/logout", post(collector::logout))
        .route("/collector/chats", get(collector::chats))
        .route("/collector/config", post(collector::save_config))
        .route("/collector/pause", post(collector::pause))
        .route("/collector/sync", post(collector::sync))
        .route(
            "/collector/history-gaps/retry",
            post(collector::retry_history_gap),
        )
        .route(
            "/collector/history-gaps/dismiss",
            post(collector::dismiss_history_gap),
        )
        .route("/collector/rules", get(collector::rules))
        .route("/collector/rules/update", post(collector::update_rules))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_token,
        ))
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

/// Bind and run the HTTP API server until `shutdown` resolves (used by `glb-server`).
pub async fn run_server(
    bind_addr: SocketAddr,
    cfg: ApiConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("Cannot listen on {bind_addr}"))?;
    let local_addr = listener.local_addr()?;
    let router = build_router(cfg);
    info!("glb-api serving on http://{local_addr}");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}
