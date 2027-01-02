#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
mod logging;
mod tray;
mod tray_icon;

use anyhow::{Context, Result};
use glb_api::{AccountManager, ApiConfig, spawn_server};
use glb_collector_chrome::CollectorManager;
use glb_model::Edition;
use glb_store::BackupStore;
use host::DesktopHostControls;
use logging::RingLogBuffer;
use rand::Rng;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tracing::{error, info};

/// Needed by the exit handler, which runs outside of `setup`.
pub(crate) static ACCOUNTS: OnceLock<Arc<AccountManager>> = OnceLock::new();

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        if let Err(err) = run_mcp_stdio(&args) {
            eprintln!("glb-desktop --mcp error: {err:#}");
            std::process::exit(1);
        }
        return;
    }

    let log_buffer = RingLogBuffer::new();
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(log_buffer.clone())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // chromiumoxide warns about every CDP event it does not know, several per second.
                .unwrap_or_else(|_| "info,chromiumoxide=error".into()),
        )
        .init();

    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(tauri::menu::Menu::default);

    let app = builder
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(move |app| {
            start_when_backup_folder_is_reachable(app.handle(), log_buffer);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Glacier Line Backuper desktop application");

    app.run(|app, event| match event {
        RunEvent::Exit => {
            if let Some(accounts) = ACCOUNTS.get() {
                tauri::async_runtime::block_on(accounts.shutdown_all());
            }
        }
        // The last window closing is not the end: the app lives on in the tray. Quitting from
        // the tray menu asks with an exit code and goes through.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // A click on the Dock icon while no window is open.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => focus_main_window(app),
        _ => {
            let _ = app;
        }
    });
}

/// How long the backup folder may take to answer before the user is told what is being waited for.
const FOLDER_ACCESS_GRACE: Duration = Duration::from_millis(1500);
const WAITING_WINDOW: &str = "waiting";
const MAIN_WINDOW: &str = "main";
/// Where the API listens and the token for it: what every new main window is told.
static BOOTSTRAP: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();

/// Start the app once the backup folder can be read.
///
/// Reading it can block for as long as the operating system shows a permission prompt (macOS
/// asks again after an update of an app that is not signed with a developer certificate), or
/// while a network drive does not answer. Blocking the main thread on that would leave the app
/// without any window, so the folder is tried on another thread and, if it takes long, a small
/// window explains what is going on until it answers.
fn start_when_backup_folder_is_reachable(app: &AppHandle, log_buffer: RingLogBuffer) {
    let app_data_dir = app
        .path()
        .app_local_data_dir()
        .unwrap_or_else(|_| PathBuf::from(".glb-index"));
    log_buffer.attach_file(&app_data_dir.join("logs").join("glb.log"));
    let settings_path = app_data_dir.join("app_settings.json");
    let backup_dir = host::load_backup_dir(&settings_path).unwrap_or_else(|| {
        app.path()
            .document_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("GLB")
    });

    let (answered_tx, answered_rx) = mpsc::channel();
    let probe_dir = backup_dir.clone();
    std::thread::spawn(move || {
        // Whether it succeeds does not matter here; opening the backup reports errors properly.
        let _ = std::fs::read_dir(&probe_dir).map(|mut entries| entries.next().is_some());
        let _ = answered_tx.send(());
    });

    let startup = Startup {
        app_data_dir,
        settings_path,
        backup_dir,
        log_buffer,
    };
    if answered_rx.recv_timeout(FOLDER_ACCESS_GRACE).is_ok() {
        finish_startup(app, startup);
        return;
    }

    info!(
        "Backup folder {} does not answer yet; waiting for it",
        startup.backup_dir.display()
    );
    let waiting =
        WebviewWindowBuilder::new(app, WAITING_WINDOW, WebviewUrl::App("waiting.html".into()))
            .title("Glacier Line Backuper")
            .inner_size(520.0, 250.0)
            .resizable(false)
            .center()
            .build();
    if let Err(err) = &waiting {
        error!("Could not show the waiting window: {err}");
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        let _ = answered_rx.recv();
        let on_main = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if let Some(window) = on_main.get_webview_window(WAITING_WINDOW) {
                let _ = window.destroy();
            }
            finish_startup(&on_main, startup);
        });
    });
}

struct Startup {
    app_data_dir: PathBuf,
    settings_path: PathBuf,
    backup_dir: PathBuf,
    log_buffer: RingLogBuffer,
}

fn finish_startup(app: &AppHandle, startup: Startup) {
    if let Err(err) = start(app, startup) {
        // Typically an external backup drive that is not connected, or access that was refused.
        // Falling back to another folder would split the backup, so let the user fix the cause.
        error!("Startup failed: {err:#}");
        let handle = app.clone();
        app.dialog()
            .message(format!("{err:#}"))
            .title("Glacier Line Backuper 無法啟動")
            .kind(MessageDialogKind::Error)
            .show(move |_| handle.exit(1));
    }
}

/// Open the backup, start the API with a fresh token, and show window and tray icon.
fn start(app: &AppHandle, startup: Startup) -> Result<()> {
    let Startup {
        app_data_dir,
        settings_path,
        backup_dir,
        log_buffer,
    } = startup;
    info!("Opening BackupStore at {}", backup_dir.display());
    let store = BackupStore::open(
        backup_dir.clone(),
        app_data_dir.join("index.db"),
        Edition::Desktop,
    )
    .with_context(|| {
        format!(
            "無法開啟備份資料夾 {}。若位於外接硬碟，請確認已連接；若系統曾詢問是否允許存取而被拒絕，請到「系統設定 → 隱私權與安全性 → 檔案與檔案夾」允許 Glacier Line Backuper，然後重新開啟",
            backup_dir.display()
        )
    })?;
    let store = Arc::new(store);

    let token = generate_session_token();
    let host_controls = Arc::new(DesktopHostControls {
        app: app.clone(),
        settings_path,
        log_buffer,
    });
    let collector_dir = app_data_dir.join("collector");
    let (api_addr, accounts) = tauri::async_runtime::block_on(async {
        let collector = CollectorManager::new(collector_dir.clone(), Arc::clone(&store));
        let accounts = AccountManager::new(
            app_data_dir.clone(),
            Arc::clone(&store),
            Arc::clone(&collector),
            collector_dir,
        )?;
        let config = ApiConfig {
            store,
            collector,
            accounts: Some(Arc::clone(&accounts)),
            host: Some(host_controls),
            session_token: Some(token.clone()),
            auth_password: None,
            loopback_host_guard: true,
            static_web_dir: None,
            metrics_token: None,
            phone_inbox: None,
        };
        let addr = spawn_server(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), config).await?;
        Ok::<_, anyhow::Error>((addr, accounts))
    })?;
    let _ = ACCOUNTS.set(Arc::clone(&accounts));

    let bootstrap = serde_json::json!({
        "apiBaseUrl": format!("http://{api_addr}"),
        "token": token,
    });
    let _ = BOOTSTRAP.set(bootstrap);
    create_main_window(app)?;
    tray::create(app, &accounts)?;
    Ok(())
}

/// Closing the window really closes it: the web view and its processes, more than a hundred
/// megabytes, are given back while the app goes on backing up from the tray. Opening it again
/// builds a new one.
fn create_main_window(app: &AppHandle) -> tauri::Result<()> {
    let Some(bootstrap) = BOOTSTRAP.get() else {
        return Ok(());
    };
    WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Glacier Line Backuper")
        .inner_size(1120.0, 760.0)
        .min_inner_size(860.0, 560.0)
        .initialization_script(format!("window.__GLB_BOOTSTRAP__ = {bootstrap};"))
        .build()?;
    Ok(())
}

pub(crate) fn focus_main_window(app: &AppHandle) {
    match app.get_webview_window(MAIN_WINDOW) {
        Some(window) => {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        None => {
            // Not from here: this runs inside an event of the main thread (a tray click, a
            // second launch, a click on the Dock), and on Windows a web view built there waits
            // for that very thread and never appears.
            let app = app.clone();
            std::thread::spawn(move || {
                // Two clicks in a row must not build two windows.
                static BUILDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _one_at_a_time = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                    let _ = window.set_focus();
                    return;
                }
                if let Err(err) = create_main_window(&app) {
                    error!("Could not open the main window: {err}");
                }
            });
        }
    }
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn default_app_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("app.glacier.linebackuper");
    }
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("app.glacier.linebackuper");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("app.glacier.linebackuper");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("app.glacier.linebackuper");
        }
    }
    PathBuf::from(".glb-index")
}

fn run_mcp_stdio(args: &[String]) -> Result<()> {
    let app_data_dir = default_app_data_dir();
    if !glb_api::is_mcp_enabled_in_dir(&app_data_dir) {
        anyhow::bail!(
            "本機 MCP Server 目前為關閉狀態。請先開啟 Glacier Line Backuper →「設定」→ 勾選「啟用本機 MCP Server」"
        );
    }
    let explicit_backup_dir = args
        .windows(2)
        .find(|w| w[0] == "--backup-dir")
        .map(|w| PathBuf::from(&w[1]));
    let default_backup = host::load_backup_dir(&app_data_dir.join("app_settings.json"))
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("Documents")
                .join("GLB")
        });
    let backup_dir = explicit_backup_dir.unwrap_or_else(|| default_backup.clone());
    let index_path = if backup_dir == default_backup {
        app_data_dir.join("index.db")
    } else {
        app_data_dir.join("mcp_index.db")
    };
    let store = BackupStore::open(backup_dir, index_path, Edition::Desktop)?;
    if store.is_locked() {
        if let Ok(pw) = std::env::var("GLB_VAULT_PASSWORD")
            && !pw.is_empty()
        {
            store.unlock_encryption(&pw)?;
        } else {
            anyhow::bail!(
                "備份資料庫已加密，請於 MCP 設定之 env 加入 GLB_VAULT_PASSWORD 以供唯讀解鎖"
            );
        }
    }
    glb_mcp::run_stdio_loop(&store)
}
