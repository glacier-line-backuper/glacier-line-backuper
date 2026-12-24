#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::{Duration as ChronoDuration, Local, NaiveTime, TimeZone};
use glb_api::{ApiConfig, AppUpdateCheckResult, HostControls, spawn_server};
use glb_collector_chrome::CollectorManager;
use glb_model::{CollectorPhase, Edition};
use glb_store::BackupStore;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{
    AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent,
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartExt};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::UpdaterExt;
use tracing::info;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedAppSettings {
    pub backup_dir: Option<String>,
}

/// Thread-safe in-memory log ring buffer + optional rolling file sink (`logs/glb.log`, <= 5 MB).
#[derive(Clone)]
struct RingLogBuffer {
    lines: Arc<Mutex<VecDeque<String>>>,
    log_file: Arc<Mutex<Option<fs::File>>>,
}

impl RingLogBuffer {
    fn new() -> Self {
        Self {
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(220))),
            log_file: Arc::new(Mutex::new(None)),
        }
    }

    fn attach_file(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        // Rotate if log file exceeds 5 MB on startup
        if let Ok(meta) = fs::metadata(path)
            && meta.len() > 5 * 1024 * 1024
        {
            let prev = path.with_extension("log.1");
            let _ = fs::rename(path, prev);
        }
        if let Ok(file) = OpenOptions::new().create(true).append(true).open(path) {
            *self.log_file.lock().unwrap() = Some(file);
        }
    }

    fn sanitized_recent_lines(&self) -> Vec<String> {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        let guard = self.lines.lock().unwrap();
        guard
            .iter()
            .map(|line| {
                if !home.is_empty() {
                    line.replace(&home, "~")
                } else {
                    line.clone()
                }
            })
            .collect()
    }
}

struct RingLogWriter {
    buf: RingLogBuffer,
}

impl Write for RingLogWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(data);
        if let Some(ref mut f) = *self.buf.log_file.lock().unwrap() {
            let _ = f.write_all(data);
        }
        let text = String::from_utf8_lossy(data);
        let mut guard = self.buf.lines.lock().unwrap();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if guard.len() >= 200 {
                guard.pop_front();
            }
            guard.push_back(trimmed.to_string());
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(ref mut f) = *self.buf.log_file.lock().unwrap() {
            let _ = f.flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RingLogBuffer {
    type Writer = RingLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RingLogWriter { buf: self.clone() }
    }
}

struct DesktopHostControls {
    app: AppHandle,
    settings_path: PathBuf,
    log_buffer: RingLogBuffer,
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

    fn pick_folder(&self) -> anyhow::Result<Option<PathBuf>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.app.dialog().file().pick_folder(move |picked| {
            let resolved = picked.and_then(|fp| fp.into_path().ok());
            let _ = tx.send(resolved);
        });
        Ok(rx.recv().ok().flatten())
    }

    fn check_app_update(&self) -> anyhow::Result<AppUpdateCheckResult> {
        let Ok(updater) = self.app.updater() else {
            return Ok(AppUpdateCheckResult {
                supported: true,
                configured: false,
                update_available: false,
                latest_version: None,
                release_notes: None,
            });
        };

        let checked = tauri::async_runtime::block_on(async move { updater.check().await });
        match checked {
            Ok(Some(upd)) => Ok(AppUpdateCheckResult {
                supported: true,
                configured: true,
                update_available: true,
                latest_version: Some(upd.version.clone()),
                release_notes: upd.body.clone(),
            }),
            Ok(None) => Ok(AppUpdateCheckResult {
                supported: true,
                configured: true,
                update_available: false,
                latest_version: None,
                release_notes: None,
            }),
            Err(_) => Ok(AppUpdateCheckResult {
                supported: true,
                configured: false,
                update_available: false,
                latest_version: None,
                release_notes: None,
            }),
        }
    }

    fn set_persisted_backup_dir(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = self.settings_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let settings = PersistedAppSettings {
            backup_dir: Some(path.display().to_string()),
        };
        fs::write(
            &self.settings_path,
            serde_json::to_string_pretty(&settings)?,
        )?;
        Ok(())
    }

    fn recent_logs(&self) -> Vec<String> {
        self.log_buffer.sanitized_recent_lines()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayBadgeColor {
    Green, // LoggedIn & active
    Blue,  // Syncing / Provisioning
    Amber, // Paused / WaitingForQr / WaitingForPin / SessionExpired / Stopped
    Red,   // Error
}

/// Render a crisp 32x32 RGBA tray icon (ice-blue Glacier crystal tile + colored status dot).
fn build_tray_status_icon(badge: TrayBadgeColor) -> Image<'static> {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let dot_rgb: [u8; 3] = match badge {
        TrayBadgeColor::Green => [34, 197, 94],  // #22c55e
        TrayBadgeColor::Blue => [56, 189, 248],  // #38bdf8
        TrayBadgeColor::Amber => [245, 158, 11], // #f59e0b
        TrayBadgeColor::Red => [239, 68, 68],    // #ef4444
    };

    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Status indicator dot in bottom-right corner (center 24.5, 24.5, radius 6.2)
            let dx_dot = fx - 24.5;
            let dy_dot = fy - 24.5;
            let dist_dot = (dx_dot * dx_dot + dy_dot * dy_dot).sqrt();
            if dist_dot <= 5.4 {
                rgba[idx] = dot_rgb[0];
                rgba[idx + 1] = dot_rgb[1];
                rgba[idx + 2] = dot_rgb[2];
                rgba[idx + 3] = 255;
                continue;
            } else if dist_dot <= 6.8 {
                // Dark halo border around status dot for legibility on both light & dark menu bars
                rgba[idx] = 15;
                rgba[idx + 1] = 23;
                rgba[idx + 2] = 42;
                rgba[idx + 3] = 240;
                continue;
            }

            // Rounded square Glacier tile (4..27, corner radius 6)
            let cx = fx.clamp(9.0, 22.0);
            let cy = fy.clamp(9.0, 22.0);
            let dist_box = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            if dist_box <= 6.0 {
                // Crisp snowflake cross / diamond inside the Glacier tile
                let gx = (fx - 15.5).abs();
                let gy = (fy - 15.5).abs();
                let on_snowflake = (gx <= 1.2 && gy <= 6.5)
                    || (gy <= 1.2 && gx <= 6.5)
                    || ((gx - gy).abs() <= 1.15 && gx <= 4.6);
                if on_snowflake {
                    rgba[idx] = 255;
                    rgba[idx + 1] = 255;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = 255;
                } else {
                    rgba[idx] = 14;
                    rgba[idx + 1] = 116;
                    rgba[idx + 2] = 144;
                    rgba[idx + 3] = 235;
                }
            }
        }
    }

    Image::new_owned(rgba, size as u32, size as u32)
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
    let log_buffer = RingLogBuffer::new();
    let log_buffer_for_setup = log_buffer.clone();

    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(log_buffer)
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
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(move |app| {
            let app_data_dir = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| PathBuf::from(".glb-index"));
            log_buffer_for_setup.attach_file(&app_data_dir.join("logs").join("glb.log"));

            let settings_path = app_data_dir.join("app_settings.json");
            let persisted_backup_dir = fs::read_to_string(&settings_path)
                .ok()
                .and_then(|s| serde_json::from_str::<PersistedAppSettings>(&s).ok())
                .and_then(|cfg| cfg.backup_dir)
                .filter(|p| !p.trim().is_empty())
                .map(PathBuf::from);

            let default_backup_dir = app
                .path()
                .document_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("GLB");
            let backup_dir = persisted_backup_dir.unwrap_or(default_backup_dir);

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
                settings_path,
                log_buffer: log_buffer_for_setup.clone(),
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

            // Build system tray / menu bar icon with quick pause controls
            let sync_item = MenuItem::with_id(app, "sync", "立即備份", true, None::<&str>)?;
            let pause_1h_item =
                MenuItem::with_id(app, "pause_1h", "暫停備份 1 小時", true, None::<&str>)?;
            let pause_tom_item = MenuItem::with_id(
                app,
                "pause_tomorrow",
                "暫停直到明天上午 9:00",
                true,
                None::<&str>,
            )?;
            let resume_item =
                MenuItem::with_id(app, "resume", "恢復自動備份", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let open_item = MenuItem::with_id(app, "open", "開啟 Glacier", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "結束 Glacier", true, None::<&str>)?;
            let tray_menu = Menu::with_items(
                app,
                &[
                    &sync_item,
                    &pause_1h_item,
                    &pause_tom_item,
                    &resume_item,
                    &sep1,
                    &open_item,
                    &quit_item,
                ],
            )?;

            let collector_for_menu = Arc::clone(&collector);
            let tray_builder = TrayIconBuilder::with_id("glb-tray")
                .icon(build_tray_status_icon(TrayBadgeColor::Amber))
                .menu(&tray_menu)
                .tooltip("Glacier for LINE")
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "sync" => {
                        let c = Arc::clone(&collector_for_menu);
                        tauri::async_runtime::spawn(async move {
                            let _ = c.run_sync_now().await;
                        });
                    }
                    "pause_1h" => {
                        let until = (Local::now() + ChronoDuration::hours(1)).fixed_offset();
                        let _ = collector_for_menu.set_paused_until(Some(until));
                    }
                    "pause_tomorrow" => {
                        let now = Local::now();
                        let tomorrow = (now + ChronoDuration::days(1)).date_naive();
                        let morning = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
                        let target = Local
                            .from_local_datetime(&tomorrow.and_time(morning))
                            .single()
                            .unwrap_or_else(|| now + ChronoDuration::hours(16));
                        let _ = collector_for_menu.set_paused_until(Some(target.fixed_offset()));
                    }
                    "resume" => {
                        let _ = collector_for_menu.set_paused_until(None);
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

            let _tray = tray_builder.build(app)?;

            // Background observer: update colored tray badge, tooltip & OS notifications
            let app_for_obs = app.handle().clone();
            let collector_for_obs = Arc::clone(&collector);
            tauri::async_runtime::spawn(async move {
                let mut prev_phase = CollectorPhase::Stopped;
                let mut prev_badge = TrayBadgeColor::Amber;
                let mut prev_paused = false;
                let mut tick = tokio::time::interval(Duration::from_secs(3));
                loop {
                    tick.tick().await;
                    let st = collector_for_obs.status();
                    let is_paused = st
                        .config
                        .paused_until
                        .is_some_and(|u| Local::now().fixed_offset() < u);

                    let badge = match st.phase {
                        CollectorPhase::Error => TrayBadgeColor::Red,
                        CollectorPhase::Syncing | CollectorPhase::Provisioning => {
                            TrayBadgeColor::Blue
                        }
                        CollectorPhase::LoggedIn if !is_paused => TrayBadgeColor::Green,
                        _ => TrayBadgeColor::Amber,
                    };

                    if st.phase != prev_phase || badge != prev_badge || is_paused != prev_paused {
                        let tooltip = if is_paused && st.phase == CollectorPhase::LoggedIn {
                            "Glacier for LINE — 已暫停自動排程"
                        } else {
                            match st.phase {
                                CollectorPhase::LoggedIn => "Glacier for LINE — 已連線（待命中）",
                                CollectorPhase::Syncing => "Glacier for LINE — 正在備份中...",
                                CollectorPhase::Provisioning => {
                                    "Glacier for LINE — 正在初始化備份引擎..."
                                }
                                CollectorPhase::WaitingForQr => "Glacier for LINE — 等待掃碼登入",
                                CollectorPhase::WaitingForPin => {
                                    "Glacier for LINE — 請輸入手機認證碼"
                                }
                                CollectorPhase::SessionExpired => {
                                    "Glacier for LINE — LINE 已登出，請重新登入"
                                }
                                CollectorPhase::Error => "Glacier for LINE — 備份發生異常",
                                CollectorPhase::Stopped => "Glacier for LINE — 尚未啟動自動備份",
                            }
                        };

                        if let Some(tray) = app_for_obs.tray_by_id("glb-tray") {
                            let _ = tray.set_tooltip(Some(tooltip));
                            let _ = tray.set_icon(Some(build_tray_status_icon(badge)));
                        }

                        if st.phase != prev_phase {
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
                        }

                        prev_phase = st.phase;
                        prev_badge = badge;
                        prev_paused = is_paused;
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
