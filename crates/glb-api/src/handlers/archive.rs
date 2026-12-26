//! Cold storage: monthly archives in a folder of the user's choice.

use crate::AppState;
use crate::error::ApiError;
use crate::remote::{self, Remote};
use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::{Path, State};
use glb_store::{ArchiveEntry, ArchiveImport, ArchiveOverview, BackupStore, RemoteTarget};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Upload the archive file of a month and record that it is uploaded.
pub(crate) async fn upload_month(store: &Arc<BackupStore>, month: &str) -> Result<()> {
    let Some(target) = store.archive_remote() else {
        bail!("尚未設定遠端空間");
    };
    let (entry, path) = store.archive_file(month)?;
    if !path.is_file() {
        bail!("封存資料夾中找不到 {}，無法上傳", entry.file);
    }
    let sha256 = match entry.sha256 {
        Some(sha256) => sha256,
        None => {
            let path = path.clone();
            tokio::task::spawn_blocking(move || glb_store::file_sha256(&path)).await??
        }
    };
    Remote::new(target)?.put_file(&entry.file, &path).await?;
    store.mark_archive_uploaded(month, &sha256)?;
    tracing::info!("Uploaded {} to the remote target", entry.file);
    Ok(())
}

/// Upload every archive that is here and not uploaded yet. Returns how many failed.
pub(crate) async fn upload_pending(store: &Arc<BackupStore>) -> usize {
    let months = store.archives_to_upload().unwrap_or_default();
    let mut failed = 0;
    for month in months {
        if let Err(err) = upload_month(store, &month).await {
            tracing::warn!("Uploading the archive of {month} failed: {err:#}");
            failed += 1;
        }
    }
    failed
}

pub(crate) async fn overview(
    State(state): State<AppState>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    Ok(Json(
        state.with_store(|store| store.archive_overview()).await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct Settings {
    target_dir: Option<String>,
    #[serde(default)]
    auto: bool,
}

pub(crate) async fn save_settings(
    State(state): State<AppState>,
    Json(req): Json<Settings>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    let overview = state
        .with_store(move |store| {
            store.set_archive_settings(req.target_dir, req.auto)?;
            // Turning it on archives what is due now, not at the next round of housekeeping.
            store.archive_due_months()?;
            store.archive_overview()
        })
        .await
        .map_err(ApiError::into_bad_request)?;
    let store = state.store();
    tokio::spawn(async move { upload_pending(&store).await });
    Ok(Json(overview))
}

/// Set where archives are uploaded: a `RemoteTarget`, or `{"kind": "none"}` to stop uploading.
/// The place is written to, read back and cleaned up before it is accepted.
pub(crate) async fn save_remote(
    State(state): State<AppState>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    let store = state.store();
    let target = if req.get("kind").and_then(|kind| kind.as_str()) == Some("none") {
        None
    } else {
        let target: RemoteTarget = serde_json::from_value(req)
            .map_err(|err| ApiError::bad_request(format!("遠端空間設定不完整：{err}")))?;
        remote::validate(&target).map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
        Some(target)
    };
    let saved = async {
        store.set_archive_remote(target.clone())?;
        // Read it back: an empty secret was replaced by the stored one.
        if let Some(target) = store.archive_remote() {
            Remote::new(target)?
                .probe()
                .await
                .context("無法使用這個遠端空間")?;
        }
        anyhow::Ok(())
    };
    let previous = store.archive_remote();
    if let Err(err) = saved.await {
        // Keep what worked before.
        let _ = store.set_archive_remote(previous);
        return Err(ApiError::bad_request(format!("{err:#}")));
    }
    let uploader = store.clone();
    tokio::spawn(async move { upload_pending(&uploader).await });
    Ok(Json(
        state.with_store(|store| store.archive_overview()).await?,
    ))
}

/// Upload the archive of a month now.
pub(crate) async fn upload(
    State(state): State<AppState>,
    Path(month): Path<String>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    upload_month(&state.store(), &month)
        .await
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(
        state.with_store(|store| store.archive_overview()).await?,
    ))
}

/// Delete the archive file of a month from the archive folder, after fetching the uploaded
/// copy and finding it identical.
pub(crate) async fn delete_file(
    State(state): State<AppState>,
    Path(month): Path<String>,
) -> Result<Json<ArchiveOverview>, ApiError> {
    let store = state.store();
    let checked = async {
        let Some(target) = store.archive_remote() else {
            bail!("尚未設定遠端空間，封存檔只有這一份，不刪除");
        };
        let (entry, path) = store.archive_file(&month)?;
        if entry.uploaded_at.is_none() {
            bail!("{} 尚未上傳，不刪除", entry.file);
        }
        if !path.is_file() {
            return Ok(());
        }
        let local = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || glb_store::file_sha256(&path)).await??
        };
        let (uploaded, _) = Remote::new(target)?.fetch(&entry.file, None).await?;
        if uploaded != local {
            bail!("遠端空間的 {} 與本機的不同，請重新上傳後再試", entry.file);
        }
        tokio::fs::remove_file(&path).await?;
        tracing::info!(
            "Deleted {} here: the uploaded copy is identical",
            entry.file
        );
        Ok(())
    };
    checked
        .await
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(
        state.with_store(|store| store.archive_overview()).await?,
    ))
}

pub(crate) async fn archive_month(
    State(state): State<AppState>,
    Path(month): Path<String>,
) -> Result<Json<ArchiveEntry>, ApiError> {
    let entry = {
        let month = month.clone();
        state
            .with_store(move |store| store.archive_month(&month))
            .await
            .map_err(ApiError::into_bad_request)?
    };
    let store = state.store();
    if store.archive_remote().is_some() {
        upload_month(&store, &month)
            .await
            .map_err(|err| ApiError::bad_request(format!("{month} 已封存，但上傳失敗：{err:#}")))?;
        let (entry, _) = store.archive_file(&month)?;
        return Ok(Json(entry));
    }
    Ok(Json(entry))
}

#[derive(Serialize)]
pub(crate) struct Removed {
    messages: usize,
}

pub(crate) async fn remove_local(
    State(state): State<AppState>,
    Path(month): Path<String>,
) -> Result<Json<Removed>, ApiError> {
    // The archive is read before anything is removed. One that is only in the remote target any
    // more is fetched for that, and deleted here again afterwards.
    let store = state.store();
    let fetched = async {
        let (entry, path) = store.archive_file(&month)?;
        if path.is_file() || entry.uploaded_at.is_none() {
            return Ok(None);
        }
        let Some(target) = store.archive_remote() else {
            return Ok(None);
        };
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let (sha256, _) = Remote::new(target)?
            .fetch(&entry.file, Some(&path))
            .await
            .with_context(|| format!("無法從遠端空間下載 {}", entry.file))?;
        if entry.sha256.as_ref().is_some_and(|known| *known != sha256) {
            let _ = tokio::fs::remove_file(&path).await;
            bail!("遠端空間的 {} 與當初上傳的不同，不移除本機資料", entry.file);
        }
        Ok(Some(path))
    };
    let fetched = fetched
        .await
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let removed = state
        .with_store(move |store| store.remove_archived_month(&month))
        .await
        .map_err(ApiError::into_bad_request);
    if let Some(path) = fetched {
        let _ = tokio::fs::remove_file(&path).await;
    }
    Ok(Json(Removed { messages: removed? }))
}

#[derive(Deserialize)]
pub(crate) struct ImportRequest {
    file: String,
    /// For an encrypted archive made under another password than the backup has now.
    #[serde(default)]
    password: Option<String>,
}

pub(crate) async fn import(
    State(state): State<AppState>,
    Json(req): Json<ImportRequest>,
) -> Result<Json<ArchiveImport>, ApiError> {
    // A file that is no longer in the archive folder is fetched from the remote target first.
    let store = state.store();
    let fetched = async {
        let path = store.archive_folder_file(&req.file)?;
        if path.is_file() {
            return Ok(());
        }
        let Some(target) = store.archive_remote() else {
            bail!("封存資料夾中找不到 {}", req.file);
        };
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        Remote::new(target)?
            .fetch(&req.file, Some(&path))
            .await
            .with_context(|| format!("無法從遠端空間下載 {}", req.file))?;
        Ok(())
    };
    fetched
        .await
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let result = state
        .with_store(move |store| store.import_archive(&req.file, req.password.as_deref()))
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(result))
}
