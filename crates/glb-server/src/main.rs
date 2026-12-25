mod notify;

use anyhow::Result;
use clap::Parser;
use glb_api::{ApiConfig, run_server};
use glb_collector_chrome::CollectorManager;
use glb_model::Edition;
use glb_store::BackupStore;
use notify::{AlertConfig, spawn_alert_observer};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Parser)]
#[command(name = "glb-server", about = "Glacier LINE Backuper Server Edition")]
struct Cli {
    /// Listen address (use 0.0.0.0:8080 inside Docker)
    #[arg(long, env = "GLB_BIND", default_value = "127.0.0.1:8080")]
    bind: SocketAddr,

    /// Canonical backup folder (JSONL + media)
    #[arg(long, env = "GLB_BACKUP_DIR", default_value = "./backup")]
    backup_dir: PathBuf,

    /// SQLite index file path
    #[arg(long, env = "GLB_INDEX_PATH", default_value = "./.glb-index/index.db")]
    index_path: PathBuf,

    /// Built frontend assets directory
    #[arg(long, env = "GLB_WEB_DIR", default_value = "./web/dist")]
    web_dir: PathBuf,

    /// Collector runtime & profile directory
    #[arg(
        long,
        env = "GLB_COLLECTOR_DIR",
        default_value = "./.glb-index/collector"
    )]
    collector_dir: PathBuf,

    /// Optional Web UI login password (strongly recommended when bound to 0.0.0.0)
    #[arg(long, env = "GLB_AUTH_PASSWORD")]
    auth_password: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // chromiumoxide warns about every CDP event it does not know, several per second.
                .unwrap_or_else(|_| "info,chromiumoxide=error".into()),
        )
        .init();

    let cli = Cli::parse();

    if !cli.bind.ip().is_loopback() && cli.auth_password.as_deref().unwrap_or("").is_empty() {
        warn!(
            "SECURITY WARNING: glb-server is bound to {} without GLB_AUTH_PASSWORD set!",
            cli.bind
        );
    }

    let store = Arc::new(BackupStore::open(
        cli.backup_dir,
        cli.index_path,
        Edition::Server,
    )?);
    let collector = CollectorManager::new(cli.collector_dir, Arc::clone(&store));
    spawn_alert_observer(Arc::clone(&collector), AlertConfig::from_env());

    let collector_for_exit = Arc::clone(&collector);

    info!(
        "Starting Glacier LINE Backuper Server on http://{}",
        cli.bind
    );

    run_server(
        cli.bind,
        ApiConfig {
            store,
            collector,
            host: None,
            session_token: None,
            auth_password: cli.auth_password,
            loopback_host_guard: cli.bind.ip().is_loopback(),
            static_web_dir: Some(cli.web_dir),
        },
        shutdown_signal(collector_for_exit),
    )
    .await
}

/// Wait for Ctrl-C or `docker stop`, then save the LINE session and close the browser.
async fn shutdown_signal(collector: Arc<CollectorManager>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;

    info!("Shutting down");
    collector.shutdown_preserve_session().await;
}
