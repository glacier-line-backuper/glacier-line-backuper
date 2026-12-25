//! System tray / menu bar icon, its menu and status notifications.

use crate::focus_main_window;
use crate::tray_icon::{TrayBadgeColor, build_tray_status_icon};
use chrono::Local;
use glb_collector_chrome::CollectorManager;
use glb_model::{CollectorPhase, CollectorStatus, PauseMode};
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle};
use tauri_plugin_notification::NotificationExt;
use tracing::warn;

const TRAY_ID: &str = "glb-tray";

pub fn create(app: &App, collector: &Arc<CollectorManager>) -> tauri::Result<()> {
    let item = |id: &str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("sync", "立即備份")?,
            &item("pause_1h", "暫停備份 1 小時")?,
            &item("pause_tomorrow", "暫停直到明天上午 9:00")?,
            &item("resume", "恢復自動備份")?,
            &PredefinedMenuItem::separator(app)?,
            &item("open", "開啟 Glacier")?,
            &item("quit", "結束 Glacier")?,
        ],
    )?;

    let collector_for_menu = Arc::clone(collector);
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(build_tray_status_icon(TrayBadgeColor::Amber))
        .menu(&menu)
        .tooltip("Glacier for LINE")
        .on_menu_event(move |app, event| {
            on_menu_event(app, &collector_for_menu, event.id.as_ref());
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
        })
        .build(app)?;

    tauri::async_runtime::spawn(observe_status(app.handle().clone(), Arc::clone(collector)));
    Ok(())
}

fn on_menu_event(app: &AppHandle, collector: &Arc<CollectorManager>, id: &str) {
    let pause = |mode: PauseMode| {
        if let Err(err) = collector.set_paused_until(mode.until(Local::now())) {
            warn!("Failed to change backup pause: {err:#}");
        }
    };
    match id {
        "sync" => {
            let collector = Arc::clone(collector);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = collector.run_sync_now().await {
                    warn!("Manual sync failed: {err:#}");
                    notify(&app, "Glacier for LINE：備份失敗", &format!("{err:#}"));
                }
            });
        }
        "pause_1h" => pause(PauseMode::OneHour),
        "pause_tomorrow" => pause(PauseMode::Tomorrow),
        "resume" => pause(PauseMode::Resume),
        "open" => focus_main_window(app),
        // The LINE session is saved when the event loop exits.
        "quit" => app.exit(0),
        _ => {}
    }
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    if let Err(err) = app.notification().builder().title(title).body(body).show() {
        warn!("Failed to show notification: {err}");
    }
}

fn is_paused(status: &CollectorStatus) -> bool {
    status
        .config
        .paused_until
        .is_some_and(|until| Local::now().fixed_offset() < until)
}

fn badge_color(phase: CollectorPhase, paused: bool) -> TrayBadgeColor {
    match phase {
        CollectorPhase::Error => TrayBadgeColor::Red,
        CollectorPhase::Syncing | CollectorPhase::Provisioning => TrayBadgeColor::Blue,
        CollectorPhase::LoggedIn if !paused => TrayBadgeColor::Green,
        _ => TrayBadgeColor::Amber,
    }
}

fn status_text(phase: CollectorPhase, paused: bool) -> &'static str {
    match phase {
        CollectorPhase::LoggedIn if paused => "已暫停自動排程",
        CollectorPhase::LoggedIn => "已連線（待命中）",
        CollectorPhase::Syncing => "正在備份中...",
        CollectorPhase::Provisioning => "正在初始化備份引擎...",
        CollectorPhase::WaitingForQr => "等待掃碼登入",
        CollectorPhase::WaitingForPin => "請輸入手機認證碼",
        CollectorPhase::SessionExpired => "LINE 已登出，請重新登入",
        CollectorPhase::Error => "備份發生異常",
        CollectorPhase::Stopped => "尚未啟動自動備份",
    }
}

/// Keep icon and tooltip up to date and notify when the user has to act.
async fn observe_status(app: AppHandle, collector: Arc<CollectorManager>) {
    let mut previous = (CollectorPhase::Stopped, false);
    let mut tick = tokio::time::interval(Duration::from_secs(3));
    loop {
        tick.tick().await;
        let status = collector.status();
        let current = (status.phase, is_paused(&status));
        if current == previous {
            continue;
        }
        let phase_changed = current.0 != previous.0;
        previous = current;

        let (phase, paused) = current;
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let tooltip = format!("Glacier for LINE — {}", status_text(phase, paused));
            let _ = tray.set_tooltip(Some(tooltip));
            let _ = tray.set_icon(Some(build_tray_status_icon(badge_color(phase, paused))));
        }
        if !phase_changed {
            continue;
        }
        if phase == CollectorPhase::SessionExpired {
            notify(
                &app,
                "Glacier for LINE：需要重新登入",
                "LINE 工作階段已登出，請開啟 Glacier 重新掃碼以繼續自動備份。",
            );
        } else if phase == CollectorPhase::Error
            && let Some(message) = &status.error_message
        {
            notify(&app, "Glacier for LINE：備份異常", message);
        }
    }
}
