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
    ("heic", "image/heic"),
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

/// Sniff common image, video, audio, and document MIME types from file magic bytes so CDN
/// responses labelled `application/octet-stream` are classified accurately.
pub fn sniff_mime_from_bytes(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some("audio/wav");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if brand == b"M4A " || brand == b"M4B " {
            return Some("audio/mp4");
        }
        if matches!(brand, b"heic" | b"heix" | b"mif1" | b"msf1") {
            return Some("image/heic");
        }
        if &brand[0..2] == b"qt" {
            return Some("video/quicktime");
        }
        return Some("video/mp4");
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("video/webm");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if bytes.starts_with(b"OggS") {
        return Some("audio/ogg");
    }
    if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
    {
        return Some("audio/mpeg");
    }
    None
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
        assert_eq!(
            sniff_mime_from_bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some("image/jpeg")
        );
        assert_eq!(
            sniff_mime_from_bytes(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(
            sniff_mime_from_bytes(b"\x00\x00\x00\x18ftypmp42rest"),
            Some("video/mp4")
        );
        // A photo of an iPhone is in the same container as a video.
        assert_eq!(
            sniff_mime_from_bytes(b"\x00\x00\x00\x18ftypheicrest"),
            Some("image/heic")
        );
    }

    #[test]
    fn strips_only_real_size_suffixes() {
        assert_eq!(strip_file_size_suffix("a.pdf (12.5 KB)"), "a.pdf");
        assert_eq!(strip_file_size_suffix("a (1).pdf (300 B)"), "a (1).pdf");
        assert_eq!(strip_file_size_suffix("report (1)"), "report (1)");
        assert_eq!(strip_file_size_suffix("a (final)"), "a (final)");
    }
}
