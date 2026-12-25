//! Chat export as a standalone HTML page or a complete ZIP archive.

use crate::canonical::sanitize_path_segment;
use crate::html_export::{HtmlMediaMode, render_chat_html};
use crate::{BackupStore, canonical::MessageLog, canonical::read_chat_info};
use anyhow::Result;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Seek, Write};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

impl BackupStore {
    /// Render a chat as a standalone offline HTML viewer `(filename, html)`.
    pub fn export_chat_html(
        &self,
        chat_id: &str,
        self_sender: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        let chat_dir = self.chat_dir(chat_id);
        let Some(chat) = read_chat_info(&chat_dir)? else {
            return Ok(None);
        };
        let messages = MessageLog::load(&chat_dir)?.records;
        let html = render_chat_html(
            &chat,
            &messages,
            self_sender,
            HtmlMediaMode::InlineBase64 {
                chat_dir: &chat_dir,
            },
        );
        let name = sanitize_path_segment(&chat.title);
        Ok(Some((format!("{name}.html"), html)))
    }

    /// Write a self-contained archive (HTML viewer, canonical files, all media) to `out` and
    /// return the suggested file name. Media is streamed, so chats of any size can be exported.
    pub fn export_chat_zip<W: Write + Seek>(
        &self,
        chat_id: &str,
        self_sender: Option<&str>,
        out: W,
    ) -> Result<Option<String>> {
        let chat_dir = self.chat_dir(chat_id);
        let Some(chat) = read_chat_info(&chat_dir)? else {
            return Ok(None);
        };
        let messages = MessageLog::load(&chat_dir)?.records;
        let html = render_chat_html(&chat, &messages, self_sender, HtmlMediaMode::RelativePaths);

        let text_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        // Photos and videos are already compressed.
        let media_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);

        let mut zip = zip::ZipWriter::new(out);
        zip.start_file("index.html", text_opts)?;
        zip.write_all(html.as_bytes())?;
        zip.start_file("chat.json", text_opts)?;
        zip.write_all(serde_json::to_string_pretty(&chat)?.as_bytes())?;
        if let Ok(mut jsonl) = File::open(chat_dir.join("messages.jsonl")) {
            zip.start_file("messages.jsonl", text_opts.large_file(true))?;
            io::copy(&mut jsonl, &mut zip)?;
        }

        let mut added = HashSet::new();
        for att in messages.iter().filter_map(|m| m.media.as_ref()) {
            if added.insert(att.path.as_str())
                && let Some(full) = self.resolve_media_file(chat_id, &att.path)
            {
                zip.start_file(att.path.replace('\\', "/"), media_opts)?;
                io::copy(&mut File::open(&full)?, &mut zip)?;
            }
        }
        zip.finish()?;
        Ok(Some(format!("{}.zip", sanitize_path_segment(&chat.title))))
    }
}
