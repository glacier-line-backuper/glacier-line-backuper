//! Chat export as a standalone HTML page or a complete ZIP archive.

use crate::BackupStore;
use crate::canonical::{MessageLog, read_chat_info, sanitize_path_segment};
use crate::html_export::{HtmlMediaMode, render_chat_html};
use anyhow::Result;
use std::collections::HashSet;
use std::io::{Seek, Write};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

impl BackupStore {
    /// Render a chat as a standalone offline HTML viewer `(filename, html)`.
    pub fn export_chat_html(
        &self,
        chat_id: &str,
        self_sender: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        let Some(chat) = read_chat_info(&chat_dir, &self.cipher)? else {
            return Ok(None);
        };
        let messages = MessageLog::load(&chat_dir, &self.cipher)?.into_visible();
        let reader = |rel: &str| self.read_media_bytes(chat_id, rel).ok().flatten();
        let html = render_chat_html(
            &chat,
            &messages,
            &self.keepsakes(chat_id)?,
            self_sender,
            HtmlMediaMode::InlineBase64 {
                read_media: &reader,
            },
        );
        let name = sanitize_path_segment(&chat.title);
        Ok(Some((format!("{name}.html"), html)))
    }

    /// Write a self-contained archive (HTML viewer, canonical files, all media) to `out` and
    /// return the suggested file name.
    pub fn export_chat_zip<W: Write + Seek>(
        &self,
        chat_id: &str,
        self_sender: Option<&str>,
        out: W,
    ) -> Result<Option<String>> {
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        let Some(chat) = read_chat_info(&chat_dir, &self.cipher)? else {
            return Ok(None);
        };
        let messages = MessageLog::load(&chat_dir, &self.cipher)?.into_visible();
        let kept = self.keepsakes(chat_id)?;
        let mode = HtmlMediaMode::RelativePaths;
        let html = render_chat_html(&chat, &messages, &kept, self_sender, mode);

        let text_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let media_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);

        let mut zip = zip::ZipWriter::new(out);
        zip.start_file("index.html", text_opts)?;
        zip.write_all(html.as_bytes())?;
        zip.start_file("chat.json", text_opts)?;
        zip.write_all(serde_json::to_string_pretty(&chat)?.as_bytes())?;

        if let Ok(plain_jsonl) = self.cipher.read_file(&chat_dir.join("messages.jsonl")) {
            zip.start_file("messages.jsonl", text_opts.large_file(true))?;
            zip.write_all(&plain_jsonl)?;
        }

        let mut added = HashSet::new();
        for att in messages.iter().filter_map(|m| m.media.as_ref()) {
            if added.insert(att.path.as_str())
                && let Ok(Some(bytes)) = self.read_media_bytes(chat_id, &att.path)
            {
                zip.start_file(att.path.replace('\\', "/"), media_opts)?;
                zip.write_all(&bytes)?;
            }
        }
        let mut screens: Vec<&str> = crate::readings::screens_of(&messages).into_iter().collect();
        screens.sort_unstable();
        for path in screens {
            if let Ok(Some(bytes)) = self.read_media_bytes(chat_id, path) {
                zip.start_file(path, media_opts)?;
                zip.write_all(&bytes)?;
            }
        }
        if kept != glb_model::Keepsakes::default() {
            zip.start_file(crate::keepsakes::KEEPSAKES_FILE, text_opts)?;
            zip.write_all(serde_json::to_string_pretty(&kept)?.as_bytes())?;
        }
        for item in crate::keepsakes::files_of(&kept) {
            if let Ok(Some(bytes)) = self.read_media_bytes(chat_id, &item.path) {
                zip.start_file(item.path.as_str(), media_opts)?;
                zip.write_all(&bytes)?;
            }
        }
        zip.finish()?;
        Ok(Some(format!("{}.zip", sanitize_path_segment(&chat.title))))
    }
}
