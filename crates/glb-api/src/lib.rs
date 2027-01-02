//! Shared HTTP API (`glb-api`) powered by `axum`.
//!
//! Both Desktop (Tauri WebView) and Server (Docker browser UI) talk exclusively to this HTTP API,
//! so frontend and backend logic is shared.

mod accounts;
mod auth;
mod error;
mod handlers;
mod remote;
#[cfg(test)]
mod tests;

pub use accounts::{AccountManager, is_mcp_enabled_in_dir};

use crate::error::ApiError;
use anyhow::{Context, Result, bail};
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, Method, header};
use axum::routing::{delete, get, post};
use axum::{Router, middleware};
use glb_collector_chrome::CollectorManager;
use glb_store::BackupStore;
use handlers::{
    accounts as account_handlers, archive, chats, collector, encryption, keepsakes, mcp, media,
    public, system, trash,
};
use serde::Serialize;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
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
    fn install_app_update(&self) -> Result<bool> {
        Ok(false)
    }
    /// Close the program and start it again. Whether the host does that itself: where it does
    /// not, the program starts itself again in place.
    fn restart_app(&self) -> Result<bool> {
        Ok(false)
    }
    fn set_persisted_backup_dir(&self, path: &Path) -> Result<()>;
    fn recent_logs(&self) -> Vec<String>;
    fn open_external_url(&self, url: &str) -> Result<()> {
        open_http_url_in_os_browser(url)
    }
}

/// Validate that `url` is a safe `http://` or `https://` web URL and open it in the OS default
/// browser without invoking any shell interpreter.
pub fn open_http_url_in_os_browser(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        bail!("僅允許開啟 http:// 或 https:// 網頁連結");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("網址包含無效控制字元或空白");
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(trimmed)
            .spawn()
            .context("無法呼叫 macOS 預設瀏覽器開啟連結")?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .spawn()
            .context("無法呼叫 Windows 預設瀏覽器開啟連結")?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .context("無法呼叫系統預設瀏覽器開啟連結")?;
    }
    Ok(())
}

pub struct ApiConfig {
    pub store: Arc<BackupStore>,
    pub collector: Arc<CollectorManager>,
    pub accounts: Option<Arc<AccountManager>>,
    pub host: Option<Arc<dyn HostControls>>,
    /// Token required for API access; a random one is created if only `auth_password` is set.
    pub session_token: Option<String>,
    /// Optional password for Server Edition web UI login (`GLB_AUTH_PASSWORD`).
    pub auth_password: Option<String>,
    /// Only accept requests addressed to this machine; protects against DNS rebinding.
    pub loopback_host_guard: bool,
    pub static_web_dir: Option<PathBuf>,
    /// Extra token accepted only by `/metrics`, for a Prometheus scraper (`GLB_METRICS_TOKEN`).
    pub metrics_token: Option<String>,
    /// In the app for phones: where its own reader leaves the chats it read.
    pub phone_inbox: Option<PathBuf>,
}

#[derive(Clone)]
struct AppState {
    accounts: Arc<AccountManager>,
    host: Option<Arc<dyn HostControls>>,
    session_token: Option<String>,
    auth_password: Option<String>,
    metrics_token: Option<String>,
    login_throttle: Arc<std::sync::Mutex<auth::LoginThrottle>>,
    vault_throttle: Arc<std::sync::Mutex<auth::LoginThrottle>>,
    loopback_host_guard: bool,
    line_app: Arc<handlers::line_app::LineApp>,
    phone_inbox: Option<Arc<PathBuf>>,
}

impl AppState {
    fn store(&self) -> Arc<BackupStore> {
        self.accounts.active_store()
    }

    fn collector(&self) -> Arc<CollectorManager> {
        self.accounts.active_collector()
    }

    /// Run a blocking store operation on the active account without stalling the async runtime.
    async fn with_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&BackupStore) -> Result<T> + Send + 'static,
    ) -> Result<T, ApiError> {
        let store = self.store();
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

/// How long after the start, and then how often, the housekeeping runs.
const HOUSEKEEPING_FIRST: Duration = Duration::from_secs(120);
const HOUSEKEEPING_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// What has to happen by itself in an app that stays open for weeks: clear the trash of what
/// has been in it long enough, and archive the months that are over.
async fn housekeeping(state: AppState) {
    tokio::time::sleep(HOUSEKEEPING_FIRST).await;
    loop {
        let store = state.store();
        let done = tokio::task::spawn_blocking(move || {
            if store.is_locked() {
                return Ok(());
            }
            store.purge_expired_trash()?;
            store.archive_due_months()?;
            anyhow::Ok(())
        })
        .await;
        match done {
            Ok(Err(err)) => tracing::warn!("Housekeeping failed: {err:#}"),
            Err(err) => tracing::warn!("Housekeeping stopped: {err}"),
            Ok(Ok(())) => {}
        }
        archive::upload_pending(&state.store()).await;
        tokio::time::sleep(HOUSEKEEPING_EVERY).await;
    }
}

pub fn build_router(cfg: ApiConfig) -> Router {
    let auth_password = cfg.auth_password.filter(|p| !p.is_empty());
    let accounts = cfg
        .accounts
        .unwrap_or_else(|| AccountManager::single(cfg.store, cfg.collector));
    let state = AppState {
        accounts,
        host: cfg.host,
        session_token: cfg
            .session_token
            .or_else(|| auth_password.as_ref().map(|_| auth::random_session_token())),
        auth_password,
        metrics_token: cfg.metrics_token.filter(|token| !token.trim().is_empty()),
        login_throttle: Arc::default(),
        vault_throttle: Arc::default(),
        loopback_host_guard: cfg.loopback_host_guard,
        line_app: Arc::default(),
        phone_inbox: cfg.phone_inbox.map(Arc::new),
    };
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(housekeeping(state.clone()));
        runtime.spawn(handlers::line_app::schedule(state.clone()));
        runtime.spawn(handlers::notify::watch(state.clone()));
    }

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin, _| {
            auth::is_trusted_origin(origin)
        }))
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static(auth::TOKEN_HEADER),
        ]);

    let login_routes = Router::new()
        .route("/auth/required", get(auth::get_auth_required))
        .route("/auth/login", post(auth::post_auth_login));

    let mut app = Router::new()
        .route(
            "/metrics",
            get(public::prometheus_metrics).layer(middleware::from_fn_with_state(
                state.clone(),
                auth::require_metrics_access,
            )),
        )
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
        .route(
            "/accounts",
            get(account_handlers::list).post(account_handlers::create),
        )
        .route("/accounts/switch", post(account_handlers::switch))
        .route("/accounts/{account_id}", delete(account_handlers::remove))
        .route("/encryption/status", get(encryption::status))
        .route("/encryption/unlock", post(encryption::unlock))
        .route("/encryption/enable", post(encryption::enable))
        .route("/encryption/disable", post(encryption::disable))
        .route("/mcp/status", get(mcp::status))
        .route("/mcp/config", post(mcp::set_config))
        .route("/mcp", post(mcp::jsonrpc))
        .route("/index/rebuild", post(system::rebuild_index))
        .route("/integrity/verify", post(system::verify_integrity))
        .route("/diagnostics", get(system::diagnostics))
        .route("/system/save-text", post(system::save_text))
        .route("/system/pick-folder", post(system::pick_folder))
        .route("/system/open-url", post(system::open_url))
        .route("/system/update-check", post(system::check_update))
        .route("/system/update-install", post(system::install_update))
        .route("/system/restart", post(system::restart))
        .route("/system/backup-dir", post(system::set_backup_dir))
        .route(
            "/system/autostart",
            get(system::get_autostart).post(system::set_autostart),
        )
        .route("/chats", get(chats::list))
        .route(
            "/chats/{chat_id}",
            get(chats::get).delete(trash::delete_chat),
        )
        .route("/chats/{chat_id}/readings", get(chats::readings))
        .route(
            "/chats/{chat_id}/messages/delete",
            post(trash::delete_messages),
        )
        .route("/archive", get(archive::overview))
        .route("/archive/settings", post(archive::save_settings))
        .route("/archive/remote", post(archive::save_remote))
        .route("/archive/months/{month}/upload", post(archive::upload))
        .route("/archive/months/{month}/file", delete(archive::delete_file))
        .route("/archive/months/{month}", post(archive::archive_month))
        .route(
            "/archive/months/{month}/local",
            delete(archive::remove_local),
        )
        .route("/archive/import", post(archive::import))
        .route("/trash", get(trash::list).delete(trash::empty))
        .route("/trash/chats/{trash_id}", delete(trash::purge_chat))
        .route("/trash/chats/{trash_id}/restore", post(trash::restore_chat))
        .route(
            "/trash/messages/{chat_id}/restore",
            post(trash::restore_messages),
        )
        .route(
            "/trash/messages/{chat_id}/purge",
            post(trash::purge_messages),
        )
        .route("/chats/{chat_id}/messages", get(chats::messages))
        .route("/chats/{chat_id}/keepsakes", get(keepsakes::get))
        .route(
            "/chats/{chat_id}/keepsakes/albums",
            post(keepsakes::add_to_album),
        )
        .route("/chats/{chat_id}/links", get(chats::links))
        .route("/chats/{chat_id}/export/html", get(chats::export_html))
        .route("/chats/{chat_id}/export/data", get(chats::export_data))
        .route("/chats/{chat_id}/export/zip", get(chats::export_zip))
        .route("/chats/{chat_id}/export/zip/save", post(chats::save_zip))
        .route("/import/txt", post(chats::import_txt))
        .route("/search", get(chats::search))
        .route("/search/notes", get(chats::search_notes))
        .route("/avatars/{sender_id}", get(media::avatar))
        .route("/media", get(media::list))
        .route("/chats/{chat_id}/media", post(media::attach))
        .route("/chats/{chat_id}/media/save", post(media::save))
        .route("/chats/{chat_id}/media/{*media_path}", get(media::serve))
        .route("/line-app/status", get(handlers::line_app::status))
        .route("/line-app/sync", post(handlers::line_app::sync))
        .route("/line-app/pause", post(handlers::line_app::pause))
        .route("/line-app/resume", post(handlers::line_app::resume))
        .route("/line-app/stop", post(handlers::line_app::stop))
        .route("/line-app/restart", post(handlers::line_app::restart))
        .route("/phone/take", post(handlers::phone::take))
        .route("/notify/test", post(handlers::notify::test))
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
    let listener = listen(bind_addr).await?;
    run_server_on(listener, cfg, shutdown).await
}

pub async fn listen(bind_addr: SocketAddr) -> Result<TcpListener> {
    TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("Cannot listen on {bind_addr}"))
}

/// The same on a port that is taken already, for whoever has to tell of it first.
pub async fn run_server_on(
    listener: TcpListener,
    cfg: ApiConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let local_addr = listener.local_addr()?;
    let router = build_router(cfg);
    info!("glb-api serving on http://{local_addr}");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}
