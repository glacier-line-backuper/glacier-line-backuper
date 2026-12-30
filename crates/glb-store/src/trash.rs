//! Deleting chats and messages: everything goes to a trash first and leaves it either by being
//! restored or, after [`TRASH_RETENTION_DAYS`], by being removed for good.
//!
//! A deleted chat is its whole folder moved to `<backup>/trash/<trash id>/`. A deleted message
//! stays in `messages.jsonl` with `deleted_at` set, so that a later import or sync still
//! recognises it. Once it is removed for good only its fingerprint is kept (`purged.json`), which
//! is enough to keep the next sync from storing the message again.

use crate::canonical::{MessageLog, read_chat_info, sanitize_path_segment};
use crate::crypto::VaultCipher;
use crate::index::{clear_chat_messages, delete_message_row, insert_message_row};
use crate::readings::{SCREENS_DIR, add_run, read_runs, screens_of, write_runs};
use crate::{BackupStore, index_chat_dir, recover_chat_info, refresh_chat_aggregates};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, FixedOffset, Local};
use glb_dedup::{DedupOutcome, message_fingerprint_hex};
use glb_model::MessageRecord;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// How long something stays in the trash before it is removed for good.
pub const TRASH_RETENTION_DAYS: i64 = 30;

const TRASH_DIR: &str = "trash";
/// Written into a chat folder when it is moved to the trash.
const TRASH_META_FILE: &str = "trashed.json";
/// Fingerprints of the messages of a chat that were removed for good.
const PURGED_FILE: &str = "purged.json";

/// A chat in the trash.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashedChat {
    /// Names the folder in the trash; a chat deleted twice is there under two ids.
    #[serde(default)]
    pub trash_id: String,
    pub chat_id: String,
    pub title: String,
    pub is_group: bool,
    pub message_count: u64,
    pub deleted_at: DateTime<FixedOffset>,
    #[serde(default)]
    pub purge_at: Option<DateTime<FixedOffset>>,
}

/// A message in the trash.
#[derive(Debug, Clone, Serialize)]
pub struct TrashedMessage {
    pub chat_id: String,
    pub chat_title: String,
    pub message: MessageRecord,
    pub deleted_at: DateTime<FixedOffset>,
    pub purge_at: DateTime<FixedOffset>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TrashListing {
    pub retention_days: i64,
    pub chats: Vec<TrashedChat>,
    pub messages: Vec<TrashedMessage>,
}

fn purge_time(deleted_at: DateTime<FixedOffset>) -> DateTime<FixedOffset> {
    deleted_at + Duration::days(TRASH_RETENTION_DAYS)
}

/// Forget that these messages were removed for good, so that they can be stored again: an
/// archive that is imported brings back what was removed after archiving.
pub(crate) fn forget_purged(
    chat_dir: &Path,
    cipher: &VaultCipher,
    messages: &[MessageRecord],
) -> Result<()> {
    let mut purged = read_purged(chat_dir, cipher);
    if purged.is_empty() {
        return Ok(());
    }
    let before = purged.len();
    for msg in messages {
        let fingerprint = message_fingerprint_hex(msg);
        if let Some(index) = purged.iter().position(|p| *p == fingerprint) {
            purged.swap_remove(index);
        }
    }
    if purged.len() != before {
        cipher.write_file(
            &chat_dir.join(PURGED_FILE),
            serde_json::to_string(&purged)?.as_bytes(),
        )?;
    }
    Ok(())
}

fn read_purged(chat_dir: &Path, cipher: &VaultCipher) -> Vec<String> {
    let path = chat_dir.join(PURGED_FILE);
    if !path.is_file() {
        return Vec::new();
    }
    cipher
        .read_file(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Leave out of an ingest the messages that the user removed for good: LINE may still have them,
/// and the next sync or import would otherwise store them again.
pub(crate) fn drop_purged(chat_dir: &Path, cipher: &VaultCipher, outcome: &mut DedupOutcome) {
    let purged = read_purged(chat_dir, cipher);
    if purged.is_empty() {
        return;
    }
    // One fingerprint stands for one message: of two identical messages sent in the same minute
    // the user may have removed only one.
    let mut left: HashMap<String, usize> = HashMap::new();
    for fingerprint in purged {
        *left.entry(fingerprint).or_default() += 1;
    }
    let mut is_purged = |msg: &MessageRecord| match left.get_mut(&message_fingerprint_hex(msg)) {
        Some(count) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    };
    let mut dropped = 0usize;

    let backfill = std::mem::take(&mut outcome.to_backfill);
    let backfilled_from = std::mem::take(&mut outcome.backfilled_from);
    for (entry, from) in backfill.into_iter().zip(backfilled_from) {
        if is_purged(&entry.1) {
            dropped += 1;
        } else {
            outcome.to_backfill.push(entry);
            outcome.backfilled_from.push(from);
        }
    }
    let append = std::mem::take(&mut outcome.to_append);
    let appended_from = std::mem::take(&mut outcome.appended_from);
    for (msg, from) in append.into_iter().zip(appended_from) {
        if is_purged(&msg) {
            dropped += 1;
        } else {
            outcome.to_append.push(msg);
            outcome.appended_from.push(from);
        }
    }
    outcome.duplicate_count += dropped;
}

impl BackupStore {
    fn trash_root(&self) -> PathBuf {
        self.backup_dir().join(TRASH_DIR)
    }

    /// The folder of a trashed chat. `trash_id` comes from a request, so it must be a single
    /// plain folder name.
    fn trashed_chat_dir(&self, trash_id: &str) -> Result<PathBuf> {
        if trash_id.is_empty()
            || trash_id.starts_with('.')
            || sanitize_path_segment(trash_id) != trash_id
        {
            bail!("垃圾桶項目識別碼無效");
        }
        let dir = self.trash_root().join(trash_id);
        if !dir.is_dir() {
            bail!("垃圾桶中找不到這個聊天室");
        }
        Ok(dir)
    }

    fn read_trashed_chat(&self, dir: &Path) -> Option<TrashedChat> {
        let bytes = self.cipher.read_file(&dir.join(TRASH_META_FILE)).ok()?;
        let mut chat: TrashedChat = serde_json::from_slice(&bytes).ok()?;
        chat.trash_id = dir.file_name()?.to_string_lossy().into_owned();
        chat.purge_at = Some(purge_time(chat.deleted_at));
        Some(chat)
    }

    fn trashed_chats(&self) -> Vec<TrashedChat> {
        let Ok(entries) = fs::read_dir(self.trash_root()) else {
            return Vec::new();
        };
        let mut chats: Vec<TrashedChat> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter_map(|dir| self.read_trashed_chat(&dir))
            .collect();
        chats.sort_by_key(|chat| std::cmp::Reverse(chat.deleted_at));
        chats
    }

    /// Everything in the trash, most recently deleted first.
    pub fn list_trash(&self) -> Result<TrashListing> {
        self.ensure_unlocked()?;
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT t.record_json, COALESCE(c.title, t.chat_id)
             FROM trashed_messages t LEFT JOIN chats c ON c.chat_id = t.chat_id
             ORDER BY t.deleted_epoch_ms DESC, t.seq DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut messages = Vec::new();
        for row in rows {
            let (json, chat_title) = row?;
            let Ok(message) = serde_json::from_str::<MessageRecord>(&json) else {
                continue;
            };
            let Some(deleted_at) = message.deleted_at else {
                continue;
            };
            messages.push(TrashedMessage {
                chat_id: message.chat_id.clone(),
                chat_title,
                message,
                deleted_at,
                purge_at: purge_time(deleted_at),
            });
        }
        Ok(TrashListing {
            retention_days: TRASH_RETENTION_DAYS,
            chats: self.trashed_chats(),
            messages,
        })
    }

    /// Move a whole chat to the trash.
    pub fn delete_chat(&self, chat_id: &str) -> Result<TrashedChat> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        if !chat_dir.is_dir() {
            bail!("找不到聊天室 {chat_id}");
        }
        let log = MessageLog::load(&chat_dir, &self.cipher)?;
        let info = read_chat_info(&chat_dir, &self.cipher)?
            .unwrap_or_else(|| recover_chat_info(&chat_dir, &log.records));
        let deleted_at = Local::now().fixed_offset();
        let trash_id = format!(
            "{}__{}",
            sanitize_path_segment(chat_id),
            deleted_at.timestamp_millis()
        );
        let trashed = TrashedChat {
            trash_id: trash_id.clone(),
            chat_id: info.chat_id.clone(),
            title: info.title,
            is_group: info.is_group,
            message_count: log
                .records
                .iter()
                .filter(|m| m.deleted_at.is_none())
                .count() as u64,
            deleted_at,
            purge_at: Some(purge_time(deleted_at)),
        };
        let dest = self.trash_root().join(&trash_id);
        let cipher = self.cipher.clone();
        self.commit_canonical(
            || {
                fs::create_dir_all(self.trash_root())?;
                cipher.write_file(
                    &chat_dir.join(TRASH_META_FILE),
                    serde_json::to_string_pretty(&trashed)?.as_bytes(),
                )?;
                fs::rename(&chat_dir, &dest)
                    .with_context(|| format!("無法將聊天室移到垃圾桶 {}", dest.display()))
            },
            |tx| {
                clear_chat_messages(tx, chat_id)?;
                tx.execute("DELETE FROM chats WHERE chat_id = ?1", [chat_id])?;
                Ok(())
            },
        )?;
        info!("Moved chat {chat_id} to the trash as {trash_id}");
        Ok(trashed)
    }

    /// Bring a chat back from the trash. If the chat was backed up again in the meantime, the
    /// trashed messages are merged into it.
    pub fn restore_chat(&self, trash_id: &str) -> Result<String> {
        self.ensure_unlocked()?;
        let src = self.trashed_chat_dir(trash_id)?;
        let trashed = self
            .read_trashed_chat(&src)
            .context("垃圾桶中的聊天室資料不完整，無法還原")?;
        let chat_dir = self.chat_dir(&trashed.chat_id);

        if chat_dir.join("chat.json").is_file() || chat_dir.join("messages.jsonl").is_file() {
            let log = MessageLog::load(&src, &self.cipher)?;
            let info = read_chat_info(&src, &self.cipher)?
                .unwrap_or_else(|| recover_chat_info(&src, &log.records));
            copy_missing_files(&src.join("media"), &chat_dir.join("media"))?;
            copy_missing_files(&src.join(SCREENS_DIR), &chat_dir.join(SCREENS_DIR))?;
            let runs = read_runs(&src, &self.cipher);
            if !runs.is_empty() {
                let mut all = read_runs(&chat_dir, &self.cipher);
                runs.into_iter().for_each(|run| add_run(&mut all, run));
                write_runs(&chat_dir, all, &self.cipher)?;
            }
            let mut purged = read_purged(&chat_dir, &self.cipher);
            let before = purged.len();
            purged.extend(read_purged(&src, &self.cipher));
            if purged.len() != before {
                self.cipher.write_file(
                    &chat_dir.join(PURGED_FILE),
                    serde_json::to_string(&purged)?.as_bytes(),
                )?;
            }
            self.ingest_history_backfill(info, log.records)?;
            let _write = self.write_guard();
            fs::remove_dir_all(&src)?;
            info!("Merged trashed chat {trash_id} into the chat that was backed up again");
            return Ok(trashed.chat_id);
        }

        let _write = self.write_guard();
        let backup_dir = self.backup_dir();
        let cipher = self.cipher.clone();
        let chat_id = trashed.chat_id.clone();
        self.commit_canonical(
            || {
                fs::create_dir_all(backup_dir.join("chats"))?;
                // A leftover empty folder (a sync creates `media/` first) must not block the move.
                let _ = fs::remove_dir_all(&chat_dir);
                fs::rename(&src, &chat_dir)
                    .with_context(|| format!("無法從垃圾桶還原到 {}", chat_dir.display()))?;
                let _ = fs::remove_file(chat_dir.join(TRASH_META_FILE));
                Ok(())
            },
            |tx| {
                clear_chat_messages(tx, &chat_id)?;
                index_chat_dir(tx, &backup_dir, &chat_dir, &cipher)?;
                Ok(())
            },
        )?;
        info!("Restored chat {chat_id} from the trash");
        Ok(trashed.chat_id)
    }

    /// Remove a trashed chat for good.
    pub fn purge_chat(&self, trash_id: &str) -> Result<()> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let dir = self.trashed_chat_dir(trash_id)?;
        fs::remove_dir_all(&dir).with_context(|| format!("無法刪除 {}", dir.display()))?;
        info!("Removed trashed chat {trash_id} for good");
        Ok(())
    }

    /// Move messages of one chat to the trash. Returns how many were moved.
    pub fn delete_messages(&self, chat_id: &str, ids: &[String]) -> Result<usize> {
        let deleted_at = Local::now().fixed_offset();
        self.set_messages_deleted(chat_id, ids, Some(deleted_at))
    }

    /// Bring messages of one chat back from the trash. Returns how many came back.
    pub fn restore_messages(&self, chat_id: &str, ids: &[String]) -> Result<usize> {
        self.set_messages_deleted(chat_id, ids, None)
    }

    fn set_messages_deleted(
        &self,
        chat_id: &str,
        ids: &[String],
        deleted_at: Option<DateTime<FixedOffset>>,
    ) -> Result<usize> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        if !chat_dir.is_dir() {
            bail!("找不到聊天室 {chat_id}");
        }
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut log = MessageLog::load(&chat_dir, &self.cipher)?;
        let mut changed = Vec::new();
        for m in &mut log.records {
            if wanted.contains(m.id.as_str()) && m.deleted_at.is_some() != deleted_at.is_some() {
                m.deleted_at = deleted_at;
                changed.push(m.clone());
            }
        }
        if changed.is_empty() {
            return Ok(0);
        }
        let cipher = self.cipher.clone();
        self.commit_canonical(
            || log.rewrite(&cipher),
            |tx| {
                for m in &changed {
                    delete_message_row(tx, chat_id, &m.id)?;
                    insert_message_row(tx, m)?;
                }
                refresh_chat_aggregates(tx, chat_id)
            },
        )?;
        Ok(changed.len())
    }

    /// Remove trashed messages of one chat for good. Returns how many were removed.
    pub fn purge_messages(&self, chat_id: &str, ids: &[String]) -> Result<usize> {
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        self.purge_messages_where(chat_id, |m| wanted.contains(m.id.as_str()))
    }

    /// Remove trashed messages for good.
    fn purge_messages_where(
        &self,
        chat_id: &str,
        selected: impl Fn(&MessageRecord) -> bool,
    ) -> Result<usize> {
        self.remove_messages_for_good(chat_id, |m| m.deleted_at.is_some() && selected(m))
    }

    /// Take messages out of a chat without a way back, keeping only their fingerprints so that
    /// the next sync or import does not store them again. Returns how many were removed.
    pub(crate) fn remove_messages_for_good(
        &self,
        chat_id: &str,
        selected: impl Fn(&MessageRecord) -> bool,
    ) -> Result<usize> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        if !chat_dir.is_dir() {
            return Ok(0);
        }
        let mut log = MessageLog::load(&chat_dir, &self.cipher)?;
        let (gone, kept): (Vec<MessageRecord>, Vec<MessageRecord>) =
            std::mem::take(&mut log.records)
                .into_iter()
                .partition(|m| selected(m));
        log.records = kept;
        if gone.is_empty() {
            return Ok(0);
        }

        let mut purged = read_purged(&chat_dir, &self.cipher);
        purged.extend(gone.iter().map(message_fingerprint_hex));
        // A picture of the screen shows the message as well, so it goes with it.
        let shown: HashSet<String> = screens_of(&gone).into_iter().map(str::to_string).collect();
        let mut without_screens: Vec<(String, String)> = Vec::new();
        for m in &mut log.records {
            let mut changed = false;
            for reading in &mut m.readings {
                let before = reading.screens.len();
                reading.screens.retain(|path| !shown.contains(path));
                changed |= reading.screens.len() != before;
            }
            if changed {
                without_screens.push((m.id.clone(), serde_json::to_string(&m.readings)?));
            }
        }
        // A file is removed only when no remaining message shows it; stickers are shared by all
        // chats and stay.
        let still_used: HashSet<&str> = log
            .records
            .iter()
            .filter_map(|m| m.media.as_ref().map(|media| media.path.as_str()))
            .collect();
        let orphaned: Vec<PathBuf> = gone
            .iter()
            .filter_map(|m| m.media.as_ref())
            .filter(|media| media.path.starts_with("media/") && !media.path.contains(".."))
            .filter(|media| !still_used.contains(media.path.as_str()))
            .map(|media| chat_dir.join(&media.path))
            .chain(shown.iter().map(|path| chat_dir.join(path)))
            .collect();

        let cipher = self.cipher.clone();
        self.commit_canonical(
            || {
                cipher.write_file(
                    &chat_dir.join(PURGED_FILE),
                    serde_json::to_string(&purged)?.as_bytes(),
                )?;
                log.rewrite(&cipher)?;
                for file in &orphaned {
                    if let Err(err) = fs::remove_file(file)
                        && err.kind() != std::io::ErrorKind::NotFound
                    {
                        warn!("Could not remove {}: {err}", file.display());
                    }
                }
                Ok(())
            },
            |tx| {
                for m in &gone {
                    delete_message_row(tx, chat_id, &m.id)?;
                }
                for (id, readings) in &without_screens {
                    tx.execute(
                        "UPDATE messages SET readings_json = ?3 WHERE chat_id = ?1 AND id = ?2",
                        [chat_id, id, readings],
                    )?;
                }
                refresh_chat_aggregates(tx, chat_id)
            },
        )?;
        Ok(gone.len())
    }

    fn chats_with_trashed_messages(&self, before_epoch_ms: Option<i64>) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT DISTINCT chat_id FROM trashed_messages WHERE deleted_epoch_ms < ?1")?;
        let rows = stmt.query_map([before_epoch_ms.unwrap_or(i64::MAX)], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    }

    /// Remove everything in the trash for good. Returns `(chats, messages)` removed.
    pub fn empty_trash(&self) -> Result<(usize, usize)> {
        self.purge_trash(None)
    }

    /// Remove for good what has been in the trash longer than [`TRASH_RETENTION_DAYS`].
    pub fn purge_expired_trash(&self) -> Result<(usize, usize)> {
        let cutoff = Local::now().fixed_offset() - Duration::days(TRASH_RETENTION_DAYS);
        self.purge_trash(Some(cutoff))
    }

    fn purge_trash(&self, deleted_before: Option<DateTime<FixedOffset>>) -> Result<(usize, usize)> {
        self.ensure_unlocked()?;
        let expired = |at: DateTime<FixedOffset>| deleted_before.is_none_or(|cutoff| at < cutoff);
        let mut chats = 0usize;
        for chat in self.trashed_chats() {
            if expired(chat.deleted_at) {
                self.purge_chat(&chat.trash_id)?;
                chats += 1;
            }
        }
        let mut messages = 0usize;
        let cutoff_ms = deleted_before.map(|cutoff| cutoff.timestamp_millis());
        for chat_id in self.chats_with_trashed_messages(cutoff_ms)? {
            messages +=
                self.purge_messages_where(&chat_id, |m| m.deleted_at.is_some_and(expired))?;
        }
        if chats + messages > 0 {
            info!("Trash: removed {chats} chat(s) and {messages} message(s) for good");
        }
        Ok((chats, messages))
    }
}

/// Copy the files of `from` that `to` does not have yet, keeping the folder structure.
fn copy_missing_files(from: &Path, to: &Path) -> Result<()> {
    let Ok(entries) = fs::read_dir(from) else {
        return Ok(());
    };
    fs::create_dir_all(to)?;
    for entry in entries.flatten() {
        let (src, dest) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            copy_missing_files(&src, &dest)?;
        } else if !dest.exists() {
            fs::copy(&src, &dest)?;
        }
    }
    Ok(())
}
