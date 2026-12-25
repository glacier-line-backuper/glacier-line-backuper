//! Canonical JSONL + Media Folder Storage & Rebuildable SQLite FTS5 Index (`glb-store`).
//!
//! - `backup/chats/<chat_id>/messages.jsonl` + `chat.json` + `media/` is the single source of truth
//!   (`canonical`).
//! - `index.db` (SQLite + FTS5 trigram) is a disposable, rebuildable query layer (`index`, `query`).
//!
//! Every change to canonical files holds the store-wide write lock and goes through
//! [`BackupStore::commit_canonical`], which keeps the index consistent even if the process dies
//! between the two writes.

mod canonical;
mod export;
mod html_export;
mod index;
mod integrity;
mod media;
mod query;

pub use canonical::{atomic_write, sanitize_filename};
pub use media::MediaUpload;
pub use query::{MessageWindow, SearchFilter};

use anyhow::{Context, Result};
use canonical::{MessageLog, read_chat_info, sanitize_path_segment, write_chat_info};
use chrono::Local;
use glb_dedup::{DedupOutcome, align_and_dedup, merge_history_slice};
use glb_model::{
    BackupManifest, ChatInfo, Edition, FORMAT_VERSION, ImportResult, MessageRecord, Sender,
};
use index::{
    META_BACKUP_DIR, META_DIRTY, clear_all, clear_chat_messages, get_meta, init_schema,
    insert_message_row, refresh_chat_aggregates, set_meta, upsert_chat_row,
};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};
use tracing::{info, warn};

pub struct BackupStore {
    backup_dir: RwLock<PathBuf>,
    edition: Edition,
    /// Serialises all changes to canonical files. Always taken before `conn`.
    write_lock: Mutex<()>,
    conn: Mutex<Connection>,
}

/// Result of an ingest, including where each incoming message ended up.
pub struct IngestOutcome {
    pub result: ImportResult,
    /// `(index in the incoming sequence, stored record)` for each message added at the end.
    pub appended: Vec<(usize, MessageRecord)>,
}

impl BackupStore {
    /// Open (or initialize) a `BackupStore` pointing at `backup_dir` for canonical JSONL files
    /// and `index_path` for the SQLite index database.
    pub fn open(backup_dir: PathBuf, index_path: PathBuf, edition: Edition) -> Result<Self> {
        init_backup_dir(&backup_dir, edition)?;
        if let Some(parent) = index_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&index_path)
            .with_context(|| format!("Failed to open SQLite index {}", index_path.display()))?;
        init_schema(&conn)?;

        let store = Self {
            backup_dir: RwLock::new(backup_dir),
            edition,
            write_lock: Mutex::new(()),
            conn: Mutex::new(conn),
        };
        if let Some(reason) = store.stale_index_reason()? {
            info!("Rebuilding SQLite index: {reason}");
            store.rebuild_index_from_disk()?;
        }
        Ok(store)
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.backup_dir
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_guard(&self) -> MutexGuard<'_, ()> {
        self.write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn chat_dir(&self, chat_id: &str) -> PathBuf {
        self.backup_dir()
            .join("chats")
            .join(sanitize_path_segment(chat_id))
    }

    fn stale_index_reason(&self) -> Result<Option<&'static str>> {
        let backup_dir = self.backup_dir();
        let on_disk = chat_dirs(&backup_dir)?.len() as i64;
        let conn = self.conn();
        let indexed: i64 = conn.query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0))?;
        Ok(if is_dirty(&conn)? {
            Some("a previous write was interrupted")
        } else if get_meta(&conn, META_BACKUP_DIR)?.as_deref()
            != Some(&*backup_dir.to_string_lossy())
        {
            Some("it was not built from this backup folder")
        } else if indexed != on_disk {
            Some("the number of chats on disk changed")
        } else {
            None
        })
    }

    /// Switch the canonical backup folder at runtime, initializing it if necessary and rebuilding
    /// the search index from it. If that fails the current folder stays active.
    pub fn relocate_backup_dir(&self, new_dir: PathBuf) -> Result<(usize, usize)> {
        let _write = self.write_guard();
        init_backup_dir(&new_dir, self.edition)
            .with_context(|| format!("無法使用備份資料夾 {}", new_dir.display()))?;
        let counts = self.rebuild_index(&new_dir)?;
        *self
            .backup_dir
            .write()
            .unwrap_or_else(PoisonError::into_inner) = new_dir;
        Ok(counts)
    }

    /// Read all canonical `messages.jsonl` records for `chat_id` from disk.
    pub fn read_messages_jsonl_on_disk(&self, chat_id: &str) -> Result<Vec<MessageRecord>> {
        Ok(MessageLog::load(&self.chat_dir(chat_id))?.records)
    }

    /// Store the messages missing from a chat; see [`BackupStore::ingest_with_mapping`].
    pub fn ingest_chat_messages(
        &self,
        incoming_chat: ChatInfo,
        incoming_messages: Vec<MessageRecord>,
    ) -> Result<ImportResult> {
        Ok(self
            .ingest_with_mapping(incoming_chat, incoming_messages)?
            .result)
    }

    /// Deduplicate incoming messages against canonical `messages.jsonl`, store the missing ones,
    /// update `chat.json` + `manifest.json`, and index the changes in SQLite.
    pub fn ingest_with_mapping(
        &self,
        incoming_chat: ChatInfo,
        incoming_messages: Vec<MessageRecord>,
    ) -> Result<IngestOutcome> {
        self.ingest_with_strategy(incoming_chat, incoming_messages, align_and_dedup)
    }

    /// Merge a deep-scrolled historical slice into canonical `messages.jsonl`, filling middle
    /// `HistoryGap` holes in place (renumbering `seq` when earlier messages are inserted).
    pub fn ingest_history_backfill(
        &self,
        incoming_chat: ChatInfo,
        incoming_messages: Vec<MessageRecord>,
    ) -> Result<IngestOutcome> {
        self.ingest_with_strategy(incoming_chat, incoming_messages, merge_history_slice)
    }

    fn ingest_with_strategy(
        &self,
        incoming_chat: ChatInfo,
        incoming_messages: Vec<MessageRecord>,
        dedup_fn: impl FnOnce(&[MessageRecord], Vec<MessageRecord>) -> DedupOutcome,
    ) -> Result<IngestOutcome> {
        let _write = self.write_guard();
        let chat_id = incoming_chat.chat_id.clone();
        let chat_dir = self.chat_dir(&chat_id);
        fs::create_dir_all(chat_dir.join("media"))?;

        let chat = match read_chat_info(&chat_dir)? {
            Some(existing) => merge_chat_info(existing, incoming_chat),
            None => incoming_chat,
        };
        let mut log = MessageLog::load(&chat_dir)?;
        let parsed_count = incoming_messages.len();
        let outcome = dedup_fn(&log.records, incoming_messages);
        let unsent_seqs = outcome.newly_unsent_seqs;
        let appended = outcome.to_append;

        for m in &mut log.records {
            m.unsent |= unsent_seqs.contains(&m.seq);
        }

        let mut existing_auth_ids: std::collections::HashSet<String> = log
            .records
            .iter()
            .filter(|m| !m.id.starts_with("msg_"))
            .map(|m| m.id.clone())
            .collect();
        let mut extra_dups = 0usize;
        let mut filtered_backfill = Vec::with_capacity(outcome.to_backfill.len());
        for ((pos, msg), from_idx) in outcome.to_backfill.into_iter().zip(outcome.backfilled_from) {
            if !msg.id.starts_with("msg_") && !existing_auth_ids.insert(msg.id.clone()) {
                extra_dups += 1;
                continue;
            }
            filtered_backfill.push((pos, from_idx, msg));
        }

        let backfilled_count = filtered_backfill.len();
        let renumbered = backfilled_count > 0;
        let mut backfilled_positions = Vec::new();
        if renumbered {
            backfilled_positions = insert_backfill(&mut log.records, filtered_backfill);
            let mut backfill_ids = std::collections::HashSet::with_capacity(log.records.len());
            for m in &mut log.records {
                if !backfill_ids.insert(m.id.clone()) {
                    m.id = format!("{}_s{}", m.id, m.seq);
                    backfill_ids.insert(m.id.clone());
                }
            }
        }
        let mut seen_ids: std::collections::HashSet<String> =
            log.records.iter().map(|m| m.id.clone()).collect();
        let mut next_seq = log.records.last().map_or(1, |m| m.seq + 1);
        let mut kept_appended = Vec::with_capacity(appended.len());
        let mut kept_from = Vec::with_capacity(outcome.appended_from.len());
        for (from_idx, mut m) in outcome.appended_from.into_iter().zip(appended) {
            if !m.id.starts_with("msg_") && seen_ids.contains(&m.id) {
                extra_dups += 1;
                continue;
            }
            m.seq = next_seq;
            next_seq += 1;
            if m.id.starts_with("msg_") && seen_ids.contains(&m.id) {
                m.id = format!("{}_s{}", m.id, m.seq);
            }
            seen_ids.insert(m.id.clone());
            kept_appended.push(m);
            kept_from.push(from_idx);
        }
        let appended = kept_appended;
        let mut stored_mapping: Vec<(usize, MessageRecord)> = backfilled_positions
            .into_iter()
            .map(|(from_idx, record_idx)| (from_idx, log.records[record_idx].clone()))
            .collect();

        let manifest_path = self.backup_dir().join("manifest.json");
        self.commit_canonical(
            || {
                write_chat_info(&chat_dir, &chat)?;
                if renumbered || !unsent_seqs.is_empty() {
                    log.records.extend_from_slice(&appended);
                    log.rewrite()?;
                } else {
                    log.append(&appended)?;
                }
                touch_manifest(&manifest_path, self.edition)
            },
            |tx| {
                upsert_chat_row(tx, &chat)?;
                if renumbered {
                    clear_chat_messages(tx, &chat_id)?;
                    for msg in &MessageLog::load(&chat_dir)?.records {
                        insert_message_row(tx, msg)?;
                    }
                } else {
                    for seq in &unsent_seqs {
                        tx.execute(
                            "UPDATE messages SET unsent = 1 WHERE chat_id = ?1 AND seq = ?2",
                            params![&chat_id, *seq as i64],
                        )?;
                    }
                    for msg in &appended {
                        insert_message_row(tx, msg)?;
                    }
                }
                refresh_chat_aggregates(tx, &chat_id)
            },
        )?;

        stored_mapping.extend(kept_from.into_iter().zip(appended));
        Ok(IngestOutcome {
            result: ImportResult {
                chat_id,
                chat_title: chat.title,
                parsed_count,
                appended_count: stored_mapping.len(),
                backfilled_count,
                duplicate_count: outcome.duplicate_count + extra_dups,
                unsent_count: unsent_seqs.len(),
            },
            appended: stored_mapping,
        })
    }

    /// Run a canonical file change followed by the matching index update. The caller must hold
    /// the write lock.
    ///
    /// The index is flagged dirty for the duration, so if either step fails or the process is
    /// killed, the next change (or the next start) rebuilds it from the canonical files.
    fn commit_canonical(
        &self,
        write_files: impl FnOnce() -> Result<()>,
        update_index: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<()> {
        let was_dirty = {
            let conn = self.conn();
            let was_dirty = is_dirty(&conn)?;
            set_meta(&conn, META_DIRTY, "1")?;
            was_dirty
        };
        write_files()?;
        if was_dirty {
            self.rebuild_index(&self.backup_dir())?;
            return Ok(());
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        update_index(&tx)?;
        set_meta(&tx, META_DIRTY, "0")?;
        tx.commit()?;
        Ok(())
    }

    /// Rebuild the entire SQLite + FTS5 index from canonical `backup/chats/*` files on disk.
    /// Returns `(chat_count, message_count)`.
    pub fn rebuild_index_from_disk(&self) -> Result<(usize, usize)> {
        let _write = self.write_guard();
        self.rebuild_index(&self.backup_dir())
    }

    /// Flag an existing message (by authoritative `id`, e.g. `line_<messageId>` from a Bot
    /// `unsend` webhook) as `unsent = true`, preserving its original text and media intact.
    pub fn mark_message_unsent_by_id(&self, chat_id: &str, message_id: &str) -> Result<bool> {
        let _write = self.write_guard();
        let chat_dir = self.chat_dir(chat_id);
        if !chat_dir.exists() {
            return Ok(false);
        }
        let mut log = MessageLog::load(&chat_dir)?;
        let mut updated_seqs = Vec::new();
        for m in &mut log.records {
            if m.id == message_id && !m.unsent {
                m.unsent = true;
                updated_seqs.push(m.seq);
            }
        }
        if updated_seqs.is_empty() {
            return Ok(false);
        }
        let manifest_path = self.backup_dir().join("manifest.json");
        self.commit_canonical(
            || {
                log.rewrite()?;
                touch_manifest(&manifest_path, self.edition)
            },
            |tx| {
                for seq in &updated_seqs {
                    tx.execute(
                        "UPDATE messages SET unsent = 1 WHERE chat_id = ?1 AND seq = ?2",
                        params![chat_id, *seq as i64],
                    )?;
                }
                Ok(())
            },
        )?;
        Ok(true)
    }

    fn rebuild_index(&self, backup_dir: &Path) -> Result<(usize, usize)> {
        let dirs = chat_dirs(backup_dir)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        clear_all(&tx)?;
        let mut msg_cnt = 0usize;
        for dir in &dirs {
            let log = MessageLog::load(dir)?;
            let chat = match read_chat_info(dir)? {
                Some(chat) => chat,
                None => {
                    let recovered = recover_chat_info(dir, &log.records);
                    if !log.records.is_empty() {
                        let _ = write_chat_info(dir, &recovered);
                    }
                    recovered
                }
            };
            upsert_chat_row(&tx, &chat)?;
            let mut seen_ids = std::collections::HashSet::with_capacity(log.records.len());
            for msg in &log.records {
                if !msg.id.starts_with("msg_") && !seen_ids.insert(msg.id.clone()) {
                    continue;
                }
                if msg.id.starts_with("msg_") && !seen_ids.insert(msg.id.clone()) {
                    let mut disambiguated = msg.clone();
                    disambiguated.id = format!("{}_s{}", msg.id, msg.seq);
                    seen_ids.insert(disambiguated.id.clone());
                    insert_message_row(&tx, &disambiguated)?;
                    msg_cnt += 1;
                    continue;
                }
                insert_message_row(&tx, msg)?;
                msg_cnt += 1;
            }
            refresh_chat_aggregates(&tx, &chat.chat_id)?;
        }
        set_meta(&tx, META_BACKUP_DIR, &backup_dir.to_string_lossy())?;
        set_meta(&tx, META_DIRTY, "0")?;
        tx.commit()?;
        info!(
            "Rebuilt SQLite index: {} chats, {msg_cnt} messages",
            dirs.len()
        );
        Ok((dirs.len(), msg_cnt))
    }
}

fn is_dirty(conn: &Connection) -> Result<bool> {
    Ok(get_meta(conn, META_DIRTY)?.as_deref() == Some("1"))
}

fn init_backup_dir(backup_dir: &Path, edition: Edition) -> Result<()> {
    fs::create_dir_all(backup_dir.join("chats"))
        .with_context(|| format!("Failed to create backup dir {}", backup_dir.display()))?;
    let manifest_path = backup_dir.join("manifest.json");
    if !manifest_path.exists() {
        touch_manifest(&manifest_path, edition)?;
    }
    Ok(())
}

/// Record the time of the latest change, keeping the other manifest fields.
fn touch_manifest(path: &Path, edition: Edition) -> Result<()> {
    let account_name = fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<BackupManifest>(&raw).ok())
        .and_then(|m| m.account_name);
    let manifest = BackupManifest {
        format_version: FORMAT_VERSION,
        edition,
        account_name,
        exported_at: Local::now().fixed_offset(),
    };
    atomic_write(path, serde_json::to_string_pretty(&manifest)?.as_bytes())
}

/// All chat folders, i.e. subfolders of `chats/` containing `chat.json` or `messages.jsonl`.
fn chat_dirs(backup_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(backup_dir.join("chats"))? {
        let dir = entry?.path();
        if dir.join("chat.json").is_file() || dir.join("messages.jsonl").is_file() {
            dirs.push(dir);
        }
    }
    dirs.sort();
    Ok(dirs)
}

/// Rebuild chat metadata from the messages when `chat.json` is damaged.
fn recover_chat_info(dir: &Path, messages: &[MessageRecord]) -> ChatInfo {
    let dir_name = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    warn!("Recovering chat metadata of {dir_name} from its messages");
    let members: BTreeMap<&str, &Sender> = messages
        .iter()
        .filter(|m| m.sender.id != "system")
        .map(|m| (m.sender.display_name.as_str(), &m.sender))
        .collect();
    ChatInfo {
        chat_id: messages
            .first()
            .map_or_else(|| dir_name.clone(), |m| m.chat_id.clone()),
        title: dir_name,
        is_group: members.len() > 2,
        members: members.into_values().cloned().collect(),
    }
}

fn merge_chat_info(existing: ChatInfo, incoming: ChatInfo) -> ChatInfo {
    let mut members: BTreeMap<String, Sender> = existing
        .members
        .into_iter()
        .map(|m| (m.display_name.clone(), m))
        .collect();
    for m in incoming.members {
        members.entry(m.display_name.clone()).or_insert(m);
    }
    ChatInfo {
        chat_id: incoming.chat_id,
        title: incoming.title,
        is_group: existing.is_group || incoming.is_group || members.len() > 2,
        members: members.into_values().collect(),
    }
}

/// Insert messages at their positions and renumber the whole chat, returning
/// `(incoming_idx, final_index_in_records)` for each inserted backfill record.
fn insert_backfill(
    records: &mut Vec<MessageRecord>,
    backfill: Vec<(usize, usize, MessageRecord)>,
) -> Vec<(usize, usize)> {
    let mut merged = Vec::with_capacity(records.len() + backfill.len());
    let mut mapped = Vec::with_capacity(backfill.len());
    let mut backfill = backfill.into_iter().peekable();
    for (idx, record) in records.drain(..).enumerate() {
        while let Some((_, from_idx, msg)) = backfill.next_if(|(position, _, _)| *position <= idx) {
            mapped.push((from_idx, merged.len()));
            merged.push(msg);
        }
        merged.push(record);
    }
    for (_, from_idx, msg) in backfill {
        mapped.push((from_idx, merged.len()));
        merged.push(msg);
    }
    for (idx, m) in merged.iter_mut().enumerate() {
        m.seq = idx as u64 + 1;
    }
    *records = merged;
    mapped
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    fs2::available_space(probe).ok()
}

pub fn is_cloud_synced_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.contains("mobile documents")
        || lower.contains("icloud")
        || lower.contains("dropbox")
        || lower.contains("onedrive")
        || lower.contains("google drive")
        || lower.contains("googledrive")
}

#[cfg(test)]
mod tests;
