//! Typed access to the LINE extension page. The page scripts live in `js/`; each is a function
//! receiving the selectors of the active rule pack followed by its own arguments.

use crate::records::ExtractedRoom;
use crate::rules::RuleSelectors;
use anyhow::{Context, Result, bail};
use chromiumoxide::page::Page;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::time::Duration;
use tokio::time::sleep;

/// Images fetched per capture; later captures pick up the rest.
const MEDIA_BUDGET: u32 = 40;

pub(crate) struct LinePage {
    page: Page,
    selectors: Value,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RemoteChat {
    pub title: String,
    pub preview: String,
    pub date_label: String,
    pub unread_count: u32,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum LoginProbe {
    LoggedIn,
    Pin {
        pin_code: String,
    },
    Qr {
        qr_data_url: Option<String>,
        #[serde(default)]
        refreshed_qr: bool,
    },
    Loading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginState {
    LoggedIn,
    LoggedOut,
    /// The page did not finish loading, e.g. without network. This says nothing about the session.
    Unknown,
}

#[derive(Deserialize)]
struct OpenChatResult {
    found: bool,
    previous_header: Option<String>,
}

impl LinePage {
    pub(crate) fn new(page: Page, selectors: &RuleSelectors) -> Result<Self> {
        Ok(Self {
            page,
            selectors: serde_json::to_value(selectors)?,
        })
    }

    async fn call<T: DeserializeOwned>(&self, function: &str, args: &[Value]) -> Result<T> {
        let mut params = vec![self.selectors.to_string()];
        params.extend(args.iter().map(Value::to_string));
        let expression = format!("({function})({})", params.join(", "));
        Ok(self.page.evaluate(expression).await?.into_value()?)
    }

    pub(crate) async fn probe_login(&self) -> Result<LoginProbe> {
        self.call(include_str!("js/probe_login.js"), &[]).await
    }

    /// Wait up to 20 seconds for the page to show either the chats or the login form.
    pub(crate) async fn login_state(&self) -> Result<LoginState> {
        for _ in 0..40 {
            match self.probe_login().await? {
                LoginProbe::LoggedIn => return Ok(LoginState::LoggedIn),
                LoginProbe::Qr { .. } | LoginProbe::Pin { .. } => {
                    return Ok(LoginState::LoggedOut);
                }
                LoginProbe::Loading => sleep(Duration::from_millis(500)).await,
            }
        }
        Ok(LoginState::Unknown)
    }

    pub(crate) async fn own_profile_name(&self) -> Result<Option<String>> {
        self.call(include_str!("js/own_profile_name.js"), &[]).await
    }

    /// Switch to the chats tab and read the complete chat list.
    pub(crate) async fn chat_list(&self) -> Result<Vec<RemoteChat>> {
        let _: bool = self.call(include_str!("js/open_chats_tab.js"), &[]).await?;
        for _ in 0..5 {
            sleep(Duration::from_millis(800)).await;
            let chats: Vec<RemoteChat> = self
                .call(include_str!("js/scrape_chat_list.js"), &[])
                .await?;
            if !chats.is_empty() {
                return Ok(chats);
            }
        }
        Ok(Vec::new())
    }

    /// Open a chat and wait until the room pane shows it. Returns `false` if it is not listed.
    pub(crate) async fn open_chat(&self, title: &str) -> Result<bool> {
        let opened: OpenChatResult = self
            .call(include_str!("js/open_chat.js"), &[json!(title)])
            .await?;
        if !opened.found {
            return Ok(false);
        }
        for _ in 0..30 {
            let header: Option<String> = self.call(include_str!("js/room_header.js"), &[]).await?;
            if let Some(header) = header.filter(|h| !h.is_empty())
                && (header == title || opened.previous_header.as_ref() != Some(&header))
            {
                return Ok(true);
            }
            sleep(Duration::from_millis(200)).await;
        }
        // Capturing now would store the previous chat's messages again, or under the wrong chat.
        bail!("聊天室畫面未在時限內切換")
    }

    pub(crate) async fn extract_room(
        &self,
        fallback_title: &str,
        with_media: bool,
    ) -> Result<ExtractedRoom> {
        let budget = if with_media { MEDIA_BUDGET } else { 0 };
        for attempt in 0..5 {
            let room: ExtractedRoom = self
                .call(
                    include_str!("js/extract_room.js"),
                    &[json!(fallback_title), json!(budget)],
                )
                .await?;
            if attempt == 4 || room.items.iter().any(|i| i.item_kind == "message") {
                return Ok(room);
            }
            sleep(Duration::from_millis(400)).await;
        }
        unreachable!()
    }

    /// Scroll toward older messages so that LINE loads the previous page.
    pub(crate) async fn scroll_room_up(&self) -> Result<bool> {
        self.call(include_str!("js/scroll_room_up.js"), &[]).await
    }

    /// Click the download button of the file message named `filename` and wait up to 10 seconds
    /// for the file to appear in `download_dir`. Returns the name and content of the file.
    pub(crate) async fn download_file(
        &self,
        download_dir: &Path,
        filename: &str,
    ) -> Result<Option<(String, Vec<u8>)>> {
        if download_dir.exists() {
            for entry in fs::read_dir(download_dir)?.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        } else {
            fs::create_dir_all(download_dir)?;
        }
        let clicked: bool = self
            .call(
                include_str!("js/click_file_download.js"),
                &[json!(filename)],
            )
            .await?;
        if !clicked {
            return Ok(None);
        }

        let mut last_size = None;
        for _ in 0..25 {
            sleep(Duration::from_millis(400)).await;
            let Some((name, path)) = find_download(download_dir, filename)? else {
                continue;
            };
            let size = fs::metadata(&path)?.len();
            if size > 0 && last_size == Some(size) {
                let bytes = fs::read(&path).context("Failed to read downloaded file")?;
                let _ = fs::remove_file(&path);
                return Ok(Some((name, bytes)));
            }
            last_size = Some(size);
        }
        Ok(None)
    }
}

/// Find the finished download of `expected`. Other files are ignored: a slow download of an
/// earlier message may complete while waiting for this one.
fn find_download(dir: &Path, expected: &str) -> Result<Option<(String, std::path::PathBuf)>> {
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_download_of(&name, expected) {
            return Ok(Some((name, entry.path())));
        }
    }
    Ok(None)
}

/// Chrome replaces characters that are not allowed in file names, so only letters and digits are
/// compared.
fn is_download_of(actual: &str, expected: &str) -> bool {
    let significant = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let in_progress = actual.starts_with('.')
        || [".crdownload", ".tmp"]
            .iter()
            .any(|ext| actual.ends_with(ext));
    !in_progress && significant(actual) == significant(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_download_is_accepted() {
        assert!(is_download_of("報告_v2.pdf", "報告:v2.pdf"));
        assert!(is_download_of("a (1).pdf", "a (1).pdf"));
        assert!(!is_download_of("other.pdf", "a.pdf"));
        assert!(!is_download_of("a.pdf.crdownload", "a.pdf"));
    }
}

#[cfg(test)]
#[path = "dom_browser_tests.rs"]
mod browser_tests;
