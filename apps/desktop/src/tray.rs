//! System tray / menu bar icon, its menu and status notifications.

use crate::focus_main_window;
use crate::tray_icon::{TrayBadgeColor, build_tray_status_icon};
use chrono::Local;
use glb_api::AccountManager;
use glb_model::{CollectorPhase, CollectorStatus, PauseMode};
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri_plugin_notification::NotificationExt;
use tracing::warn;

const TRAY_ID: &str = "glb-tray";

pub fn create(app: &AppHandle, accounts: &Arc<AccountManager>) -> tauri::Result<()> {
    let item = |id: &str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("sync", "立即備份")?,
            &item("pause_1h", "暫停備份 1 小時")?,
            &item("pause_tomorrow", "暫停直到明天上午 9:00")?,
            &item("resume", "恢復自動備份")?,
            &PredefinedMenuItem::separator(app)?,
            &item("open", "開啟 Glacier Line Backuper")?,
            &item("quit", "結束 Glacier Line Backuper")?,
        ],
    )?;

    let accounts_for_menu = Arc::clone(accounts);
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(build_tray_status_icon(TrayBadgeColor::Amber))
        .menu(&menu)
        .tooltip("Glacier Line Backuper")
        .on_menu_event(move |app, event| {
            on_menu_event(app, &accounts_for_menu, event.id.as_ref());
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

    tauri::async_runtime::spawn(observe_status(app.clone(), Arc::clone(accounts)));
    Ok(())
}

fn on_menu_event(app: &AppHandle, accounts: &Arc<AccountManager>, id: &str) {
    let collector = accounts.active_collector();
    let pause = |mode: PauseMode| {
        if let Err(err) = collector.set_paused_until(mode.until(Local::now())) {
            warn!("Failed to change backup pause: {err:#}");
        }
    };
    match id {
        "sync" => {
            let collector = Arc::clone(&collector);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = collector.run_sync_now().await {
                    warn!("Manual sync failed: {err:#}");
                    notify(&app, "Glacier Line Backuper：備份失敗", &format!("{err:#}"));
                }
            });
        }
        "pause_1h" => pause(PauseMode::OneHour),
        "pause_tomorrow" => pause(PauseMode::Tomorrow),
        "resume" => pause(PauseMode::Resume),
        "open" => focus_main_window(app),
        // All LINE sessions are saved when the event loop exits.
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
async fn observe_status(app: AppHandle, accounts: Arc<AccountManager>) {
    let mut previous = (String::new(), CollectorPhase::Stopped, false);
    let mut tick = tokio::time::interval(Duration::from_secs(3));
    loop {
        tick.tick().await;
        let acct_id = accounts.active_account_id();
        let status = accounts.active_collector().status();
        let current = (acct_id, status.phase, is_paused(&status));
        if current == previous {
            continue;
        }
        let phase_changed = current.0 == previous.0 && current.1 != previous.1;
        previous = current.clone();

        let (_, phase, paused) = current;
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let tooltip = format!("Glacier Line Backuper — {}", status_text(phase, paused));
            let _ = tray.set_tooltip(Some(tooltip));
            let _ = tray.set_icon(Some(build_tray_status_icon(badge_color(phase, paused))));
        }
        if !phase_changed {
            continue;
        }
        if phase == CollectorPhase::SessionExpired {
            notify(
                &app,
                "Glacier Line Backuper：需要重新登入",
                "LINE 工作階段已登出，請開啟 Glacier Line Backuper 重新掃碼以繼續自動備份。同一帳號若在別處以 Chrome 版 LINE 登入，會把這裡擠下線。",
            );
        } else if phase == CollectorPhase::Error
            && let Some(message) = &status.error_message
        {
            notify(&app, "Glacier Line Backuper：備份異常", message);
        }
    }
}
