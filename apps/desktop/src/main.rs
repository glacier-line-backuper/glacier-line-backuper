#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use glb_api::{ApiConfig, HostControls, spawn_server};
use glb_collector_chrome::CollectorManager;
use glb_model::{CollectorPhase, Edition};
use glb_store::BackupStore;
use rand::Rng;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::{
    AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartExt};
use tauri_plugin_notification::NotificationExt;
use tracing::info;

struct DesktopHostControls {
    app: AppHandle,
}

impl HostControls for DesktopHostControls {
    fn get_autostart(&self) -> anyhow::Result<bool> {
        self.app
            .autolaunch()
            .is_enabled()
            .map_err(|e| anyhow::anyhow!("Failed to query autostart: {e}"))
    }

    fn set_autostart(&self, enabled: bool) -> anyhow::Result<()> {
        let mgr = self.app.autolaunch();
        if enabled {
            mgr.enable()
                .map_err(|e| anyhow::anyhow!("Failed to enable autostart: {e}"))
        } else {
            mgr.disable()
                .map_err(|e| anyhow::anyhow!("Failed to disable autostart: {e}"))
        }
    }

    fn save_to_downloads(&self, filename: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
        let downloads_dir = self
            .app
            .path()
            .download_dir()
            .or_else(|_| self.app.path().document_dir())
            .unwrap_or_else(|_| PathBuf::from("."));
        fs::create_dir_all(&downloads_dir)?;

        let safe_name: String = filename
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
                _ => c,
            })
            .collect();
        let safe_name = if safe_name.trim().is_empty() {
            "download.bin".to_string()
        } else {
            safe_name.trim().to_string()
        };

        let dest = unique_dest_path(&downloads_dir, &safe_name);
        fs::write(&dest, bytes)?;
        Ok(dest)
    }
}

fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    let initial = dir.join(filename);
    if !initial.exists() {
        return initial;
    }
    let p = Path::new(filename);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| filename.to_string());
    let ext = p.extension().map(|e| e.to_string_lossy().to_string());

    for n in 1..10_000 {
        let candidate_name = match &ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    initial
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn focus_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    static GLOBAL_COLLECTOR: OnceLock<Arc<CollectorManager>> = OnceLock::new();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let backup_dir = app
                .path()
                .document_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("GLB");

            let app_data_dir = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| PathBuf::from(".glb-index"));
            let index_path = app_data_dir.join("index.db");
            let collector_dir = app_data_dir.join("collector");

            info!("Opening BackupStore at {}", backup_dir.display());
            let store = Arc::new(BackupStore::open(
                backup_dir,
                index_path,
                Edition::Desktop,
            )?);

            let token = generate_session_token();
            let bind_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
            let token_for_api = token.clone();
            let store_for_api = Arc::clone(&store);
            let host_controls: Arc<dyn HostControls> = Arc::new(DesktopHostControls {
                app: app.handle().clone(),
            });

            let (bound_addr, collector) = tauri::async_runtime::block_on(async move {
                let collector = CollectorManager::new(collector_dir, Arc::clone(&store_for_api));
                let addr = spawn_server(
                    bind_addr,
                    ApiConfig {
                        store: store_for_api,
                        collector: Arc::clone(&collector),
                        host: Some(host_controls),
                        session_token: Some(token_for_api),
                        auth_password: None,
                        loopback_host_guard: true,
                        static_web_dir: None,
                    },
                )
                .await?;
                Ok::<_, anyhow::Error>((addr, collector))
            })?;

            let _ = GLOBAL_COLLECTOR.set(Arc::clone(&collector));

            let bootstrap_payload = serde_json::json!({
                "apiBaseUrl": format!("http://127.0.0.1:{}", bound_addr.port()),
                "token": token,
            });
            let init_js = format!("window.__GLB_BOOTSTRAP__ = {bootstrap_payload};");

            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Glacier for LINE")
                .inner_size(1120.0, 760.0)
                .min_inner_size(860.0, 560.0)
                .initialization_script(&init_js)
                .build()?;

            // Hide window to system tray / menu bar on close button instead of terminating
            let win_for_close = win.clone();
            win.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = win_for_close.hide();
                }
            });

            // Build system tray / menu bar icon
            let sync_item = MenuItem::with_id(app, "sync", "立即備份", true, None::<&str>)?;
            let open_item = MenuItem::with_id(app, "open", "開啟 Glacier", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "結束 Glacier", true, None::<&str>)?;
            let tray_menu = Menu::with_items(app, &[&sync_item, &open_item, &quit_item])?;

            let collector_for_menu = Arc::clone(&collector);
            let mut tray_builder = TrayIconBuilder::with_id("glb-tray")
                .menu(&tray_menu)
                .tooltip("Glacier for LINE")
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "sync" => {
                        let c = Arc::clone(&collector_for_menu);
                        tauri::async_runtime::spawn(async move {
                            let _ = c.run_sync_now().await;
                        });
                    }
                    "open" => {
                        focus_main_window(app_handle);
                    }
                    "quit" => {
                        let c = Arc::clone(&collector_for_menu);
                        tauri::async_runtime::block_on(async move {
                            let _ = c.shutdown_preserve_session().await;
                        });
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        focus_main_window(tray.app_handle());
                    }
                });

            if let Some(default_icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(default_icon);
            }
            let _tray = tray_builder.build(app)?;

            // Background observer: update tray tooltip & send native OS notification only when
            // user action is required (session expired or collector error).
            let app_for_obs = app.handle().clone();
            let collector_for_obs = Arc::clone(&collector);
            tauri::async_runtime::spawn(async move {
                let mut prev_phase = CollectorPhase::Stopped;
                let mut tick = tokio::time::interval(Duration::from_secs(3));
                loop {
                    tick.tick().await;
                    let st = collector_for_obs.status();
                    if st.phase != prev_phase {
                        let tooltip = match st.phase {
                            CollectorPhase::LoggedIn => "Glacier for LINE — 已連線（待命中）",
                            CollectorPhase::Syncing => "Glacier for LINE — 正在備份中...",
                            CollectorPhase::WaitingForQr => "Glacier for LINE — 等待掃碼登入",
                            CollectorPhase::WaitingForPin => "Glacier for LINE — 請輸入手機認證碼",
                            CollectorPhase::SessionExpired => {
                                "Glacier for LINE — LINE 已登出，請重新登入"
                            }
                            CollectorPhase::Error => "Glacier for LINE — 備份發生異常",
                            _ => "Glacier for LINE",
                        };
                        if let Some(tray) = app_for_obs.tray_by_id("glb-tray") {
                            let _ = tray.set_tooltip(Some(tooltip));
                        }

                        if st.phase == CollectorPhase::SessionExpired {
                            let _ = app_for_obs
                                .notification()
                                .builder()
                                .title("Glacier for LINE：需要重新登入")
                                .body("LINE 工作階段已登出，請開啟 Glacier 重新掃碼以繼續自動備份。")
                                .show();
                        } else if st.phase == CollectorPhase::Error
                            && let Some(ref msg) = st.error_message
                        {
                            let _ = app_for_obs
                                .notification()
                                .builder()
                                .title("Glacier for LINE：備份異常")
                                .body(msg)
                                .show();
                        }

                        prev_phase = st.phase;
                    }
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Glacier desktop application");

    app.run(|_app_handle, event| {
        if let RunEvent::Exit = event
            && let Some(c) = GLOBAL_COLLECTOR.get()
        {
            let c = Arc::clone(c);
            tauri::async_runtime::block_on(async move {
                let _ = c.shutdown_preserve_session().await;
            });
        }
    });
}
