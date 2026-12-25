//! Shared media classification: MIME ↔ extension ↔ `MessageType`, and the textual placeholders
//! LINE uses for non-text messages. Every crate uses these tables so that a TXT export, a DOM
//! capture and an attached file always agree on what a message is.

use crate::MessageType;

const MIME_BY_EXT: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("wav", "audio/wav"),
    ("ogg", "audio/ogg"),
    ("pdf", "application/pdf"),
];

pub fn guess_mime_from_filename(filename: &str) -> &'static str {
    filename
        .rsplit_once('.')
        .and_then(|(_, ext)| {
            MIME_BY_EXT
                .iter()
                .find(|(known, _)| ext.eq_ignore_ascii_case(known))
        })
        .map_or("application/octet-stream", |(_, mime)| mime)
}

/// Preferred file extension for `mime`, or `None` when the type is not recognised.
pub fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let essence = mime.split(';').next().unwrap_or(mime).trim();
    match essence {
        "image/jpeg" => Some("jpg"),
        "audio/x-m4a" => Some("m4a"),
        other => MIME_BY_EXT
            .iter()
            .find(|(_, known)| *known == other)
            .map(|(ext, _)| *ext),
    }
}

impl MessageType {
    pub fn from_mime(mime: &str) -> Self {
        if mime == "image/gif" {
            Self::Gif
        } else if mime.starts_with("image/") {
            Self::Image
        } else if mime.starts_with("video/") {
            Self::Video
        } else if mime.starts_with("audio/") {
            Self::Audio
        } else {
            Self::File
        }
    }

    /// Recognise the placeholder LINE writes instead of media content (`圖片`, `[Photo]`, ...).
    pub fn from_placeholder(text: &str) -> Option<Self> {
        let t = text.trim();
        let inner = t
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(t);
        match inner {
            "圖片" | "照片" | "写真" | "Photo" | "Photos" => Some(Self::Image),
            "影片" | "動画" | "Video" | "Videos" => Some(Self::Video),
            "貼圖" | "スタンプ" | "Sticker" => Some(Self::Sticker),
            "語音訊息" | "ボイスメッセージ" | "Voice message" => Some(Self::Audio),
            "檔案" | "ファイル" | "File" => Some(Self::File),
            _ => None,
        }
    }
}

/// Strip the `" (12.3 KB)"` suffix added to file labels, leaving parentheses that belong to the
/// file name itself (`"report (1).pdf"`) untouched.
pub fn strip_file_size_suffix(label: &str) -> &str {
    let t = label.trim();
    let Some((name, size)) = t.strip_suffix(')').and_then(|rest| rest.rsplit_once(" (")) else {
        return t;
    };
    let digits_end = size
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(size.len());
    let unit = size[digits_end..].trim().to_ascii_uppercase();
    let is_size =
        digits_end > 0 && matches!(unit.as_str(), "B" | "BYTE" | "BYTES" | "KB" | "MB" | "GB");
    if is_size { name.trim() } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_mime_and_extension_both_ways() {
        assert_eq!(guess_mime_from_filename("a.JPG"), "image/jpeg");
        assert_eq!(
            guess_mime_from_filename("noext"),
            "application/octet-stream"
        );
        assert_eq!(ext_for_mime("image/jpeg"), Some("jpg"));
        assert_eq!(ext_for_mime("audio/ogg; codecs=opus"), Some("ogg"));
        assert_eq!(ext_for_mime("application/x-unknown"), None);
    }

    #[test]
    fn strips_only_real_size_suffixes() {
        assert_eq!(strip_file_size_suffix("a.pdf (12.5 KB)"), "a.pdf");
        assert_eq!(strip_file_size_suffix("a (1).pdf (300 B)"), "a (1).pdf");
        assert_eq!(strip_file_size_suffix("report (1)"), "report (1)");
        assert_eq!(strip_file_size_suffix("a (final)"), "a (final)");
    }
}
