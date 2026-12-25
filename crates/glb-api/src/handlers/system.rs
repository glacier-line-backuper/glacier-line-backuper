//! Application status, maintenance and host integration.

use super::SaveToDownloadsResponse;
use super::collector::RulePackMeta;
use crate::error::ApiError;
use crate::{AppState, AppUpdateCheckResult};
use anyhow::{Context, Result};
use axum::Json;
use axum::extract::State;
use chrono::Local;
use glb_model::{BackupGap, Capabilities, CollectorPhase, Edition, IntegrityReport, SystemStatus};
use glb_store::{BackupStore, available_disk_bytes, is_cloud_synced_path};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) async fn capabilities(State(state): State<AppState>) -> Json<Capabilities> {
    let edition = state.store.edition();
    let mut collectors = vec!["txt-import".to_string(), "chrome-ext".to_string()];
    if edition == Edition::Server {
        collectors.push("bot".to_string());
    }
    Json(Capabilities {
        app_name: "Glacier for LINE".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        edition,
        collectors,
        multi_account: edition == Edition::Server,
        ai_enabled: false,
    })
}

fn system_status(store: &BackupStore) -> Result<SystemStatus> {
    let (chat_count, message_count) = store.stats()?;
    let dir = store.backup_dir();
    Ok(SystemStatus {
        is_cloud_synced: is_cloud_synced_path(&dir),
        free_disk_bytes: available_disk_bytes(&dir),
        backup_dir: dir.display().to_string(),
        chat_count,
        message_count,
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
    let collector = state.collector.status();
    Ok(Json(DiagnosticBundle {
        app_version: env!("CARGO_PKG_VERSION"),
        edition: state.store.edition(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        chat_count: status.chat_count,
        message_count: status.message_count,
        is_cloud_synced: status.is_cloud_synced,
        line_pc_installed: status.line_pc_installed,
        collector_phase: collector.phase,
        rule_pack: state.collector.current_rules().into(),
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

pub(crate) async fn check_update(
    State(state): State<AppState>,
) -> Result<Json<AppUpdateCheckResult>, ApiError> {
    let result = state.with_host(|host| host.check_app_update()).await?;
    Ok(Json(result.unwrap_or_default()))
}

#[derive(Deserialize)]
pub(crate) struct SetBackupDirRequest {
    backup_dir: String,
}

pub(crate) async fn set_backup_dir(
    State(state): State<AppState>,
    Json(req): Json<SetBackupDirRequest>,
) -> Result<Json<SystemStatus>, ApiError> {
    if state.collector.status().phase == CollectorPhase::Syncing {
        return Err(ApiError::bad_request(
            "正在執行自動備份中，請待備份完成後再切換備份資料夾",
        ));
    }
    let dir = expand_home(req.backup_dir.trim());
    if !dir.is_absolute() {
        return Err(ApiError::bad_request("請輸入備份資料夾的完整路徑"));
    }

    let previous_dir = state.store.backup_dir();
    let new_dir = dir.clone();
    state
        .with_store(move |store| store.relocate_backup_dir(new_dir))
        .await
        .map_err(ApiError::into_bad_request)?;
    if state.store.backup_dir() != previous_dir {
        state.collector.on_backup_dir_changed();
    }
    state
        .with_host(move |host| {
            host.set_persisted_backup_dir(&dir)
                .context("已切換備份資料夾，但無法儲存設定，重新啟動後會恢復為原資料夾")
        })
        .await?;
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
