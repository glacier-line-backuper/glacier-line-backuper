//! Canonical JSONL + Media Folder Storage, Optional AES-256-GCM Vault Encryption, Global Sticker
//! Pool, Sender Avatars & Rebuildable SQLite FTS5 Index (`glb-store`).

mod archive;
mod bring_back;
mod canonical;
mod crypto;
mod data_export;
mod export;
mod html_export;
mod index;
mod integrity;
mod keepsakes;
mod media;
mod query;
mod readings;
mod trash;

pub use archive::{
    ArchiveEntry, ArchiveImport, ArchiveMonth, ArchiveOverview, RemoteSummary, RemoteTarget,
    file_sha256,
};
pub use canonical::{atomic_write, sanitize_filename, sanitize_path_segment};
pub use data_export::{DataExportFormat, DateRange};
pub use keepsakes::{AlbumRead, KeepsakeFile, LeftFile, NoteRead, THUMBNAILS_ALBUM};
pub use media::MediaUpload;
pub use query::{MessageWindow, SearchFilter};
pub use readings::ChatMatch;
pub use trash::{LINE_SAVED_DIR, TRASH_RETENTION_DAYS, TrashListing, TrashedChat, TrashedMessage};

use anyhow::{Context, Result, bail};
use canonical::{MessageLog, read_chat_info, write_chat_info};
use chrono::Local;
use crypto::{ENCRYPTION_META_FILE, VaultCipher, build_new_vault_key};
use glb_dedup::{DedupOutcome, align_and_dedup, merge_history_slice};
use glb_model::{
    BackupManifest, ChatInfo, Edition, EncryptionStatus, FORMAT_VERSION, ImportResult,
    MessageRecord, MessageSource, MessageType, Sender, StorageBreakdown, TimestampPrecision,
    sniff_mime_from_bytes,
};
use index::{
    META_BACKUP_DIR, META_DIRTY, clear_all, clear_chat_messages, delete_message_row, get_meta,
    init_schema, insert_message_row, refresh_chat_aggregates, set_meta, upsert_chat_row,
};
use readings::{READINGS_FILE, SCREENS_DIR, index_coverage};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};
use tracing::{info, warn};

/// Bump whenever one-time index/canonical normalization rules are upgraded.
const META_NORMALIZE_VER: &str = "normalize_ver";
const CURRENT_NORMALIZE_VER: &str = "3";

pub struct BackupStore {
    backup_dir: RwLock<PathBuf>,
    index_path: PathBuf,
    edition: Edition,
    cipher: VaultCipher,
    /// Serialises all changes to canonical files. Always taken before `conn`.
    write_lock: Mutex<()>,
    conn: Mutex<Connection>,
}

/// Which stored chat a room seen in LINE corresponds to, see [`BackupStore::identify_chat`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatIdentity {
    /// The room is this stored chat.
    Known(String),
    /// Nothing stored matches: a chat to be created.
    New,
    /// Chats with this title exist, but all of them are known to be other rooms.
    SameTitleOtherRoom,
    /// Several stored chats could be this room and nothing tells them apart.
    Ambiguous,
}

/// Lock file inside the backup folder; holding its lock is the right to change canonical files.
const WRITE_LOCK_FILE: &str = ".glb-write.lock";

/// Held while canonical files are changed. The folder lock is released when its file is closed,
/// which happens before the thread lock is released.
struct WriteGuard<'a> {
    _folder_lock: Option<fs::File>,
    _thread_lock: MutexGuard<'a, ()>,
}

/// Result of an ingest, including where each incoming message ended up.
pub struct IngestOutcome {
    pub result: ImportResult,
    /// `(index in the incoming sequence, stored record)` for each newly stored message
    /// (covering both historical backfills and tail appends).
    pub appended: Vec<(usize, MessageRecord)>,
    /// The id of the stored message each incoming one was recognised as.
    pub matched_ids: Vec<(usize, String)>,
}

impl BackupStore {
    /// Open (or initialize) a `BackupStore` pointing at `backup_dir` for canonical JSONL files
    /// and `index_path` for the SQLite index database.
    ///
    /// If `<backup_dir>/encryption.json` exists, the store opens in **Locked** mode with an empty
    /// in-memory SQLite database (removing any plaintext on-disk `index.db` files) until
    /// [`BackupStore::unlock_encryption`] is called with the user's password.
    pub fn open(backup_dir: PathBuf, index_path: PathBuf, edition: Edition) -> Result<Self> {
        let cipher = VaultCipher::open(&backup_dir)?;
        if !cipher.is_encrypted() {
            init_backup_dir(&backup_dir, edition, &cipher)?;
        }
        if let Some(parent) = index_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let conn = if cipher.is_encrypted() {
            remove_sqlite_files_on_disk(&index_path);
            Connection::open_in_memory().context("Failed to open in-memory SQLite index")?
        } else {
            Connection::open(&index_path)
                .with_context(|| format!("Failed to open SQLite index {}", index_path.display()))?
        };
        init_schema(&conn)?;

        let store = Self {
            backup_dir: RwLock::new(backup_dir),
            index_path,
            edition,
            cipher,
            write_lock: Mutex::new(()),
            conn: Mutex::new(conn),
        };
        if !store.is_locked()
            && let Some(reason) = store.stale_index_reason()?
        {
            info!("Rebuilding SQLite index: {reason}");
            store.rebuild_index_from_disk()?;
        }
        if !store.is_locked()
            && let Err(err) = store.purge_expired_trash()
        {
            warn!("Could not clear expired items from the trash: {err:#}");
        }
        Ok(store)
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.backup_dir
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn index_path(&self) -> &Path {
        &self.index_path
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    pub fn encryption_status(&self) -> EncryptionStatus {
        self.cipher.status()
    }

    pub fn is_locked(&self) -> bool {
        self.cipher.is_locked()
    }

    pub(crate) fn ensure_unlocked(&self) -> Result<()> {
        if self.cipher.is_locked() {
            bail!("備份資料庫已加密上鎖，請先輸入密碼解鎖");
        }
        Ok(())
    }

    /// Unlock an encrypted backup directory using `password` and populate the in-memory FTS5 index.
    pub fn unlock_encryption(&self, password: &str) -> Result<EncryptionStatus> {
        let _write = self.write_guard();
        self.cipher.unlock(password)?;
        let dir = self.backup_dir();
        if self.cipher.conversion_pending() {
            info!("Finishing an interrupted encryption of the backup folder");
            self.finish_encryption(&dir)?;
        } else {
            // Versions up to 0.2.0 left the trash and the archive settings readable.
            for file in files_left_readable(&dir)? {
                self.encrypt_file(&file)?;
            }
        }
        let mem_conn = Connection::open_in_memory()?;
        init_schema(&mem_conn)?;
        *self.conn() = mem_conn;
        remove_sqlite_files_on_disk(&self.index_path);
        self.rebuild_index(&dir)?;
        Ok(self.cipher.status())
    }

    /// Convert the entire backup directory to `AES-256-GCM` encrypted storage on disk and switch
    /// the SQLite FTS5 index strictly to memory (wiping plaintext `index.db` from disk).
    pub fn enable_encryption(&self, password: &str) -> Result<EncryptionStatus> {
        let _write = self.write_guard();
        let backup_dir = self.backup_dir();
        self.begin_encryption(password, &backup_dir)?;
        self.finish_encryption(&backup_dir)?;

        let mem_conn = Connection::open_in_memory()?;
        init_schema(&mem_conn)?;
        *self.conn() = mem_conn;
        remove_sqlite_files_on_disk(&self.index_path);
        self.rebuild_index(&backup_dir)?;
        Ok(self.cipher.status())
    }

    /// Store the key material (salt and password verifier) on disk, marked as "conversion
    /// pending", before any file is encrypted. Were it written last, a crash or a full disk during
    /// the conversion would leave encrypted files whose key can never be derived again.
    fn begin_encryption(&self, password: &str, backup_dir: &Path) -> Result<()> {
        if self.cipher.is_encrypted() {
            bail!("此備份資料庫已啟用加密");
        }
        let (mut meta, key) = build_new_vault_key(password)?;
        meta.pending = true;
        atomic_write(
            &backup_dir.join(ENCRYPTION_META_FILE),
            serde_json::to_string_pretty(&meta)?.as_bytes(),
        )?;
        self.cipher.set_unlocked(meta, key);
        Ok(())
    }

    /// Encrypt every file that is still plaintext, then clear the "conversion pending" mark.
    /// Safe to run again after an interruption: files that are already encrypted are left alone.
    fn finish_encryption(&self, backup_dir: &Path) -> Result<()> {
        for file in collect_encryptable_files(backup_dir)? {
            self.encrypt_file(&file)?;
        }
        self.cipher.set_conversion_pending(backup_dir, false)
    }

    fn encrypt_file(&self, file: &Path) -> Result<()> {
        // Left over from an interrupted write: a plaintext copy nobody reads any more.
        if is_temporary_file(file) {
            fs::remove_file(file)?;
            return Ok(());
        }
        let raw = fs::read(file)?;
        let encrypted = self.cipher.encrypt_bytes(&raw)?;
        if encrypted != raw {
            write_as_it_was(file, &encrypted)?;
        }
        Ok(())
    }

    /// Decrypt the entire backup directory back to open plaintext JSONL + media files on disk and
    /// restore the on-disk SQLite FTS5 index.
    pub fn disable_encryption(&self, password: &str) -> Result<EncryptionStatus> {
        let _write = self.write_guard();
        if !self.cipher.is_encrypted() {
            return Ok(self.cipher.status());
        }
        self.cipher.verify_password(password)?;
        // Ensure unlocked so we can read every file cleanly:
        self.cipher.unlock(password)?;
        let backup_dir = self.backup_dir();

        // If this stops half-way, the folder stays an encrypted one with some plaintext files;
        // the mark makes the next unlock encrypt them again instead of leaving them exposed.
        self.cipher.set_conversion_pending(&backup_dir, true)?;
        for file in collect_encryptable_files(&backup_dir)? {
            if is_temporary_file(&file) {
                fs::remove_file(&file)?;
                continue;
            }
            let raw = fs::read(&file)?;
            let plain = match self.cipher.decrypt_bytes(&raw) {
                Ok(plain) => plain,
                // Versions up to 0.2.0 left what was in the trash behind when the encryption
                // was turned off, and nothing opens it any more. It must not stop this.
                Err(err) if file.starts_with(backup_dir.join(trash::TRASH_DIR)) => {
                    warn!("Left {} as it is: {err}", file.display());
                    continue;
                }
                Err(err) => return Err(err),
            };
            if plain != raw {
                write_as_it_was(&file, &plain)?;
            }
        }
        let meta_path = backup_dir.join(ENCRYPTION_META_FILE);
        if meta_path.exists() {
            fs::remove_file(&meta_path)?;
        }
        self.cipher.set_plaintext();

        if let Some(parent) = self.index_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let disk_conn = Connection::open(&self.index_path)?;
        init_schema(&disk_conn)?;
        *self.conn() = disk_conn;
        self.rebuild_index(&backup_dir)?;
        Ok(self.cipher.status())
    }

    /// Read or write a JSON/sidecar file inside the backup folder through the active vault cipher
    /// (used e.g. for `history_gaps.json`).
    pub fn read_sidecar_file(&self, filename: &str) -> Option<Vec<u8>> {
        if self.is_locked() {
            return None;
        }
        let path = self.backup_dir().join(sanitize_path_segment(filename));
        path.is_file()
            .then(|| self.cipher.read_file(&path).ok())
            .flatten()
    }

    pub fn write_sidecar_file(&self, filename: &str, bytes: &[u8]) -> Result<()> {
        self.ensure_unlocked()?;
        let path = self.backup_dir().join(sanitize_path_segment(filename));
        self.cipher.write_file(&path, bytes)
    }

    /// Save or update a sender's avatar image (`<backup_dir>/avatars/<sender_id>.<ext>`).
    pub fn save_avatar(&self, sender_id: &str, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() || self.is_locked() {
            return Ok(());
        }
        let safe_id = sanitize_path_segment(sender_id);
        let avatars_dir = self.backup_dir().join("avatars");
        fs::create_dir_all(&avatars_dir)?;
        let path = avatars_dir.join(format!("{safe_id}.img"));
        if path.is_file()
            && self
                .cipher
                .read_file(&path)
                .is_ok_and(|existing| existing == bytes)
        {
            return Ok(());
        }
        self.cipher.write_file(&path, bytes)
    }

    /// Read a sender's avatar `(mime, bytes)` if saved.
    pub fn read_avatar(&self, sender_id: &str) -> Result<Option<(String, Vec<u8>)>> {
        self.ensure_unlocked()?;
        let safe_id = sanitize_path_segment(sender_id);
        let path = self
            .backup_dir()
            .join("avatars")
            .join(format!("{safe_id}.img"));
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = self.cipher.read_file(&path)?;
        let mime = sniff_mime_from_bytes(&bytes)
            .unwrap_or("image/jpeg")
            .to_string();
        Ok(Some((mime, bytes)))
    }

    /// List all sender IDs that currently have a saved avatar on disk.
    pub fn list_avatar_ids(&self) -> Vec<String> {
        let dir = self.backup_dir().join("avatars");
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".img").map(str::to_string)
            })
            .collect();
        ids.sort();
        ids
    }

    /// The stored chat that is bound to this permanent LINE room ID, if any.
    pub fn chat_id_for_room_mid(&self, room_mid: &str) -> Result<Option<String>> {
        self.ensure_unlocked()?;
        let wanted = room_mid.trim();
        if wanted.is_empty() {
            return Ok(None);
        }
        for dir in chat_dirs(&self.backup_dir())? {
            if let Some(info) = read_chat_info(&dir, &self.cipher)?
                && info.line_room_mid.as_deref().map(str::trim) == Some(wanted)
            {
                return Ok(Some(info.chat_id));
            }
        }
        Ok(None)
    }

    /// Decide which stored chat a room seen in LINE is.
    ///
    /// The permanent room ID decides whenever both sides have one. The title is only used to
    /// adopt a chat that has no room ID yet (a TXT import, or an older backup), never to merge
    /// into a chat that is known to be a different room. Two rooms can share one title.
    pub fn identify_chat(&self, room_mid: Option<&str>, title: &str) -> Result<ChatIdentity> {
        self.ensure_unlocked()?;
        let wanted_mid = room_mid.map(str::trim).filter(|s| !s.is_empty());
        let wanted_title = title.trim();
        // Chats carrying this title now, and chats that carried it before a rename.
        let mut by_title: Vec<ChatInfo> = Vec::new();
        let mut by_previous_title: Vec<ChatInfo> = Vec::new();

        for dir in chat_dirs(&self.backup_dir())? {
            let Some(info) = read_chat_info(&dir, &self.cipher)? else {
                continue;
            };
            if let Some(mid) = wanted_mid
                && info.line_room_mid.as_deref().map(str::trim) == Some(mid)
            {
                return Ok(ChatIdentity::Known(info.chat_id));
            }
            if info.title.trim() == wanted_title {
                by_title.push(info);
            } else if info
                .previous_titles
                .iter()
                .any(|p| p.trim() == wanted_title)
            {
                by_previous_title.push(info);
            }
        }

        let has_mid = |info: &ChatInfo| {
            info.line_room_mid
                .as_deref()
                .is_some_and(|mid| !mid.trim().is_empty())
        };
        for candidates in [by_title, by_previous_title] {
            if candidates.is_empty() {
                continue;
            }
            if wanted_mid.is_some() {
                // Every chat with a room ID was compared above and is a different room.
                let mut adoptable = candidates.into_iter().filter(|info| !has_mid(info));
                return Ok(match (adoptable.next(), adoptable.next()) {
                    (Some(only), None) => ChatIdentity::Known(only.chat_id),
                    (None, _) => ChatIdentity::SameTitleOtherRoom,
                    (Some(_), Some(_)) => ChatIdentity::Ambiguous,
                });
            }
            return Ok(match candidates.as_slice() {
                [only] => ChatIdentity::Known(only.chat_id.clone()),
                _ => ChatIdentity::Ambiguous,
            });
        }
        Ok(ChatIdentity::New)
    }

    /// Compute detailed disk space usage across canonical JSONL, chat media, shared stickers,
    /// avatars, and the SQLite index files.
    pub fn storage_breakdown(&self) -> StorageBreakdown {
        let backup_dir = self.backup_dir();
        let mut b = StorageBreakdown::default();

        for top in ["manifest.json", "history_gaps.json", ENCRYPTION_META_FILE] {
            b.jsonl_bytes += file_len(&backup_dir.join(top));
        }
        b.sticker_bytes = dir_bytes(&backup_dir.join("stickers"));
        b.avatar_bytes = dir_bytes(&backup_dir.join("avatars"));

        if let Ok(dirs) = chat_dirs(&backup_dir) {
            for cdir in dirs {
                b.jsonl_bytes += file_len(&cdir.join("chat.json"));
                b.jsonl_bytes += file_len(&cdir.join("messages.jsonl"));
                b.jsonl_bytes += file_len(&cdir.join(READINGS_FILE));
                b.jsonl_bytes += file_len(&cdir.join(keepsakes::KEEPSAKES_FILE));
                b.media_bytes += dir_bytes(&cdir.join("media"));
                b.media_bytes += dir_bytes(&cdir.join(SCREENS_DIR));
            }
        }

        if !self.cipher.is_encrypted() {
            for suffix in ["", "-wal", "-shm"] {
                let mut p = self.index_path.as_os_str().to_os_string();
                p.push(suffix);
                b.index_db_bytes += file_len(&PathBuf::from(p));
            }
        }

        b.backup_bytes = b.jsonl_bytes + b.media_bytes + b.sticker_bytes + b.avatar_bytes;
        b.total_bytes = b.backup_bytes + b.index_db_bytes;
        b
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the right to change canonical files: first among the threads of this process, then
    /// among all processes using the same backup folder (the desktop app, a server and an MCP
    /// process may share one), so that two of them never rewrite the same file at once.
    fn write_guard(&self) -> WriteGuard<'_> {
        let thread_lock = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let lock_path = self.backup_dir().join(WRITE_LOCK_FILE);
        let folder_lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .and_then(|file| file.lock().map(|()| file));
        if let Err(err) = &folder_lock {
            warn!(
                "Could not lock {} against other processes: {err}",
                lock_path.display()
            );
        }
        WriteGuard {
            _folder_lock: folder_lock.ok(),
            _thread_lock: thread_lock,
        }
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
        } else if get_meta(&conn, META_NORMALIZE_VER)?.as_deref() != Some(CURRENT_NORMALIZE_VER) {
            Some("canonical chronological & MIME normalization version upgraded")
        } else if indexed != on_disk {
            Some("the number of chats on disk changed")
        } else {
            None
        })
    }

    /// Switch the canonical backup folder at runtime, initializing it if necessary and rebuilding
    /// the search index from it (or entering Locked mode if the new folder is encrypted).
    pub fn relocate_backup_dir(&self, new_dir: PathBuf) -> Result<(usize, usize)> {
        let _write = self.write_guard();
        let next_cipher = VaultCipher::open(&new_dir)?;
        if !next_cipher.is_encrypted() {
            init_backup_dir(&new_dir, self.edition, &next_cipher)
                .with_context(|| format!("無法使用備份資料夾 {}", new_dir.display()))?;
        }
        let counts = if next_cipher.is_encrypted() {
            let mem_conn = Connection::open_in_memory()?;
            init_schema(&mem_conn)?;
            *self.conn() = mem_conn;
            remove_sqlite_files_on_disk(&self.index_path);
            (0, 0)
        } else {
            let disk_conn = Connection::open(&self.index_path)?;
            init_schema(&disk_conn)?;
            *self.conn() = disk_conn;
            self.rebuild_index_with_cipher(&new_dir, &next_cipher)?
        };
        *self
            .backup_dir
            .write()
            .unwrap_or_else(PoisonError::into_inner) = new_dir;
        // Swap cipher state to match `new_dir`:
        match next_cipher.status() {
            EncryptionStatus {
                encrypted: false, ..
            } => self.cipher.set_plaintext(),
            EncryptionStatus {
                encrypted: true, ..
            } => {
                // Re-open locked header into `self.cipher`:
                let raw = fs::read(self.backup_dir().join(ENCRYPTION_META_FILE))?;
                let meta = serde_json::from_slice(&raw)?;
                self.cipher.set_locked_meta(meta);
            }
        }
        Ok(counts)
    }

    /// Read all canonical `messages.jsonl` records for `chat_id` from disk.
    pub fn read_messages_jsonl_on_disk(&self, chat_id: &str) -> Result<Vec<MessageRecord>> {
        self.ensure_unlocked()?;
        Ok(MessageLog::load(&self.chat_dir(chat_id), &self.cipher)?.records)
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
        self.ingest_locked(incoming_chat, incoming_messages, dedup_fn)
    }

    /// The same for a caller that holds the write lock.
    pub(crate) fn ingest_locked(
        &self,
        incoming_chat: ChatInfo,
        incoming_messages: Vec<MessageRecord>,
        dedup_fn: impl FnOnce(&[MessageRecord], Vec<MessageRecord>) -> DedupOutcome,
    ) -> Result<IngestOutcome> {
        self.ensure_unlocked()?;
        let chat_id = incoming_chat.chat_id.clone();
        let chat_dir = self.chat_dir(&chat_id);
        fs::create_dir_all(chat_dir.join("media"))?;

        let chat = match read_chat_info(&chat_dir, &self.cipher)? {
            Some(existing) => merge_chat_info(existing, incoming_chat),
            None => incoming_chat,
        };
        let mut log = MessageLog::load(&chat_dir, &self.cipher)?;
        let parsed_count = incoming_messages.len();
        let read_at = Local::now().fixed_offset();
        let minute = |m: &MessageRecord| m.timestamp.timestamp().div_euclid(60);
        let incoming_range = incoming_messages
            .iter()
            .map(minute)
            .min()
            .unwrap_or(i64::MAX)
            ..=incoming_messages
                .iter()
                .map(minute)
                .max()
                .unwrap_or(i64::MIN);
        let mut outcome = dedup_fn(&log.records, incoming_messages);
        trash::drop_purged(
            &chat_dir,
            &self.cipher,
            &mut outcome,
            &log.records,
            &chat.members,
        )?;
        let unsent_seqs = outcome.newly_unsent_seqs;
        let appended = outcome.to_append;

        for m in &mut log.records {
            m.unsent |= unsent_seqs.contains(&m.seq);
        }

        // What this source says of messages that are here already.
        let people = outcome.people;
        let mut enriched: Vec<usize> = Vec::new();
        let mut matched_ids = Vec::with_capacity(outcome.matched.len());
        let mut differing_count = 0usize;
        let mut in_source: HashSet<usize> = HashSet::with_capacity(outcome.matched.len());
        for (from_idx, (mut msg, idx)) in outcome.matched_from.iter().copied().zip(outcome.matched)
        {
            let record = &mut log.records[idx];
            in_source.insert(idx);
            matched_ids.push((from_idx, record.id.clone()));
            if msg.readings.is_empty() {
                msg.readings = msg.all_readings();
                msg.readings[0].read_at = Some(read_at);
            }
            if record.add_readings_of(&msg, |a, b| people.is_same(a, b)) {
                enriched.push(idx);
            }
            differing_count += usize::from(record.readings_differ());
        }
        let not_in_source_count = if in_source.is_empty() {
            0
        } else {
            log.records
                .iter()
                .enumerate()
                .filter(|(idx, m)| {
                    m.deleted_at.is_none()
                        && m.msg_type != MessageType::System
                        && incoming_range.contains(&(minute(m) + outcome.clock_off_minutes))
                        && !in_source.contains(idx)
                })
                .count()
        };
        let enriched_ids: HashSet<String> = enriched
            .iter()
            .map(|&idx| log.records[idx].id.clone())
            .collect();

        let mut existing_auth_ids: HashSet<String> = log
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
        let mut renumbered = backfilled_count > 0;
        let mut backfilled_positions = Vec::new();
        if renumbered {
            backfilled_positions = insert_backfill(&mut log.records, filtered_backfill);
            let mut backfill_ids = HashSet::with_capacity(log.records.len());
            for m in &mut log.records {
                if !backfill_ids.insert(m.id.clone()) {
                    m.id = format!("{}_s{}", m.id, m.seq);
                    backfill_ids.insert(m.id.clone());
                }
            }
        }
        let mut seen_ids: HashSet<String> = log.records.iter().map(|m| m.id.clone()).collect();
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

        // Enforce oldest -> newest chronological invariant even if an appended message has a
        // slightly earlier timestamp than the current tail:
        let tail_inverted = log
            .records
            .last()
            .zip(appended.first())
            .is_some_and(|(last, first_new)| is_before(first_new, last))
            || appended.windows(2).any(|w| is_before(&w[1], &w[0]))
            // Another source may have told a better time.
            || (!enriched.is_empty()
                && log.records.windows(2).any(|w| is_before(&w[1], &w[0])));

        let mut stored_mapping: Vec<(usize, MessageRecord)> = Vec::new();
        if tail_inverted {
            renumbered = true;
            let mut id_to_from: std::collections::HashMap<String, usize> = backfilled_positions
                .iter()
                .map(|&(from_idx, ridx)| (log.records[ridx].id.clone(), from_idx))
                .collect();
            for (&from_idx, rec) in kept_from.iter().zip(&appended) {
                id_to_from.insert(rec.id.clone(), from_idx);
            }
            log.records.extend_from_slice(&appended);
            sort_by_time(&mut log.records);
            for (idx, m) in log.records.iter_mut().enumerate() {
                m.seq = idx as u64 + 1;
            }
            for rec in &log.records {
                if let Some(&from_idx) = id_to_from.get(&rec.id) {
                    stored_mapping.push((from_idx, rec.clone()));
                }
            }
        } else {
            stored_mapping.extend(
                backfilled_positions
                    .into_iter()
                    .map(|(from_idx, record_idx)| (from_idx, log.records[record_idx].clone())),
            );
            stored_mapping.extend(kept_from.into_iter().zip(appended.clone()));
        }

        let manifest_path = self.backup_dir().join("manifest.json");
        let cipher = self.cipher.clone();
        self.commit_canonical(
            || {
                write_chat_info(&chat_dir, &chat, &cipher)?;
                if tail_inverted {
                    log.rewrite(&cipher)?;
                } else if renumbered || !unsent_seqs.is_empty() || !enriched_ids.is_empty() {
                    log.records.extend_from_slice(&appended);
                    log.rewrite(&cipher)?;
                } else {
                    log.append(&appended, &cipher)?;
                }
                touch_manifest(&manifest_path, self.edition, &cipher)
            },
            |tx| {
                upsert_chat_row(tx, &chat)?;
                if renumbered {
                    clear_chat_messages(tx, &chat_id)?;
                    for msg in &MessageLog::load(&chat_dir, &cipher)?.records {
                        insert_message_row(tx, msg)?;
                    }
                } else {
                    for seq in &unsent_seqs {
                        tx.execute(
                            "UPDATE messages SET unsent = 1 WHERE chat_id = ?1 AND seq = ?2",
                            params![&chat_id, *seq as i64],
                        )?;
                    }
                    if !enriched_ids.is_empty() {
                        for msg in &MessageLog::load(&chat_dir, &cipher)?.records {
                            if enriched_ids.contains(&msg.id) {
                                delete_message_row(tx, &chat_id, &msg.id)?;
                                insert_message_row(tx, msg)?;
                            }
                        }
                    }
                    for msg in &appended {
                        insert_message_row(tx, msg)?;
                    }
                }
                refresh_chat_aggregates(tx, &chat_id)
            },
        )?;

        Ok(IngestOutcome {
            result: ImportResult {
                chat_id,
                chat_title: chat.title,
                parsed_count,
                appended_count: stored_mapping.len(),
                backfilled_count,
                duplicate_count: outcome.duplicate_count + extra_dups,
                unsent_count: unsent_seqs.len(),
                differing_count,
                not_in_source_count,
                left_out_count: outcome.left_out,
                clock_off_minutes: outcome.clock_off_minutes,
                coverage: None,
            },
            appended: stored_mapping,
            matched_ids,
        })
    }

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
    pub fn rebuild_index_from_disk(&self) -> Result<(usize, usize)> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        self.rebuild_index(&self.backup_dir())
    }

    /// Flag an existing message (by authoritative `id`, e.g. `line_<messageId>` from a Bot
    /// `unsend` webhook) as `unsent = true`, preserving its original text and media intact.
    pub fn mark_message_unsent_by_id(&self, chat_id: &str, message_id: &str) -> Result<bool> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        if !chat_dir.exists() {
            return Ok(false);
        }
        let mut log = MessageLog::load(&chat_dir, &self.cipher)?;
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
        let cipher = self.cipher.clone();
        self.commit_canonical(
            || {
                log.rewrite(&cipher)?;
                touch_manifest(&manifest_path, self.edition, &cipher)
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
        self.rebuild_index_with_cipher(backup_dir, &self.cipher)
    }

    fn rebuild_index_with_cipher(
        &self,
        backup_dir: &Path,
        cipher: &VaultCipher,
    ) -> Result<(usize, usize)> {
        let dirs = chat_dirs(backup_dir)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        clear_all(&tx)?;
        let mut msg_cnt = 0usize;
        for dir in &dirs {
            msg_cnt += index_chat_dir(&tx, backup_dir, dir, cipher)?;
        }
        set_meta(&tx, META_BACKUP_DIR, &backup_dir.to_string_lossy())?;
        set_meta(&tx, META_NORMALIZE_VER, CURRENT_NORMALIZE_VER)?;
        set_meta(&tx, META_DIRTY, "0")?;
        tx.commit()?;
        info!(
            "Rebuilt SQLite index: {} chats, {msg_cnt} messages",
            dirs.len()
        );
        Ok((dirs.len(), msg_cnt))
    }
}

/// Put one chat folder into the index, replacing nothing: the caller clears its rows first if
/// the chat may already be there. Returns the number of messages read.
fn index_chat_dir(
    tx: &Connection,
    backup_dir: &Path,
    dir: &Path,
    cipher: &VaultCipher,
) -> Result<usize> {
    let mut log = MessageLog::load(dir, cipher)?;
    if repair_legacy_chat_records(backup_dir, dir, &mut log.records, cipher) {
        let _ = log.rewrite(cipher);
    }
    let chat = match read_chat_info(dir, cipher)? {
        Some(chat) => chat,
        None => {
            let recovered = recover_chat_info(dir, &log.records);
            if !log.records.is_empty() {
                let _ = write_chat_info(dir, &recovered, cipher);
            }
            recovered
        }
    };
    upsert_chat_row(tx, &chat)?;
    let mut seen_ids = HashSet::with_capacity(log.records.len());
    for msg in &log.records {
        if !seen_ids.insert(msg.id.clone()) {
            let mut disambiguated = msg.clone();
            disambiguated.id = format!("{}_s{}", msg.id, msg.seq);
            seen_ids.insert(disambiguated.id.clone());
            insert_message_row(tx, &disambiguated)?;
            continue;
        }
        insert_message_row(tx, msg)?;
    }
    refresh_chat_aggregates(tx, &chat.chat_id)?;
    index_coverage(tx, &chat.chat_id, dir, &log.records, cipher)?;
    Ok(log
        .records
        .iter()
        .filter(|m| m.deleted_at.is_none())
        .count())
}

impl VaultCipher {
    fn set_locked_meta(&self, meta: crypto::EncryptionMeta) {
        let tmp = VaultCipher::from_locked_meta(meta);
        self.clone_state_from(&tmp);
    }
}

/// Repair legacy `application/octet-stream` image attachments, restore text messages that were
/// misclassified as `File` when a shifted `line_img` was attached, and sort inverted `column-reverse`
/// captures into true oldest -> newest chronological order.
fn repair_legacy_chat_records(
    backup_dir: &Path,
    chat_dir: &Path,
    records: &mut Vec<MessageRecord>,
    cipher: &VaultCipher,
) -> bool {
    let mut changed = false;

    for rec in records.iter_mut() {
        let restore_hijacked_text = if let Some(ref att) = rec.media {
            rec.msg_type == MessageType::File
                && att.path.contains("line_img")
                && rec
                    .text
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty() && !t.contains('.'))
        } else {
            false
        };
        if restore_hijacked_text {
            rec.msg_type = MessageType::Text;
            rec.media = None;
            changed = true;
            continue;
        }

        if let Some(ref mut att) = rec.media
            && att
                .mime
                .as_deref()
                .is_none_or(|m| m.is_empty() || m == "application/octet-stream")
        {
            let full = if att.path.starts_with("stickers/") {
                backup_dir.join(&att.path)
            } else {
                chat_dir.join(&att.path)
            };
            if let Ok(bytes) = cipher.read_file(&full)
                && let Some(sniffed) = sniff_mime_from_bytes(&bytes)
            {
                att.mime = Some(sniffed.to_string());
                changed = true;
            }
        }
    }

    let has_inversion = records.windows(2).any(|w| is_before(&w[1], &w[0]));
    // Only the Chrome extension ever stored a chat upside down or a part of it twice. What other
    // sources read twice in one minute was said twice.
    let is_of_the_extension = records
        .iter()
        .all(|m| m.source == MessageSource::ChromeExt && m.readings.is_empty());
    if has_inversion && !is_of_the_extension {
        sort_by_time(records);
        for (idx, m) in records.iter_mut().enumerate() {
            m.seq = idx as u64 + 1;
        }
        return true;
    }
    if has_inversion {
        // Reverse any contiguous descending run first so messages within the same minute inside a
        // reversed `column-reverse` capture also regain their original top-to-bottom order.
        let mut i = 0;
        while i + 1 < records.len() {
            if records[i].timestamp > records[i + 1].timestamp {
                let start = i;
                while i + 1 < records.len() && records[i].timestamp >= records[i + 1].timestamp {
                    i += 1;
                }
                records[start..=i].reverse();
            } else {
                i += 1;
            }
        }
        sort_by_time(records);

        // Collapse exact duplicate Text records or same-SHA256 media records created when a
        // reversed capture overlapped an earlier capture of the same minute:
        let mut deduped: Vec<MessageRecord> = Vec::with_capacity(records.len());
        for rec in records.drain(..) {
            let rec_min = rec.timestamp.timestamp().div_euclid(60);
            let dup_pos = deduped.iter().rev().take(15).position(|prev| {
                prev.timestamp.timestamp().div_euclid(60) == rec_min
                    && prev.sender.display_name.trim() == rec.sender.display_name.trim()
                    && prev.msg_type == rec.msg_type
                    && prev.text == rec.text
                    && (rec.msg_type == MessageType::Text
                        || (prev.media.is_some()
                            && rec.media.is_some()
                            && prev.media.as_ref().and_then(|a| a.sha256.as_ref())
                                == rec.media.as_ref().and_then(|a| a.sha256.as_ref())))
            });
            if let Some(rev_offset) = dup_pos {
                let idx = deduped.len() - 1 - rev_offset;
                if deduped[idx].media.is_none() && rec.media.is_some() {
                    deduped[idx].media = rec.media;
                }
                deduped[idx].unsent |= rec.unsent;
                if deduped[idx].id.starts_with("msg_") && !rec.id.starts_with("msg_") {
                    deduped[idx].id = rec.id;
                }
                continue;
            }
            deduped.push(rec);
        }

        let mut seen_ids = HashSet::with_capacity(deduped.len());
        for (idx, m) in deduped.iter_mut().enumerate() {
            m.seq = idx as u64 + 1;
            if !seen_ids.insert(m.id.clone()) {
                m.id = format!("{}_s{}", m.id, m.seq);
                seen_ids.insert(m.id.clone());
            }
        }
        *records = deduped;
        changed = true;
    }

    changed
}

/// Replace the content of a file, for the same readers.
fn write_as_it_was(path: &Path, bytes: &[u8]) -> Result<()> {
    let permissions = fs::metadata(path)?.permissions();
    atomic_write(path, bytes)?;
    fs::set_permissions(path, permissions)?;
    Ok(())
}

/// What earlier versions wrote through no cipher or left out when they encrypted the rest.
fn files_left_readable(backup_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let settings = backup_dir.join(archive::STATE_FILE);
    if settings.is_file() {
        out.push(settings);
    }
    walk_files(&backup_dir.join(trash::TRASH_DIR), &mut out)?;
    Ok(out)
}

fn collect_encryptable_files(backup_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = files_left_readable(backup_dir)?;
    for top in ["manifest.json", "history_gaps.json"] {
        let p = backup_dir.join(top);
        if p.is_file() {
            out.push(p);
        }
    }
    walk_files(&backup_dir.join("stickers"), &mut out)?;
    walk_files(&backup_dir.join("avatars"), &mut out)?;
    walk_files(&backup_dir.join("chats"), &mut out)?;
    walk_files(&backup_dir.join(trash::LINE_SAVED_DIR), &mut out)?;
    Ok(out)
}

fn is_temporary_file(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "tmp")
}

/// All regular files below `dir`, including kept copies of damaged files (`.damaged-*`) and
/// leftover temporary files: they hold chat content too and must not stay behind in plaintext.
fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // `file_type` does not follow symlinks: a link could point outside the backup folder,
        // and rewriting its target would change a file that is not part of the backup.
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            walk_files(&path, out)?;
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn remove_sqlite_files_on_disk(index_path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = index_path.as_os_str().to_os_string();
        p.push(suffix);
        let _ = fs::remove_file(PathBuf::from(p));
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            sum += dir_bytes(&p);
        } else if p.is_file() {
            sum += file_len(&p);
        }
    }
    sum
}

fn is_dirty(conn: &Connection) -> Result<bool> {
    Ok(get_meta(conn, META_DIRTY)?.as_deref() == Some("1"))
}

fn init_backup_dir(backup_dir: &Path, edition: Edition, cipher: &VaultCipher) -> Result<()> {
    fs::create_dir_all(backup_dir.join("chats"))
        .with_context(|| format!("Failed to create backup dir {}", backup_dir.display()))?;
    let manifest_path = backup_dir.join("manifest.json");
    if !manifest_path.exists() {
        touch_manifest(&manifest_path, edition, cipher)?;
    }
    Ok(())
}

/// Record the time of the latest change, keeping the other manifest fields.
fn touch_manifest(path: &Path, edition: Edition, cipher: &VaultCipher) -> Result<()> {
    let (account_name, more) = cipher
        .read_file(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<BackupManifest>(&raw).ok())
        .map(|m| (m.account_name, m.more))
        .unwrap_or_default();
    let manifest = BackupManifest {
        more,
        format_version: FORMAT_VERSION,
        edition,
        account_name,
        exported_at: Local::now().fixed_offset(),
    };
    cipher.write_file(path, serde_json::to_string_pretty(&manifest)?.as_bytes())
}

/// All chat folders, i.e. subfolders of `chats/` containing `chat.json` or `messages.jsonl`.
fn chat_dirs(backup_dir: &Path) -> Result<Vec<PathBuf>> {
    let chats = backup_dir.join("chats");
    if !chats.is_dir() {
        return Ok(Vec::new());
    }
    let mut dirs = Vec::new();
    for entry in fs::read_dir(chats)? {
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
        more: Default::default(),
        chat_id: messages
            .first()
            .map_or_else(|| dir_name.clone(), |m| m.chat_id.clone()),
        title: dir_name,
        is_group: members.len() > 2,
        members: members.into_values().cloned().collect(),
        line_room_mid: None,
        previous_titles: Vec::new(),
    }
}

fn merge_chat_info(existing: ChatInfo, incoming: ChatInfo) -> ChatInfo {
    // Merge members by permanent `id` (`u...` when known) so a contact changing their LINE display
    // name updates cleanly instead of appearing as two separate members.
    let mut members: BTreeMap<String, Sender> = existing
        .members
        .into_iter()
        .map(|m| (m.id.clone(), m))
        .collect();
    for m in incoming.members {
        members
            .entry(m.id.clone())
            .and_modify(|prev| {
                if !m.display_name.trim().is_empty() && m.display_name.trim() != "本人" {
                    prev.display_name = m.display_name.clone();
                }
            })
            .or_insert(m);
    }

    let mut more = existing.more;
    more.extend(incoming.more);
    let mut previous_titles = existing.previous_titles;
    for p in incoming.previous_titles {
        if !previous_titles.iter().any(|t| t == &p) && p.trim() != incoming.title.trim() {
            previous_titles.push(p);
        }
    }
    if existing.title.trim() != incoming.title.trim() && !existing.title.trim().is_empty() {
        let old = existing.title.trim().to_string();
        if !previous_titles.iter().any(|t| t.trim() == old) {
            previous_titles.push(old);
        }
    }

    ChatInfo {
        more,
        chat_id: existing.chat_id,
        title: incoming.title,
        is_group: existing.is_group || incoming.is_group || members.len() > 2,
        members: members.into_values().collect(),
        line_room_mid: incoming.line_room_mid.or(existing.line_room_mid),
        previous_titles,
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

/// Whether a message was sent before another, as far as their times can tell: beside a time to
/// the minute, the seconds of the other say nothing.
fn is_before(a: &MessageRecord, b: &MessageRecord) -> bool {
    if a.timestamp_precision == TimestampPrecision::Minute
        || b.timestamp_precision == TimestampPrecision::Minute
    {
        a.timestamp.timestamp().div_euclid(60) < b.timestamp.timestamp().div_euclid(60)
    } else {
        a.timestamp < b.timestamp
    }
}

/// Put messages in the order of their times, keeping the order of those that cannot be told
/// apart.
fn sort_by_time(records: &mut [MessageRecord]) {
    let to_the_minute = records
        .iter()
        .any(|m| m.timestamp_precision == TimestampPrecision::Minute);
    if to_the_minute {
        records.sort_by_key(|m| m.timestamp.timestamp().div_euclid(60));
    } else {
        records.sort_by_key(|m| m.timestamp);
    }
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
mod keeping_tests;
#[cfg(test)]
mod keepsakes_tests;
#[cfg(test)]
mod readings_tests;
#[cfg(test)]
mod tests;
