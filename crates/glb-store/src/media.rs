//! Attaching and resolving media files (with magic-byte MIME sniffing, global cross-chat sticker
//! deduplication under `<backup_dir>/stickers/`, and transparent vault encryption).

use crate::canonical::{MessageLog, sanitize_filename};
use crate::crypto::VaultCipher;
use crate::index::refresh_chat_aggregates;
use crate::readings::SCREENS_DIR;
use crate::{BackupStore, sha256_hex};
use anyhow::{Context, Result, bail};
use glb_model::{
    MediaAttachment, MessageRecord, MessageType, ext_for_mime, guess_mime_from_filename,
    sniff_mime_from_bytes, strip_file_size_suffix,
};
use rusqlite::params;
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
        self.ensure_unlocked()?;
        let backup_dir = self.backup_dir();
        let chat_dir = self.chat_dir(chat_id);
        let mut log = MessageLog::load(&chat_dir, &self.cipher)?;
        if log.records.is_empty() {
            bail!("找不到聊天室訊息，無法附加媒體");
        }

        let results: Vec<Result<MessageRecord>> = uploads
            .into_iter()
            .map(|upload| {
                attach_one(
                    &backup_dir,
                    &chat_dir,
                    &mut log.records,
                    upload,
                    &self.cipher,
                )
            })
            .collect();
        let updated: Vec<&MessageRecord> = results.iter().flatten().collect();
        if updated.is_empty() {
            return Ok(results);
        }

        let cipher = self.cipher.clone();
        self.commit_canonical(
            || log.rewrite(&cipher),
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

    /// Safely resolve a relative `media/...` or `screens/...` (per-chat) or `stickers/...` (global deduplicated
    /// sticker pool) path, preventing traversal outside the backup directory.
    pub fn resolve_media_file(&self, chat_id: &str, rel_path: &str) -> Option<PathBuf> {
        let rel = Path::new(rel_path);
        let is_plain = rel
            .components()
            .all(|comp| matches!(comp, Component::Normal(_)));
        if !is_plain {
            return None;
        }
        let base = if rel.starts_with("stickers") {
            self.backup_dir()
        } else if rel.starts_with("media") || rel.starts_with(SCREENS_DIR) {
            self.chat_dir(chat_id)
        } else {
            return None;
        };
        // The path has no `..`, but a symlink inside the folder could still lead elsewhere (for
        // example to a private key), so the real location must lie inside the real folder.
        let full = base.join(rel);
        let real = full.canonicalize().ok()?;
        let real_base = base.canonicalize().ok()?;
        (real.starts_with(&real_base) && real.is_file()).then_some(full)
    }

    /// Read (and decrypt when vault encryption is enabled) a stored media or sticker file.
    pub fn read_media_bytes(&self, chat_id: &str, rel_path: &str) -> Result<Option<Vec<u8>>> {
        let Some(full) = self.resolve_media_file(chat_id, rel_path) else {
            return Ok(None);
        };
        Ok(Some(self.cipher.read_file(&full)?))
    }
}

fn attach_one(
    backup_dir: &Path,
    chat_dir: &Path,
    messages: &mut [MessageRecord],
    upload: MediaUpload,
    cipher: &VaultCipher,
) -> Result<MessageRecord> {
    let sniffed = sniff_mime_from_bytes(&upload.bytes);
    let provided_mime = upload
        .mime
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "application/octet-stream");
    let mime = match (sniffed, provided_mime) {
        (Some(s), _) => s.to_string(),
        (None, Some(p)) => p.to_string(),
        (None, None) => guess_mime_from_filename(&upload.filename).to_string(),
    };
    let filename = normalize_extension_for_mime(&sanitize_filename(&upload.filename), &mime);
    let inferred_type = MessageType::from_mime(&mime);
    let idx = find_target(
        messages,
        upload.target_id.as_deref(),
        upload.target_seq,
        &upload.filename,
        inferred_type,
    )?;
    let sha256 = sha256_hex(&upload.bytes);

    let path = if messages[idx].msg_type == MessageType::Sticker {
        // Global cross-chat sticker pool: identical stickers are stored once across ALL chats.
        store_shared_sticker(backup_dir, &mime, &sha256, &upload.bytes, cipher)?
    } else {
        // Per-chat content-addressed reuse for re-forwarded photos/files within the same chat.
        let reusable = messages.iter().find_map(|m| {
            let att = m.media.as_ref()?;
            let exists = if att.path.starts_with("stickers/") {
                backup_dir.join(&att.path).is_file()
            } else {
                chat_dir.join(&att.path).is_file()
            };
            (att.sha256.as_deref() == Some(&sha256) && exists).then(|| att.path.clone())
        });
        match reusable {
            Some(path) => path,
            None => store_file(
                chat_dir,
                &messages[idx],
                &filename,
                &sha256,
                &upload.bytes,
                cipher,
            )?,
        }
    };

    let target = &mut messages[idx];
    target.media = Some(MediaAttachment {
        more: Default::default(),
        path,
        mime: Some(mime),
        size: Some(upload.bytes.len() as u64),
        sha256: Some(sha256),
    });
    // Never overwrite a Text message carrying real chat text into a generic File attachment
    // (e.g. if an octet-stream blob was attached), while still allowing explicit Image/Video/Audio
    // attachment onto a Text message.
    let has_real_text = target
        .text
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty() && MessageType::from_placeholder(t).is_none());
    if matches!(target.msg_type, MessageType::Text | MessageType::Unknown)
        && !(target.msg_type == MessageType::Text
            && has_real_text
            && inferred_type == MessageType::File)
    {
        target.msg_type = inferred_type;
    }
    Ok(target.clone())
}

fn normalize_extension_for_mime(filename: &str, mime: &str) -> String {
    let Some(wanted_ext) = ext_for_mime(mime) else {
        return filename.to_string();
    };
    if let Some((stem, ext)) = filename.rsplit_once('.') {
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "bin" | "png" | "jpg" | "jpeg"
        ) && !ext.eq_ignore_ascii_case(wanted_ext)
            && !(wanted_ext == "jpg" && ext.eq_ignore_ascii_case("jpeg"))
        {
            return format!("{stem}.{wanted_ext}");
        }
        return filename.to_string();
    }
    format!("{filename}.{wanted_ext}")
}

fn store_shared_sticker(
    backup_dir: &Path,
    mime: &str,
    sha256: &str,
    bytes: &[u8],
    cipher: &VaultCipher,
) -> Result<String> {
    let ext = ext_for_mime(mime).unwrap_or("png");
    let rel = format!("stickers/{}.{ext}", &sha256[..24]);
    let full = backup_dir.join(&rel);
    if !full.is_file() {
        cipher.write_file(&full, bytes)?;
    }
    Ok(rel)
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
                && m.msg_type == MessageType::File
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
    cipher: &VaultCipher,
) -> Result<String> {
    let dir = message.timestamp.format("media/%Y/%m");
    let mut rel = format!("{dir}/{}_{filename}", message.seq);
    let existing = chat_dir.join(&rel);
    if existing.exists() {
        if cipher
            .read_file(&existing)
            .is_ok_and(|current| current == bytes)
        {
            return Ok(rel);
        }
        rel = format!("{dir}/{}_{}_{filename}", message.seq, &sha256[..12]);
    }
    cipher.write_file(&chat_dir.join(&rel), bytes)?;
    Ok(rel)
}
