//! Application status, maintenance and host integration.

use super::SaveToDownloadsResponse;
use super::collector::RulePackMeta;
use crate::error::ApiError;
use crate::{AppState, AppUpdateCheckResult};
use anyhow::{Context, Result};
use axum::Json;
use axum::extract::State;
use chrono::Local;
use glb_model::{
    BackupGap, Capabilities, CollectorPhase, Edition, IntegrityReport, KeptCounts, SystemStatus,
};
use glb_store::{BackupStore, available_disk_bytes, is_cloud_synced_path};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) async fn capabilities(State(state): State<AppState>) -> Json<Capabilities> {
    let edition = state.store().edition();
    let mut collectors = vec![
        "txt-import".to_string(),
        "chrome-ext".to_string(),
        "line-app".to_string(),
    ];
    if edition == Edition::Server {
        collectors.push("bot".to_string());
    }
    Json(Capabilities {
        app_name: "Glacier Line Backuper".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        edition,
        collectors,
        multi_account: true,
        ai_enabled: state.accounts.mcp_enabled(),
    })
}

fn system_status(store: &BackupStore) -> Result<SystemStatus> {
    let dir = store.backup_dir();
    let locked = store.is_locked();
    let (chat_count, message_count) = if locked { (0, 0) } else { store.stats()? };
    let (image_count, video_count, file_count, sticker_count) = if locked {
        (0, 0, 0, 0)
    } else {
        store.media_type_counts().unwrap_or((0, 0, 0, 0))
    };
    let kept = if locked {
        KeptCounts::default()
    } else {
        store.keepsake_counts().unwrap_or_default()
    };
    let storage = store.storage_breakdown();
    let avatar_ids = if locked {
        Vec::new()
    } else {
        store.list_avatar_ids()
    };
    Ok(SystemStatus {
        is_cloud_synced: is_cloud_synced_path(&dir),
        free_disk_bytes: available_disk_bytes(&dir),
        process_memory_bytes: current_process_rss_bytes().unwrap_or(0),
        backup_dir: dir.display().to_string(),
        chat_count,
        message_count,
        image_count,
        video_count,
        file_count,
        sticker_count,
        kept,
        storage,
        avatar_ids,
        line_pc_installed: is_line_pc_installed(),
    })
}

pub(crate) async fn status(State(state): State<AppState>) -> Result<Json<SystemStatus>, ApiError> {
    Ok(Json(state.with_store(system_status).await?))
}

#[derive(Serialize)]
pub(crate) struct RebuildResponse {
    chat_count: usize,
    message_count: usize,
}

pub(crate) async fn rebuild_index(
    State(state): State<AppState>,
) -> Result<Json<RebuildResponse>, ApiError> {
    let (chat_count, message_count) = state
        .with_store(|store| store.rebuild_index_from_disk())
        .await?;
    Ok(Json(RebuildResponse {
        chat_count,
        message_count,
    }))
}

pub(crate) async fn verify_integrity(
    State(state): State<AppState>,
) -> Result<Json<IntegrityReport>, ApiError> {
    let report = state
        .with_store(|store| store.verify_backup_integrity())
        .await?;
    Ok(Json(report))
}

/// Support information. Contains no message content, names or paths of the backup.
#[derive(Serialize)]
pub(crate) struct DiagnosticBundle {
    app_version: &'static str,
    edition: Edition,
    os: &'static str,
    arch: &'static str,
    chat_count: usize,
    message_count: usize,
    is_cloud_synced: bool,
    line_pc_installed: bool,
    collector_phase: CollectorPhase,
    rule_pack: RulePackMeta,
    gaps: Vec<BackupGap>,
    recent_logs: Vec<String>,
    exported_at: String,
}

pub(crate) async fn diagnostics(
    State(state): State<AppState>,
) -> Result<Json<DiagnosticBundle>, ApiError> {
    let status = state.with_store(system_status).await?;
    let collector_mgr = state.collector();
    let collector = collector_mgr.status();
    Ok(Json(DiagnosticBundle {
        app_version: env!("CARGO_PKG_VERSION"),
        edition: state.store().edition(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        chat_count: status.chat_count,
        message_count: status.message_count,
        is_cloud_synced: status.is_cloud_synced,
        line_pc_installed: status.line_pc_installed,
        collector_phase: collector.phase,
        rule_pack: collector_mgr.current_rules().into(),
        gaps: collector.gaps,
        recent_logs: state.host.map(|h| h.recent_logs()).unwrap_or_default(),
        exported_at: Local::now().fixed_offset().to_rfc3339(),
    }))
}

#[derive(Serialize)]
pub(crate) struct PickFolderResponse {
    supported: bool,
    path: Option<String>,
}

pub(crate) async fn pick_folder(
    State(state): State<AppState>,
) -> Result<Json<PickFolderResponse>, ApiError> {
    let picked = state.with_host(|host| host.pick_folder()).await?;
    Ok(Json(PickFolderResponse {
        supported: picked.is_some(),
        path: picked.flatten().map(|p| p.display().to_string()),
    }))
}

#[derive(Deserialize)]
pub(crate) struct OpenUrlRequest {
    url: String,
}

#[derive(Serialize)]
pub(crate) struct OpenUrlResponse {
    supported: bool,
}

pub(crate) async fn open_url(
    State(state): State<AppState>,
    Json(req): Json<OpenUrlRequest>,
) -> Result<Json<OpenUrlResponse>, ApiError> {
    let url = req.url;
    let res = state
        .with_host(move |host| host.open_external_url(&url))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(OpenUrlResponse {
        supported: res.is_some(),
    }))
}

pub(crate) async fn check_update(
    State(state): State<AppState>,
) -> Result<Json<AppUpdateCheckResult>, ApiError> {
    let result = state.with_host(|host| host.check_app_update()).await?;
    Ok(Json(result.unwrap_or_default()))
}

#[derive(Serialize)]
pub(crate) struct InstallUpdateResponse {
    installed: bool,
}

pub(crate) async fn install_update(
    State(state): State<AppState>,
) -> Result<Json<InstallUpdateResponse>, ApiError> {
    let installed = state
        .with_host(|host| host.install_app_update())
        .await
        .map_err(ApiError::into_bad_request)?
        .unwrap_or(false);
    Ok(Json(InstallUpdateResponse { installed }))
}

/// Close the program and start it again: for when it no longer does what it should.
pub(crate) async fn restart(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let by_host = state
        .with_host(|host| host.restart_app())
        .await
        .map_err(ApiError::into_bad_request)?
        .unwrap_or(false);
    if !by_host {
        let program = std::env::current_exe()
            .context("This program cannot tell where it is")
            .map_err(|error| ApiError::from(error).into_bad_request())?;
        let accounts = state.accounts.clone();
        tokio::spawn(async move {
            // Time for the answer to reach the page.
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            accounts.shutdown_all().await;
            let error = start_again(&program);
            tracing::error!("The program could not be started again: {error:#}");
        });
    }
    Ok(Json(serde_json::json!({ "restarting": true })))
}

/// Start this program again with what it was started with. Returns only if that did not work.
fn start_again(program: &Path) -> anyhow::Error {
    let mut command = std::process::Command::new(program);
    command.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    {
        // In place: the same process, so that whatever started it (a container, a service)
        // sees it live on.
        use std::os::unix::process::CommandExt;
        anyhow::Error::from(command.exec())
    }
    #[cfg(not(unix))]
    {
        match command.spawn() {
            Ok(_) => std::process::exit(0),
            Err(error) => anyhow::Error::from(error),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SetBackupDirRequest {
    backup_dir: String,
}

pub(crate) async fn set_backup_dir(
    State(state): State<AppState>,
    Json(req): Json<SetBackupDirRequest>,
) -> Result<Json<SystemStatus>, ApiError> {
    let collector = state.collector();
    if collector.status().phase == CollectorPhase::Syncing {
        return Err(ApiError::bad_request(
            "正在執行自動備份中，請待備份完成後再切換備份資料夾",
        ));
    }
    let dir = expand_home(req.backup_dir.trim());
    if !dir.is_absolute() {
        return Err(ApiError::bad_request("請輸入備份資料夾的完整路徑"));
    }

    let store = state.store();
    let previous_dir = store.backup_dir();
    let new_dir = dir.clone();
    state
        .with_store(move |s| s.relocate_backup_dir(new_dir))
        .await
        .map_err(ApiError::into_bad_request)?;
    if store.backup_dir() != previous_dir {
        collector.on_backup_dir_changed();
        super::line_app::forget_what_was_read(&state).await;
    }
    state.accounts.update_active_backup_dir(&dir);
    if state.accounts.active_account_id() == crate::accounts::DEFAULT_ACCOUNT_ID {
        state
            .with_host(move |host| {
                host.set_persisted_backup_dir(&dir)
                    .context("已切換備份資料夾，但無法儲存設定，重新啟動後會恢復為原資料夾")
            })
            .await?;
    }
    Ok(Json(state.with_store(system_status).await?))
}

fn expand_home(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let Some(home) = home else {
        return PathBuf::from(path);
    };
    if path == "~" {
        return PathBuf::from(home);
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return Path::new(&home).join(rest);
    }
    PathBuf::from(path)
}

#[derive(Serialize)]
pub(crate) struct AutostartStatus {
    supported: bool,
    enabled: bool,
}

impl From<Option<bool>> for AutostartStatus {
    fn from(enabled: Option<bool>) -> Self {
        Self {
            supported: enabled.is_some(),
            enabled: enabled.unwrap_or(false),
        }
    }
}

pub(crate) async fn get_autostart(
    State(state): State<AppState>,
) -> Result<Json<AutostartStatus>, ApiError> {
    let enabled = state.with_host(|host| host.get_autostart()).await?;
    Ok(Json(enabled.into()))
}

#[derive(Deserialize)]
pub(crate) struct SetAutostartRequest {
    enabled: bool,
}

pub(crate) async fn set_autostart(
    State(state): State<AppState>,
    Json(req): Json<SetAutostartRequest>,
) -> Result<Json<AutostartStatus>, ApiError> {
    let enabled = state
        .with_host(move |host| host.set_autostart(req.enabled).map(|()| req.enabled))
        .await?;
    Ok(Json(enabled.into()))
}

#[derive(Deserialize)]
pub(crate) struct SaveTextRequest {
    filename: String,
    content: String,
}

pub(crate) async fn save_text(
    State(state): State<AppState>,
    Json(req): Json<SaveTextRequest>,
) -> Result<Json<SaveToDownloadsResponse>, ApiError> {
    let saved = state
        .with_host(move |host| host.save_to_downloads(&req.filename, &mut req.content.as_bytes()))
        .await?;
    Ok(Json(saved.into()))
}

/// LINE only allows one PC session, so the UI warns if the desktop client is installed too.
fn is_line_pc_installed() -> bool {
    if cfg!(target_os = "macos") {
        Path::new("/Applications/LINE.app").exists()
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .is_some_and(|dir| Path::new(&dir).join("LINE\\bin\\LINE.exe").exists())
    } else {
        false
    }
}

#[cfg(target_os = "macos")]
fn current_process_rss_bytes() -> Option<u64> {
    #[repr(C)]
    struct MachTaskBasicInfo {
        virtual_size: u64,
        resident_size: u64,
        resident_size_max: u64,
        user_time: [u32; 2],
        system_time: [u32; 2],
        policy: i32,
        suspend_count: i32,
    }
    const MACH_TASK_BASIC_INFO: u32 = 20;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(
            target_task: u32,
            flavor: u32,
            task_info_out: *mut MachTaskBasicInfo,
            task_info_out_cnt: *mut u32,
        ) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<MachTaskBasicInfo>::zeroed();
    let mut count = (std::mem::size_of::<MachTaskBasicInfo>() / std::mem::size_of::<u32>()) as u32;
    // SAFETY: `mach_task_self_` and `task_info` are standard macOS libSystem symbols;
    // `info` and `count` match `MACH_TASK_BASIC_INFO_COUNT` (12 natural_t words).
    let kr = unsafe {
        task_info(
            mach_task_self_,
            MACH_TASK_BASIC_INFO,
            info.as_mut_ptr(),
            &mut count,
        )
    };
    if kr == 0 {
        // SAFETY: `task_info` returned KERN_SUCCESS (0) and initialized `info`.
        Some(unsafe { info.assume_init() }.resident_size)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn current_process_rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn current_process_rss_bytes() -> Option<u64> {
    use std::ffi::c_void;

    /// `PROCESS_MEMORY_COUNTERS` of the Windows API.
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            size: u32,
        ) -> i32;
    }
    let size = std::mem::size_of::<ProcessMemoryCounters>() as u32;
    let mut counters = std::mem::MaybeUninit::<ProcessMemoryCounters>::zeroed();
    // SAFETY: both are kernel32 functions present since Windows 7; `GetCurrentProcess` returns
    // a pseudo handle that needs no closing, and `counters` is a buffer of the size passed.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), counters.as_mut_ptr(), size) };
    if ok != 0 {
        // SAFETY: the call succeeded and filled `counters`.
        Some(unsafe { counters.assume_init() }.working_set_size as u64)
    } else {
        None
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn current_process_rss_bytes() -> Option<u64> {
    None
}
