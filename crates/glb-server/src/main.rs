use anyhow::Result;
use clap::Parser;
use glb_api::{ApiConfig, run_server};
use glb_collector_chrome::CollectorManager;
use glb_model::Edition;
use glb_store::BackupStore;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "glb-server", about = "Glacier LINE Backuper HTTP Server")]
struct Cli {
    /// Listen address
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: SocketAddr,

    /// Canonical backup folder (JSONL + media)
    #[arg(long, default_value = "./backup")]
    backup_dir: PathBuf,

    /// SQLite index file path
    #[arg(long, default_value = "./.glb-index/index.db")]
    index_path: PathBuf,

    /// Built frontend assets directory
    #[arg(long, default_value = "./web/dist")]
    web_dir: PathBuf,

    /// Collector runtime & profile directory
    #[arg(long, default_value = "./.glb-index/collector")]
    collector_dir: PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cli = Cli::parse();
    let store = Arc::new(BackupStore::open(
        cli.backup_dir,
        cli.index_path,
        Edition::Server,
    )?);
    let collector = CollectorManager::new(cli.collector_dir, Arc::clone(&store));

    run_server(
        cli.bind,
        ApiConfig {
            store,
            collector,
            host: None,
            session_token: None,
            loopback_host_guard: cli.bind.ip().is_loopback(),
            static_web_dir: Some(cli.web_dir),
        },
    )
    .await
}
