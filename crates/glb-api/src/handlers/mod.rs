pub(crate) mod accounts;
pub(crate) mod archive;
pub(crate) mod chats;
pub(crate) mod collector;
pub(crate) mod encryption;
pub(crate) mod keepsakes;
pub(crate) mod line_app;
pub(crate) mod line_version;
pub(crate) mod mcp;
pub(crate) mod media;
pub(crate) mod notify;
pub(crate) mod phone;
pub(crate) mod public;
pub(crate) mod system;
mod transcripts;
pub(crate) mod trash;

use axum::http::HeaderValue;
use serde::Serialize;
use std::path::PathBuf;

/// Outcome of saving to the Downloads folder, which only the desktop app supports.
#[derive(Serialize)]
pub(crate) struct SaveToDownloadsResponse {
    supported: bool,
    saved_path: Option<String>,
}

impl From<Option<PathBuf>> for SaveToDownloadsResponse {
    fn from(saved: Option<PathBuf>) -> Self {
        Self {
            supported: saved.is_some(),
            saved_path: saved.map(|p| p.display().to_string()),
        }
    }
}

fn non_blank(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// `Content-Disposition` for a download. Header values are limited to ASCII, so the real name is
/// percent-encoded as described in RFC 5987.
fn attachment_disposition(filename: &str) -> HeaderValue {
    let mut encoded = String::new();
    for byte in filename.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    HeaderValue::try_from(format!("attachment; filename*=UTF-8''{encoded}"))
        .expect("percent-encoded text is a valid header value")
}
