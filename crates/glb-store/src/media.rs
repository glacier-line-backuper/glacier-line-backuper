//! Attaching and resolving media files inside a chat folder.

use crate::canonical::{MessageLog, atomic_write, sanitize_filename};
use crate::index::refresh_chat_aggregates;
use crate::{BackupStore, sha256_hex};
use anyhow::{Context, Result, bail};
use glb_model::{
    MediaAttachment, MessageRecord, MessageType, guess_mime_from_filename, strip_file_size_suffix,
};
use rusqlite::params;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub struct MediaUpload {
    /// Authoritative/permanent message ID (`id`, e.g. `line_<messageId>`) to attach to, resolved
    /// under the store write lock so concurrent TXT historical backfills renumbering `seq` can
    /// never shift an attachment onto the wrong message.
    pub target_id: Option<String>,
    /// Fallback `seq` lookup (e.g. explicit UI click on a bubble); ignored when `target_id` is set.
    pub target_seq: Option<u64>,
    pub filename: String,
    pub mime: Option<String>,
    pub bytes: Vec<u8>,
}

impl BackupStore {
    /// Attach one media file and return the updated message.
    pub fn attach_media_file(&self, chat_id: &str, upload: MediaUpload) -> Result<MessageRecord> {
        self.attach_media_files(chat_id, vec![upload])?.remove(0)
    }

    /// Attach several files, rewriting `messages.jsonl` once. Each upload succeeds or fails
    /// individually; results are in the order of `uploads`.
    pub fn attach_media_files(
        &self,
        chat_id: &str,
        uploads: Vec<MediaUpload>,
    ) -> Result<Vec<Result<MessageRecord>>> {
        let _write = self.write_guard();
        let chat_dir = self.chat_dir(chat_id);
        let mut log = MessageLog::load(&chat_dir)?;
        if log.records.is_empty() {
            bail!("找不到聊天室訊息，無法附加媒體");
        }

        let results: Vec<Result<MessageRecord>> = uploads
            .into_iter()
            .map(|upload| attach_one(&chat_dir, &mut log.records, upload))
            .collect();
        let updated: Vec<&MessageRecord> = results.iter().flatten().collect();
        if updated.is_empty() {
            return Ok(results);
        }

        self.commit_canonical(
            || log.rewrite(),
            |tx| {
                for rec in updated {
                    tx.execute(
                        "UPDATE messages SET media_json = ?1, msg_type = ?2
                         WHERE chat_id = ?3 AND id = ?4 AND seq = ?5",
                        params![
                            serde_json::to_string(&rec.media)?,
                            rec.msg_type.as_str(),
                            chat_id,
                            &rec.id,
                            rec.seq as i64
                        ],
                    )?;
                }
                refresh_chat_aggregates(tx, chat_id)
            },
        )?;
        Ok(results)
    }

    /// Safely resolve a relative `media/...` path inside a chat directory, preventing traversal.
    pub fn resolve_media_file(&self, chat_id: &str, rel_path: &str) -> Option<PathBuf> {
        let rel = Path::new(rel_path);
        let is_plain = rel
            .components()
            .all(|comp| matches!(comp, Component::Normal(_)));
        if !is_plain || !rel.starts_with("media") {
            return None;
        }
        Some(self.chat_dir(chat_id).join(rel)).filter(|p| p.is_file())
    }
}

fn attach_one(
    chat_dir: &Path,
    messages: &mut [MessageRecord],
    upload: MediaUpload,
) -> Result<MessageRecord> {
    let filename = sanitize_filename(&upload.filename);
    let mime = upload
        .mime
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| guess_mime_from_filename(&filename).to_string());
    let inferred_type = MessageType::from_mime(&mime);
    let idx = find_target(
        messages,
        upload.target_id.as_deref(),
        upload.target_seq,
        &upload.filename,
        inferred_type,
    )?;
    let sha256 = sha256_hex(&upload.bytes);

    // Content-addressed reuse: stickers and re-forwarded files are stored once per chat.
    let reusable = messages.iter().find_map(|m| {
        let att = m.media.as_ref()?;
        (att.sha256.as_deref() == Some(&sha256) && chat_dir.join(&att.path).is_file())
            .then(|| att.path.clone())
    });
    let path = match reusable {
        Some(path) => path,
        None => store_file(chat_dir, &messages[idx], &filename, &sha256, &upload.bytes)?,
    };

    let target = &mut messages[idx];
    target.media = Some(MediaAttachment {
        path,
        mime: Some(mime),
        size: Some(upload.bytes.len() as u64),
        sha256: Some(sha256),
    });
    if matches!(target.msg_type, MessageType::Text | MessageType::Unknown) {
        target.msg_type = inferred_type;
    }
    Ok(target.clone())
}

fn find_target(
    messages: &[MessageRecord],
    target_id: Option<&str>,
    target_seq: Option<u64>,
    filename: &str,
    media_type: MessageType,
) -> Result<usize> {
    if let Some(id) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
        return messages
            .iter()
            .position(|m| m.id == id && target_seq.is_none_or(|seq| m.seq == seq))
            .or_else(|| messages.iter().position(|m| m.id == id))
            .with_context(|| format!("找不到訊息識別碼 {id}"));
    }
    if let Some(seq) = target_seq {
        return messages
            .iter()
            .position(|m| m.seq == seq)
            .with_context(|| format!("找不到訊息序號 #{seq}"));
    }
    let wanted = filename.trim();
    let unattached = |m: &MessageRecord| m.media.is_none();
    messages
        .iter()
        .position(|m| {
            unattached(m)
                && m.text
                    .as_deref()
                    .is_some_and(|t| strip_file_size_suffix(t).eq_ignore_ascii_case(wanted))
        })
        .or_else(|| {
            messages
                .iter()
                .position(|m| unattached(m) && m.msg_type == media_type)
        })
        .context("找不到尚未附加原檔的對應訊息佔位（可直接在對話氣泡上點擊「附加原檔」指定）")
}

/// Write a new media file and return its path relative to the chat folder. Existing files are
/// never overwritten: other messages may refer to them.
fn store_file(
    chat_dir: &Path,
    message: &MessageRecord,
    filename: &str,
    sha256: &str,
    bytes: &[u8],
) -> Result<String> {
    let dir = message.timestamp.format("media/%Y/%m");
    let mut rel = format!("{dir}/{}_{filename}", message.seq);
    let existing = chat_dir.join(&rel);
    if existing.exists() {
        if fs::read(&existing).is_ok_and(|current| current == bytes) {
            return Ok(rel);
        }
        rel = format!("{dir}/{}_{}_{filename}", message.seq, &sha256[..12]);
    }
    atomic_write(&chat_dir.join(&rel), bytes)?;
    Ok(rel)
}
