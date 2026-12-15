#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use glb_api::{ApiConfig, spawn_server};
use glb_collector_chrome::CollectorManager;
use glb_model::Edition;
use glb_store::BackupStore;
use rand::Rng;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{
    Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tracing::info;

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    tauri::Builder::default()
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

            let (bound_addr, collector_for_exit) = tauri::async_runtime::block_on(async move {
                let collector = CollectorManager::new(collector_dir, Arc::clone(&store_for_api));
                let addr = spawn_server(
                    bind_addr,
                    ApiConfig {
                        store: store_for_api,
                        collector: Arc::clone(&collector),
                        session_token: Some(token_for_api),
                        loopback_host_guard: true,
                        static_web_dir: None,
                    },
                )
                .await?;
                Ok::<_, anyhow::Error>((addr, collector))
            })?;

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

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&tray_menu)
                .tooltip("Glacier for LINE")
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "sync" => {
                        let c = Arc::clone(&collector_for_exit);
                        tauri::async_runtime::spawn(async move {
                            let _ = c.run_sync_now().await;
                        });
                    }
                    "open" => {
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => {
                        let c = Arc::clone(&collector_for_exit);
                        tauri::async_runtime::block_on(async move {
                            let _ = c.logout_and_stop().await;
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
                        && let Some(w) = tray.app_handle().get_webview_window("main")
                    {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                });

            if let Some(default_icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(default_icon);
            }
            let _tray = tray_builder.build(app)?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Glacier desktop application");
}
