mod notify;

use anyhow::{Result, bail};
use clap::Parser;
use glb_api::{AccountManager, ApiConfig, listen, run_server_on};
use glb_collector_chrome::CollectorManager;
use glb_model::Edition;
use glb_store::BackupStore;
use notify::{AlertConfig, spawn_alert_observer};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Parser)]
#[command(name = "glb-server", about = "Glacier Line Backuper Server Edition")]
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

    /// Web UI login password (required when bound to any non-loopback address such as 0.0.0.0)
    #[arg(long, env = "GLB_AUTH_PASSWORD")]
    auth_password: Option<String>,

    /// Token a Prometheus scraper sends as `Authorization: Bearer ...` to read `/metrics`
    #[arg(long, env = "GLB_METRICS_TOKEN")]
    metrics_token: Option<String>,

    /// Explicit opt-out allowing unauthenticated non-loopback binding (only for isolated VPN/proxy)
    #[arg(long, env = "GLB_ALLOW_INSECURE_NO_AUTH", default_value_t = false)]
    allow_insecure_no_auth: bool,

    /// Where the app for phones leaves the chats it read; it starts this server and ends it by
    /// closing its input
    #[arg(long, env = "GLB_PHONE_INBOX", hide = true)]
    phone_inbox: Option<PathBuf>,

    /// Run as a local read-only Model Context Protocol (MCP) server over stdio instead of HTTP
    #[arg(long, default_value_t = false)]
    mcp: bool,
}

const MIN_AUTH_PASSWORD_LEN: usize = 8;
const FORBIDDEN_PLACEHOLDER_PASSWORDS: &[&str] = &[
    "change-this-strong-password",
    "change-this-vnc-password",
    "changeme",
    "password",
    "12345678",
    "admin123",
];

fn validate_bind_auth(
    bind: SocketAddr,
    auth_password: Option<&str>,
    allow_insecure_no_auth: bool,
) -> Result<()> {
    if bind.ip().is_loopback() {
        return Ok(());
    }
    let trimmed = auth_password.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        if allow_insecure_no_auth {
            warn!(
                "SECURITY WARNING: glb-server is bound to non-loopback {} without GLB_AUTH_PASSWORD (GLB_ALLOW_INSECURE_NO_AUTH enabled)!",
                bind
            );
            return Ok(());
        }
        bail!(
            "拒絕啟動：glb-server 綁定非本機位址 ({bind}) 時必須設定 GLB_AUTH_PASSWORD（至少 {MIN_AUTH_PASSWORD_LEN} 碼），或改綁定 127.0.0.1:8080"
        );
    }
    if trimmed.chars().count() < MIN_AUTH_PASSWORD_LEN {
        bail!(
            "拒絕啟動：非本機綁定 ({bind}) 之 GLB_AUTH_PASSWORD 長度至少需 {MIN_AUTH_PASSWORD_LEN} 個字元"
        );
    }
    if FORBIDDEN_PLACEHOLDER_PASSWORDS
        .iter()
        .any(|weak| trimmed.eq_ignore_ascii_case(weak))
    {
        bail!("拒絕啟動：GLB_AUTH_PASSWORD 不可使用預設範例或常見弱密碼，請更換為自訂強密碼");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if cli.mcp {
        let data_root = cli
            .index_path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("./.glb-index"));
        if !glb_api::is_mcp_enabled_in_dir(&data_root) {
            bail!(
                "本機 MCP Server 目前為關閉狀態。請於網頁「設定」頁面開啟，或設定環境變數 GLB_MCP_ENABLED=1"
            );
        }
        let store = BackupStore::open(cli.backup_dir, cli.index_path, Edition::Server)?;
        if store.is_locked() {
            if let Ok(pw) = std::env::var("GLB_VAULT_PASSWORD")
                && !pw.is_empty()
            {
                store.unlock_encryption(&pw)?;
            } else {
                bail!("備份資料庫已加密，請設定 GLB_VAULT_PASSWORD 環境變數");
            }
        }
        return glb_mcp::run_stdio_loop(&store);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // chromiumoxide warns about every CDP event it does not know, several per second.
                .unwrap_or_else(|_| "info,chromiumoxide=error".into()),
        )
        .init();

    validate_bind_auth(
        cli.bind,
        cli.auth_password.as_deref(),
        cli.allow_insecure_no_auth,
    )?;

    let data_root = cli
        .index_path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("./.glb-index"));
    let store = Arc::new(BackupStore::open(
        cli.backup_dir,
        cli.index_path,
        Edition::Server,
    )?);
    let collector = CollectorManager::new(cli.collector_dir.clone(), Arc::clone(&store));
    let accounts = AccountManager::new(
        data_root,
        Arc::clone(&store),
        Arc::clone(&collector),
        cli.collector_dir,
    )?;
    spawn_alert_observer(Arc::clone(&collector), AlertConfig::from_env());

    let accounts_for_exit = Arc::clone(&accounts);

    // Never as an argument: those can be seen by others.
    let session_token = std::env::var("GLB_SESSION_TOKEN")
        .ok()
        .filter(|token| !token.trim().is_empty());
    let for_a_phone = cli.phone_inbox.is_some();
    if for_a_phone && session_token.is_none() {
        bail!(
            "GLB_PHONE_INBOX needs GLB_SESSION_TOKEN: other apps of the phone can reach the port"
        );
    }
    let listener = listen(cli.bind).await?;
    info!(
        "Starting Glacier Line Backuper Server on http://{}",
        listener.local_addr()?
    );
    if for_a_phone {
        // The port is free to choose, and the app waits for this line.
        println!("GLB_LISTENING {}", listener.local_addr()?);
    }

    run_server_on(
        listener,
        ApiConfig {
            store,
            collector,
            accounts: Some(accounts),
            host: None,
            session_token,
            auth_password: cli.auth_password,
            loopback_host_guard: cli.bind.ip().is_loopback(),
            static_web_dir: Some(cli.web_dir),
            metrics_token: cli.metrics_token,
            phone_inbox: cli.phone_inbox,
        },
        shutdown_signal(accounts_for_exit, for_a_phone),
    )
    .await
}

/// Until whoever started this program is gone: its end of our input closes with it.
async fn input_closed(watched: bool) {
    if !watched {
        return std::future::pending().await;
    }
    let (over, ended) = tokio::sync::oneshot::channel();
    // (A thread of its own: a read that waits would keep the runtime from ending.)
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        let _ = over.send(());
    });
    let _ = ended.await;
}

/// Wait for Ctrl-C or `docker stop`, then save all LINE sessions and close headless browsers.
async fn shutdown_signal(accounts: Arc<AccountManager>, with_its_input: bool) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                () = input_closed(with_its_input) => {}
                _ = terminate.recv() => {}
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = input_closed(with_its_input) => {}
    }

    info!("Shutting down");
    accounts.shutdown_all().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_strong_password_for_non_loopback_binds() {
        let lo: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let lan: SocketAddr = "0.0.0.0:8080".parse().unwrap();

        // Loopback allows local passwordless convenience:
        assert!(validate_bind_auth(lo, None, false).is_ok());

        // Non-loopback without password must fail unless explicitly overridden:
        assert!(validate_bind_auth(lan, None, false).is_err());
        assert!(validate_bind_auth(lan, Some("   "), false).is_err());
        assert!(validate_bind_auth(lan, None, true).is_ok());

        // Non-loopback rejects placeholder & too-short passwords even with override flag:
        assert!(validate_bind_auth(lan, Some("change-this-strong-password"), false).is_err());
        assert!(validate_bind_auth(lan, Some("change-this-strong-password"), true).is_err());
        assert!(validate_bind_auth(lan, Some("short7!"), false).is_err());

        // Non-loopback accepts strong custom password:
        assert!(validate_bind_auth(lan, Some("Glacier#2026!Strong"), false).is_ok());
    }
}
