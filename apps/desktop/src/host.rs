//! Desktop implementation of [`HostControls`] and the persisted app settings.

use crate::logging::RingLogBuffer;
use anyhow::{Context, Result};
use glb_api::{AppUpdateCheckResult, HostControls};
use glb_store::{atomic_write, sanitize_filename};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt as AutostartExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_updater::UpdaterExt;
use tracing::warn;

#[derive(Debug, Default, Serialize, Deserialize)]
struct AppSettings {
    backup_dir: Option<String>,
}

/// Backup folder chosen by the user, if any.
pub fn load_backup_dir(settings_path: &Path) -> Option<PathBuf> {
    let raw = fs::read(settings_path).ok()?;
    let settings: AppSettings = serde_json::from_slice(&raw)
        .inspect_err(|err| warn!("Ignoring damaged app settings: {err}"))
        .ok()?;
    settings
        .backup_dir
        .filter(|dir| !dir.trim().is_empty())
        .map(PathBuf::from)
}

pub struct DesktopHostControls {
    pub app: AppHandle,
    pub settings_path: PathBuf,
    pub log_buffer: RingLogBuffer,
}

impl HostControls for DesktopHostControls {
    fn get_autostart(&self) -> Result<bool> {
        self.app
            .autolaunch()
            .is_enabled()
            .context("Failed to query autostart")
    }

    fn set_autostart(&self, enabled: bool) -> Result<()> {
        let autolaunch = self.app.autolaunch();
        if enabled {
            autolaunch.enable().context("Failed to enable autostart")
        } else {
            autolaunch.disable().context("Failed to disable autostart")
        }
    }

    fn save_to_downloads(&self, filename: &str, content: &mut dyn Read) -> Result<PathBuf> {
        let dir = self
            .app
            .path()
            .download_dir()
            .or_else(|_| self.app.path().document_dir())
            .context("找不到下載資料夾")?;
        save_new_file(&dir, filename, content)
    }

    fn pick_folder(&self) -> Result<Option<PathBuf>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.app.dialog().file().pick_folder(move |picked| {
            let _ = tx.send(picked.and_then(|path| path.into_path().ok()));
        });
        Ok(rx.recv().ok().flatten())
    }

    fn check_app_update(&self) -> Result<AppUpdateCheckResult> {
        let updater = self.app.updater().context("無法初始化桌面更新器")?;
        let update = tauri::async_runtime::block_on(updater.check())
            .context("無法取得更新資訊，請檢查連線與發布的 latest.json")?;
        Ok(AppUpdateCheckResult {
            supported: true,
            configured: true,
            update_available: update.is_some(),
            latest_version: update.as_ref().map(|u| u.version.clone()),
            release_notes: update.and_then(|u| u.body),
        })
    }

    fn install_app_update(&self) -> Result<bool> {
        let updater = self
            .app
            .updater()
            .context("尚未設定自動更新公鑰與端點（tauri.conf.json plugins.updater）")?;
        let installed = tauri::async_runtime::block_on(async {
            let Some(update) = updater.check().await.context("檢查遠端更新版本失敗")?
            else {
                return Ok::<bool, anyhow::Error>(false);
            };
            update
                .download_and_install(|_, _| {}, || {})
                .await
                .context("下載或驗證更新簽章失敗")?;
            Ok(true)
        })?;
        if installed {
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                if let Some(accounts) = crate::ACCOUNTS.get() {
                    accounts.shutdown_all().await;
                }
                app.restart();
            });
        }
        Ok(installed)
    }

    fn restart_app(&self) -> Result<bool> {
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            if let Some(accounts) = crate::ACCOUNTS.get() {
                accounts.shutdown_all().await;
            }
            app.restart();
        });
        Ok(true)
    }

    fn set_persisted_backup_dir(&self, path: &Path) -> Result<()> {
        let settings = AppSettings {
            backup_dir: Some(path.display().to_string()),
        };
        atomic_write(
            &self.settings_path,
            serde_json::to_string_pretty(&settings)?.as_bytes(),
        )
    }

    fn recent_logs(&self) -> Vec<String> {
        self.log_buffer.sanitized_recent_lines()
    }
}

/// Write a file under a name not taken yet, leaving nothing behind if writing fails.
fn save_new_file(dir: &Path, filename: &str, content: &mut dyn Read) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let (path, mut file) = create_unique_file(dir, &sanitize_filename(filename))
        .with_context(|| format!("無法寫入 {}", dir.display()))?;
    if let Err(err) = io::copy(content, &mut file) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(err).with_context(|| format!("無法寫入 {}", path.display()));
    }
    Ok(path)
}

/// Create `name`, or `name (1)`, `name (2)`, ... if it exists.
fn create_unique_file(dir: &Path, filename: &str) -> io::Result<(PathBuf, File)> {
    let name = Path::new(filename);
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ext = name
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let mut path = dir.join(name);
    for n in 1.. {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                path = dir.join(format!("{stem} ({n}){ext}"));
            }
            result => return result.map(|file| (path, file)),
        }
    }
    unreachable!("the loop only ends by returning")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_never_overwrite_or_escape_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let save =
            |name: &str, text: &str| save_new_file(dir.path(), name, &mut text.as_bytes()).unwrap();
        assert_eq!(save("報告.pdf", "a"), dir.path().join("報告.pdf"));
        assert_eq!(save("報告.pdf", "b"), dir.path().join("報告 (1).pdf"));
        assert_eq!(save("報告.pdf", "c"), dir.path().join("報告 (2).pdf"));
        assert_eq!(fs::read(dir.path().join("報告.pdf")).unwrap(), b"a");
        assert_eq!(save("../../x.txt", "d").parent(), Some(dir.path()));
    }
}
