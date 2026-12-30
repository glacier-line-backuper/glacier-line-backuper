//! Canonical on-disk files: crash-safe writes, tolerant JSONL reads and safe path segments.

use crate::crypto::VaultCipher;
use anyhow::{Context, Result};
use chrono::Local;
use glb_model::{ChatInfo, MessageRecord, MessageSource, MessageType};
use serde::{Serialize, de::DeserializeOwned};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::warn;

/// Longest attachment file name we create, in bytes (most file systems allow 255).
const MAX_FILENAME_BYTES: usize = 180;

/// Replace `path` atomically: readers and crashes see either the old or the new content.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_with(path, |w| Ok(w.write_all(bytes)?))
}

fn atomic_write_with(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // The temporary file gets a name no other writer uses (another process may be writing the
    // same file) and is created exclusively, so a file or symlink planted there is never opened.
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique = format!(
        ".{}-{}-{:x}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos())
    );
    let tmp = with_suffix(path, &unique);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("Failed to create {}", tmp.display()))?;
    let written = (|| {
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        let file = writer.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path).with_context(|| format!("Failed to replace {}", path.display()))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    PathBuf::from(name)
}

/// Keep a copy of a damaged file before it gets replaced, so nothing is lost silently.
fn preserve_damaged_copy(path: &Path) -> Result<()> {
    let suffix = format!(".damaged-{}", Local::now().format("%Y%m%d%H%M%S%3f"));
    let copy = with_suffix(path, &suffix);
    fs::copy(path, &copy)?;
    warn!(
        "Kept a copy of damaged {} at {}",
        path.display(),
        copy.display()
    );
    Ok(())
}

/// Read one of the notes beside the messages of a chat. The outer error is a file that is there
/// and cannot be reached, the inner one a damaged file, with what can be read of it.
pub(crate) fn read_note<T: DeserializeOwned + Default>(
    path: &Path,
    cipher: &VaultCipher,
) -> Result<std::result::Result<T, String>> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Ok(T::default())),
        Err(err) => return Err(err).with_context(|| format!("無法讀取 {}", path.display())),
    };
    let bytes = match cipher.decrypt_bytes(&raw) {
        Ok(bytes) => bytes,
        Err(err) if cipher.is_locked() => return Err(err),
        Err(err) => {
            warn!("Ignoring damaged {}: {err}", path.display());
            return Ok(Err(String::new()));
        }
    };
    Ok(serde_json::from_slice(&bytes).map_err(|err| {
        warn!("Ignoring damaged {}: {err}", path.display());
        String::from_utf8_lossy(&bytes).into_owned()
    }))
}

/// Write such a note. A damaged one is kept beside it.
pub(crate) fn write_note<T: Serialize + DeserializeOwned + Default>(
    path: &Path,
    note: &T,
    cipher: &VaultCipher,
) -> Result<()> {
    if read_note::<T>(path, cipher)?.is_err() {
        preserve_damaged_copy(path)?;
    }
    cipher.write_file(path, serde_json::to_string_pretty(note)?.as_bytes())
}

/// Read `chat.json` (decrypting transparently when vault encryption is enabled).
pub(crate) fn read_chat_info(chat_dir: &Path, cipher: &VaultCipher) -> Result<Option<ChatInfo>> {
    let path = chat_dir.join("chat.json");
    if !path.exists() {
        return Ok(None);
    }
    let bytes = cipher.read_file(&path)?;
    match serde_json::from_slice(&bytes) {
        Ok(chat) => Ok(Some(chat)),
        Err(err) => {
            warn!("Ignoring damaged {}: {err}", path.display());
            Ok(None)
        }
    }
}

pub(crate) fn write_chat_info(
    chat_dir: &Path,
    chat: &ChatInfo,
    cipher: &VaultCipher,
) -> Result<()> {
    let path = chat_dir.join("chat.json");
    if path.exists() && read_chat_info(chat_dir, cipher)?.is_none() {
        preserve_damaged_copy(&path)?;
    }
    cipher.write_file(&path, serde_json::to_string_pretty(chat)?.as_bytes())
}

/// The canonical `messages.jsonl` of one chat, loaded into memory.
#[derive(Default)]
pub(crate) struct MessageLog {
    path: PathBuf,
    pub(crate) records: Vec<MessageRecord>,
    /// 1-based numbers of lines that are not valid records.
    pub(crate) malformed_lines: Vec<usize>,
    ends_with_newline: bool,
}

/// Exports leave the place of the name empty for a notice, and until 0.2.0 such a line was stored
/// as something nobody had said.
fn put_notice_right(record: &mut MessageRecord) {
    let told = |r: &glb_model::Reading| !r.untold.contains(&glb_model::Untold::Sender);
    if record.source == MessageSource::TxtImport
        && record.msg_type == MessageType::Text
        && record.sender.display_name.trim().is_empty()
        && record.readings.iter().all(told)
    {
        record.msg_type = MessageType::System;
        record.sender = glb_model::Sender {
            id: "system".into(),
            display_name: "System".into(),
        };
    }
}

impl MessageLog {
    /// Malformed lines (disk errors, a write interrupted by power loss) are skipped and recorded
    /// instead of making the whole chat unreadable.
    pub(crate) fn load(chat_dir: &Path, cipher: &VaultCipher) -> Result<Self> {
        let path = chat_dir.join("messages.jsonl");
        let mut log = Self {
            path,
            ends_with_newline: true,
            ..Self::default()
        };
        if !log.path.exists() {
            return Ok(log);
        }
        let plain = cipher.read_file(&log.path)?;
        let mut reader = BufReader::new(Cursor::new(plain));
        let mut seen_ids = std::collections::HashSet::new();
        let mut line = Vec::new();
        for number in 1usize.. {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            log.ends_with_newline = line.ends_with(b"\n");
            let trimmed = line.trim_ascii();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_slice::<MessageRecord>(trimmed) {
                Ok(mut record) => {
                    put_notice_right(&mut record);
                    // Normalize pre-existing duplicate IDs from older backups deterministically so
                    // canonical records, SQLite UNIQUE(chat_id, id), and media attachment by ID
                    // always agree 1-to-1 on every message.
                    if !seen_ids.insert(record.id.clone()) {
                        let base = record.id.clone();
                        let mut candidate = format!("{base}_s{}", record.seq);
                        let mut salt = 2u32;
                        while !seen_ids.insert(candidate.clone()) {
                            candidate = format!("{base}_s{}_{salt}", record.seq);
                            salt += 1;
                        }
                        record.id = candidate;
                    }
                    log.records.push(record);
                }
                Err(_) => log.malformed_lines.push(number),
            }
        }
        if !log.malformed_lines.is_empty() {
            warn!(
                "Skipped {} malformed line(s) in {}",
                log.malformed_lines.len(),
                log.path.display()
            );
        }
        Ok(log)
    }

    /// The records that are not in the trash: what a reader or an export may show.
    pub(crate) fn into_visible(self) -> Vec<MessageRecord> {
        self.records
            .into_iter()
            .filter(|m| m.deleted_at.is_none())
            .collect()
    }

    /// Append `new` records on disk and in memory.
    pub(crate) fn append(&mut self, new: &[MessageRecord], cipher: &VaultCipher) -> Result<()> {
        if new.is_empty() {
            return Ok(());
        }
        if cipher.is_encrypted() {
            self.records.extend_from_slice(new);
            return self.rewrite(cipher);
        }
        let mut buf = Vec::new();
        if !self.ends_with_newline {
            // Never glue a record onto an interrupted line.
            buf.push(b'\n');
        }
        write_records(&mut buf, new)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(&buf)?;
        file.sync_data()?;
        self.ends_with_newline = true;
        self.records.extend_from_slice(new);
        Ok(())
    }

    /// Atomically replace the file with the in-memory records.
    pub(crate) fn rewrite(&mut self, cipher: &VaultCipher) -> Result<()> {
        if !self.malformed_lines.is_empty() {
            preserve_damaged_copy(&self.path)?;
        }
        if cipher.is_encrypted() {
            let mut buf = Vec::new();
            write_records(&mut buf, &self.records)?;
            cipher.write_file(&self.path, &buf)?;
        } else {
            atomic_write_with(&self.path, |w| write_records(w, &self.records))?;
        }
        self.malformed_lines.clear();
        self.ends_with_newline = true;
        Ok(())
    }
}

fn write_records(w: &mut impl Write, records: &[MessageRecord]) -> Result<()> {
    for record in records {
        serde_json::to_writer(&mut *w, record)?;
        w.write_all(b"\n")?;
    }
    Ok(())
}

/// Turn arbitrary text into a single, portable path segment.
pub fn sanitize_path_segment(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    match cleaned.trim() {
        "" => "chat".to_string(),
        "." | ".." => "_".to_string(),
        trimmed => trimmed.to_string(),
    }
}

/// Like [`sanitize_path_segment`], additionally limiting the length while keeping the extension.
pub fn sanitize_filename(name: &str) -> String {
    let safe = sanitize_path_segment(name);
    if safe.len() <= MAX_FILENAME_BYTES {
        return safe;
    }
    let (stem, ext) = match safe.rsplit_once('.') {
        Some((stem, ext)) if ext.len() <= 12 => (stem, format!(".{ext}")),
        _ => (safe.as_str(), String::new()),
    };
    let mut end = (MAX_FILENAME_BYTES - ext.len()).min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &stem[..end])
}
