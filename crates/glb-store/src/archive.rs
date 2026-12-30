//! Cold storage: each finished month of the backup packed into one file in a folder of the
//! user's choice (a cloud drive's folder, a NAS), to be kept elsewhere for the long term.
//!
//! The month stays in the backup after it was archived. Removing it from this computer is a
//! separate step that first reads the whole archive back and checks that every message and
//! file of the month is in it. Importing an archive brings a removed month back.
//!
//! An archive is a ZIP file:
//!
//! ```text
//! archive.json                      what the archive holds
//! chats/<folder>/chat.json
//! chats/<folder>/messages.jsonl     the messages of that month only
//! chats/<folder>/media/...
//! chats/<folder>/readings.json     which sources read the chat, and how far
//! chats/<folder>/screens/...       kept pictures of the screen
//! stickers/...                      shared by all chats
//! ```
//!
//! An archive of an encrypted backup is encrypted as well. It is still a ZIP file, but its
//! entries are numbered (`data/000001`, ...) and each is ciphertext; an encrypted `index` maps
//! the numbers to the names above. `glb-archive-key.json`, in the open, holds what is needed to
//! open the archive with the backup's password alone: the archive's own key, wrapped with the
//! key that the password gives.

use crate::bring_back::Returning;
use crate::canonical::{MessageLog, read_chat_info, sanitize_path_segment};
use crate::crypto::{ArchiveKeyHeader, VaultCipher, decrypt_strict, encrypt_with_key};
use crate::readings::{READINGS_FILE, read_runs, screens_of};
use crate::{BackupStore, chat_dirs, recover_chat_info};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset, Local, Months, NaiveDate};
use glb_dedup::Purged;
use glb_model::{ChatInfo, MessageRecord, Reading, ReadingRun};
use ring::aead::LessSafeKey;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use tracing::info;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

/// Kept in the backup folder: where archives go and which months have one.
pub(crate) const STATE_FILE: &str = "archives.json";
const MANIFEST: &str = "archive.json";
const FORMAT: &str = "glb-archive";
const KEY_ENTRY: &str = "glb-archive-key.json";
const INDEX_ENTRY: &str = "index";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ArchiveState {
    #[serde(default)]
    target_dir: Option<String>,
    /// Archive each month by itself once it is over.
    #[serde(default)]
    auto: bool,
    #[serde(default)]
    entries: Vec<ArchiveEntry>,
    /// Where a copy of every archive is uploaded, if anywhere.
    #[serde(default)]
    remote: Option<RemoteTarget>,
}

/// A place outside this computer that archives are uploaded to. It holds the secret needed to
/// write there, so it is kept in the backup folder (encrypted with it) and never sent to the
/// web interface: that gets a [`RemoteSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteTarget {
    /// A WebDAV folder (Nextcloud, a NAS, ...).
    Webdav {
        /// The folder's address, e.g. `https://nas.example/dav/glb`.
        url: String,
        username: String,
        password: String,
    },
    /// A bucket of S3 or of a service that speaks its protocol (MinIO, R2, B2, ...).
    S3 {
        /// e.g. `https://s3.ap-northeast-1.amazonaws.com`.
        endpoint: String,
        region: String,
        bucket: String,
        /// Put before every file name, e.g. `glb/`.
        #[serde(default)]
        prefix: String,
        access_key: String,
        secret_key: String,
    },
}

/// A [`RemoteTarget`] without its secret.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteSummary {
    pub kind: &'static str,
    /// The folder address or the endpoint.
    pub location: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    /// The user name or the access key.
    pub account: String,
}

impl RemoteTarget {
    pub fn summary(&self) -> RemoteSummary {
        match self {
            Self::Webdav { url, username, .. } => RemoteSummary {
                kind: "webdav",
                location: url.clone(),
                region: String::new(),
                bucket: String::new(),
                prefix: String::new(),
                account: username.clone(),
            },
            Self::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                access_key,
                ..
            } => RemoteSummary {
                kind: "s3",
                location: endpoint.clone(),
                region: region.clone(),
                bucket: bucket.clone(),
                prefix: prefix.clone(),
                account: access_key.clone(),
            },
        }
    }

    fn secret(&self) -> &str {
        match self {
            Self::Webdav { password, .. } => password,
            Self::S3 { secret_key, .. } => secret_key,
        }
    }

    fn secret_mut(&mut self) -> &mut String {
        match self {
            Self::Webdav { password, .. } => password,
            Self::S3 { secret_key, .. } => secret_key,
        }
    }
}

/// One month that has been archived.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveEntry {
    /// `YYYY-MM`.
    pub month: String,
    /// File name inside the archive folder.
    pub file: String,
    pub created_at: DateTime<FixedOffset>,
    pub chats: usize,
    pub messages: usize,
    pub media_files: usize,
    pub bytes: u64,
    /// The month was removed from this computer after archiving.
    #[serde(default)]
    pub removed_local: bool,
    /// The archive is encrypted with the backup's password.
    #[serde(default)]
    pub encrypted: bool,
    /// SHA-256 of the archive file, in hex. Compared with the uploaded copy before the file
    /// here is deleted.
    #[serde(default)]
    pub sha256: Option<String>,
    /// When this very file was uploaded to the remote target.
    #[serde(default)]
    pub uploaded_at: Option<DateTime<FixedOffset>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveMonth {
    pub month: String,
    /// Messages of the month that are in the backup on this computer.
    pub local_messages: u64,
    /// The month is over, so nothing new is expected in it.
    pub finished: bool,
    pub archive: Option<ArchiveEntry>,
    /// The archive file is in the archive folder right now.
    pub file_present: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArchiveOverview {
    pub target_dir: Option<String>,
    pub auto: bool,
    /// The backup is encrypted, so the archives made now are encrypted with its password.
    pub encrypted: bool,
    /// Newest first.
    pub months: Vec<ArchiveMonth>,
    /// Archive files in the archive folder, for importing one made elsewhere.
    pub files: Vec<String>,
    /// Archive files that the key of this backup does not open: importing one needs the
    /// password the backup had when the archive was made.
    pub needs_password: Vec<String>,
    /// Where copies of the archives are uploaded.
    pub remote: Option<RemoteSummary>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArchiveImport {
    pub chats: usize,
    pub messages_in_archive: usize,
    pub messages_added: usize,
    /// Chats that did not fit the one here and were put beside it under a name of their own.
    #[serde(default)]
    pub beside: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    month: String,
    created_at: DateTime<FixedOffset>,
    chats: Vec<ManifestChat>,
    messages: usize,
    media_files: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct ManifestChat {
    folder: String,
    chat_id: String,
    title: String,
    messages: usize,
}

fn month_of(msg: &MessageRecord) -> String {
    msg.timestamp.format("%Y-%m").to_string()
}

/// What of these runs is of one month: an archive knows nothing of the time around it.
fn runs_of_month(runs: Vec<ReadingRun>, month: &str, messages: usize) -> Vec<ReadingRun> {
    let bounds = |offset: FixedOffset| {
        let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()?;
        let at = |day: NaiveDate| {
            let midnight = day.and_hms_opt(0, 0, 0)?;
            midnight.and_local_timezone(offset).single()
        };
        Some((at(first)?, at(first.checked_add_months(Months::new(1))?)?))
    };
    runs.into_iter()
        .filter_map(|mut run| {
            let (start, end) = bounds(*run.from.offset())?;
            if run.to < start || run.from >= end {
                return None;
            }
            if run.from < start {
                run.from = start;
                run.reached_start = Some(false);
                run.ended = None;
            }
            run.to = run.to.min(end);
            run.messages = run.messages.min(messages);
            run.gaps.retain(|gap| gap.before > start && gap.after < end);
            for gap in &mut run.gaps {
                gap.after = gap.after.max(start);
                gap.before = gap.before.min(end);
            }
            Some(run)
        })
        .collect()
}

fn is_month(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 7
        && bytes[4] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || b.is_ascii_digit())
}

fn archive_file_name(month: &str) -> String {
    format!("GLB-archive-{month}.zip")
}

/// Whether this is how an archive file is named. Names come from the web interface and are
/// joined to the archive folder and to remote addresses.
fn is_archive_file_name(file: &str) -> bool {
    file.starts_with("GLB-archive-")
        && file.ends_with(".zip")
        && file.len() <= 64
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && !file.contains("..")
}

/// SHA-256 of a file in hex, read in pieces.
pub fn file_sha256(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path).with_context(|| format!("無法開啟 {}", path.display()))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn archive_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("GLB-archive-") && name.ends_with(".zip"))
        .collect();
    files.sort();
    files.reverse();
    files
}

fn numbered_entry(number: usize) -> String {
    format!("data/{number:06}")
}

/// Whether an archive file is encrypted with a key other than the one of this backup. Reads
/// only the small key entry, not the archive.
fn needs_password(path: &Path, cipher: &VaultCipher) -> bool {
    let header = (|| -> Option<ArchiveKeyHeader> {
        let mut zip = zip::ZipArchive::new(fs::File::open(path).ok()?).ok()?;
        serde_json::from_slice(&read_entry(&mut zip, KEY_ENTRY).ok()?).ok()
    })();
    header.is_some_and(|header| cipher.open_archive_key(&header, None).is_err())
}

/// Writes the entries of an archive, in the open or encrypted under numbered names.
struct ArchiveWriter {
    zip: zip::ZipWriter<fs::File>,
    seal: Option<(ArchiveKeyHeader, LessSafeKey)>,
    /// The real names of the numbered entries, in order.
    names: Vec<String>,
}

impl ArchiveWriter {
    fn new(out: fs::File, seal: Option<(ArchiveKeyHeader, LessSafeKey)>) -> Self {
        Self {
            zip: zip::ZipWriter::new(out),
            seal,
            names: Vec::new(),
        }
    }

    fn options(compress: bool) -> SimpleFileOptions {
        let method = if compress {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        SimpleFileOptions::default()
            .compression_method(method)
            .large_file(true)
    }

    fn put(&mut self, name: String, bytes: &[u8], compress: bool) -> Result<()> {
        match &self.seal {
            None => {
                self.zip.start_file(name, Self::options(compress))?;
                self.zip.write_all(bytes)?;
            }
            Some((_, key)) => {
                // Ciphertext does not compress.
                self.zip
                    .start_file(numbered_entry(self.names.len()), Self::options(false))?;
                self.zip.write_all(&encrypt_with_key(key, bytes)?)?;
                self.names.push(name);
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        if let Some((header, key)) = &self.seal {
            let index = encrypt_with_key(key, &serde_json::to_vec(&self.names)?)?;
            self.zip.start_file(INDEX_ENTRY, Self::options(false))?;
            self.zip.write_all(&index)?;
            self.zip.start_file(KEY_ENTRY, Self::options(true))?;
            self.zip
                .write_all(serde_json::to_string_pretty(header)?.as_bytes())?;
        }
        self.zip.finish()?.sync_all()?;
        Ok(())
    }
}

/// A path taken from an archive, accepted only if it stays inside the folder it is joined to.
fn plain_relative(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    path.components()
        .all(|comp| matches!(comp, Component::Normal(_)))
        .then(|| path.to_path_buf())
}

impl BackupStore {
    fn archive_state(&self) -> ArchiveState {
        self.read_sidecar_file(STATE_FILE)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_archive_state(&self, state: &ArchiveState) -> Result<()> {
        self.write_sidecar_file(STATE_FILE, serde_json::to_string_pretty(state)?.as_bytes())?;
        // It may hold the secret of the remote target: of an unencrypted backup it is readable
        // as it stands, so at least keep other accounts of this computer out.
        #[cfg(unix)]
        if state.remote.is_some() {
            use std::os::unix::fs::PermissionsExt;
            let path = self.backup_dir().join(STATE_FILE);
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    fn archive_dir(&self, state: &ArchiveState) -> Result<PathBuf> {
        let dir = state
            .target_dir
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .context("尚未設定封存資料夾")?;
        Ok(PathBuf::from(dir))
    }

    /// Choose the archive folder and whether finished months are archived by themselves.
    pub fn set_archive_settings(&self, target_dir: Option<String>, auto: bool) -> Result<()> {
        self.ensure_unlocked()?;
        let target_dir = target_dir
            .map(|dir| dir.trim().to_string())
            .filter(|dir| !dir.is_empty());
        if let Some(dir) = &target_dir {
            let path = Path::new(dir);
            if !path.is_absolute() {
                bail!("封存資料夾必須是完整路徑");
            }
            if path.starts_with(self.backup_dir()) {
                bail!("封存資料夾不能放在備份資料夾裡面");
            }
            fs::create_dir_all(path).with_context(|| format!("無法使用封存資料夾 {dir}"))?;
        }
        let mut state = self.archive_state();
        state.target_dir = target_dir;
        state.auto = auto;
        self.save_archive_state(&state)
    }

    /// Where archives are uploaded, with its secret. For the code that uploads.
    pub fn archive_remote(&self) -> Option<RemoteTarget> {
        self.archive_state().remote
    }

    /// Set or clear where archives are uploaded. An empty secret keeps the stored one, so that
    /// the settings can be changed without typing it again.
    pub fn set_archive_remote(&self, remote: Option<RemoteTarget>) -> Result<()> {
        self.ensure_unlocked()?;
        let mut state = self.archive_state();
        let remote = remote.map(|mut next| {
            if next.secret().is_empty()
                && let Some(old) = &state.remote
                && std::mem::discriminant(old) == std::mem::discriminant(&next)
            {
                *next.secret_mut() = old.secret().to_string();
            }
            next
        });
        if state.remote != remote {
            // Another place: nothing has been uploaded there yet.
            for entry in &mut state.entries {
                entry.uploaded_at = None;
            }
        }
        state.remote = remote;
        self.save_archive_state(&state)
    }

    /// The archive of a month and where its file is, or would be, in the archive folder.
    pub fn archive_file(&self, month: &str) -> Result<(ArchiveEntry, PathBuf)> {
        self.ensure_unlocked()?;
        let state = self.archive_state();
        let Some(entry) = state.entries.iter().find(|e| e.month == month).cloned() else {
            bail!("{month} 尚未封存");
        };
        let path = self.archive_dir(&state)?.join(&entry.file);
        Ok((entry, path))
    }

    /// Where a file of this name is, or would be, in the archive folder.
    pub fn archive_folder_file(&self, file: &str) -> Result<PathBuf> {
        self.ensure_unlocked()?;
        if !is_archive_file_name(file) {
            bail!("封存檔名稱無效");
        }
        Ok(self.archive_dir(&self.archive_state())?.join(file))
    }

    /// Record that the archive file of a month, as it is now, was uploaded.
    pub fn mark_archive_uploaded(&self, month: &str, sha256: &str) -> Result<()> {
        let mut state = self.archive_state();
        let Some(entry) = state.entries.iter_mut().find(|e| e.month == month) else {
            bail!("{month} 尚未封存");
        };
        // Archived again while the upload ran: what was uploaded is the older file.
        if entry.sha256.as_deref() != Some(sha256) {
            bail!("{month} 在上傳期間重新封存了，請再上傳一次");
        }
        entry.uploaded_at = Some(Local::now().fixed_offset());
        self.save_archive_state(&state)
    }

    /// The months whose archive file is here and has not been uploaded yet.
    pub fn archives_to_upload(&self) -> Result<Vec<String>> {
        if self.is_locked() {
            return Ok(Vec::new());
        }
        let state = self.archive_state();
        let (Some(_), Ok(dir)) = (&state.remote, self.archive_dir(&state)) else {
            return Ok(Vec::new());
        };
        Ok(state
            .entries
            .iter()
            .filter(|e| e.uploaded_at.is_none() && dir.join(&e.file).is_file())
            .map(|e| e.month.clone())
            .collect())
    }

    /// The months of the backup and what has been archived of them.
    pub fn archive_overview(&self) -> Result<ArchiveOverview> {
        self.ensure_unlocked()?;
        let state = self.archive_state();
        let mut local: BTreeMap<String, u64> = BTreeMap::new();
        {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT substr(timestamp_rfc3339, 1, 7), COUNT(*) FROM messages GROUP BY 1",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (month, count) = row?;
                local.insert(month, count as u64);
            }
        }
        let this_month = Local::now().format("%Y-%m").to_string();
        let dir = self.archive_dir(&state).ok();
        let mut months: BTreeMap<String, ArchiveMonth> = local
            .into_iter()
            .map(|(month, local_messages)| {
                let entry = ArchiveMonth {
                    finished: month < this_month,
                    month: month.clone(),
                    local_messages,
                    archive: None,
                    file_present: false,
                };
                (month, entry)
            })
            .collect();
        for entry in state.entries {
            let month = months
                .entry(entry.month.clone())
                .or_insert_with(|| ArchiveMonth {
                    month: entry.month.clone(),
                    local_messages: 0,
                    finished: entry.month < this_month,
                    archive: None,
                    file_present: false,
                });
            month.file_present = dir
                .as_ref()
                .is_some_and(|dir| dir.join(&entry.file).is_file());
            month.archive = Some(entry);
        }
        let files = dir.as_deref().map(archive_files).unwrap_or_default();
        Ok(ArchiveOverview {
            target_dir: state.target_dir,
            auto: state.auto,
            encrypted: self.cipher.is_encrypted(),
            remote: state.remote.as_ref().map(RemoteTarget::summary),
            months: months.into_values().rev().collect(),
            needs_password: files
                .iter()
                .filter(|file| {
                    dir.as_ref()
                        .is_some_and(|dir| needs_password(&dir.join(file), &self.cipher))
                })
                .cloned()
                .collect(),
            files,
        })
    }

    /// Pack one month into the archive folder, replacing an earlier archive of that month.
    pub fn archive_month(&self, month: &str) -> Result<ArchiveEntry> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        if !is_month(month) {
            bail!("月份格式應為 YYYY-MM");
        }
        let mut state = self.archive_state();
        let dir = self.archive_dir(&state)?;
        fs::create_dir_all(&dir)?;
        let file = archive_file_name(month);
        let dest = dir.join(&file);
        let tmp = dir.join(format!(".{file}.{}.tmp", std::process::id()));

        let written = (|| -> Result<Manifest> {
            let out = fs::File::create(&tmp)
                .with_context(|| format!("無法寫入封存資料夾 {}", dir.display()))?;
            let manifest = self.write_archive(month, out)?;
            fs::rename(&tmp, &dest)?;
            Ok(manifest)
        })();
        let manifest = match written {
            Ok(manifest) => manifest,
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
        };

        let entry = ArchiveEntry {
            month: month.to_string(),
            file,
            created_at: manifest.created_at,
            chats: manifest.chats.len(),
            messages: manifest.messages,
            media_files: manifest.media_files,
            bytes: fs::metadata(&dest).map(|meta| meta.len()).unwrap_or(0),
            removed_local: false,
            encrypted: self.cipher.is_encrypted(),
            sha256: Some(file_sha256(&dest)?),
            uploaded_at: None,
        };
        state.entries.retain(|e| e.month != month);
        state.entries.push(entry.clone());
        self.save_archive_state(&state)?;
        info!(
            "Archived {month}: {} message(s) of {} chat(s) to {}",
            entry.messages,
            entry.chats,
            dest.display()
        );
        Ok(entry)
    }

    fn write_archive(&self, month: &str, out: fs::File) -> Result<Manifest> {
        let backup_dir = self.backup_dir();
        let mut out = ArchiveWriter::new(out, self.cipher.new_archive_key()?);
        let mut chats = Vec::new();
        let mut messages = 0usize;
        let mut added: HashSet<String> = HashSet::new();

        for dir in chat_dirs(&backup_dir)? {
            let log = MessageLog::load(&dir, &self.cipher)?;
            let records: Vec<&MessageRecord> = log
                .records
                .iter()
                .filter(|m| m.deleted_at.is_none() && month_of(m) == month)
                .collect();
            if records.is_empty() {
                continue;
            }
            let info = read_chat_info(&dir, &self.cipher)?
                .unwrap_or_else(|| recover_chat_info(&dir, &log.records));
            let folder = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let base = format!("chats/{folder}");

            out.put(
                format!("{base}/chat.json"),
                serde_json::to_string_pretty(&info)?.as_bytes(),
                true,
            )?;
            let mut jsonl = Vec::new();
            for record in &records {
                serde_json::to_writer(&mut jsonl, record)?;
                jsonl.push(b'\n');
            }
            out.put(format!("{base}/messages.jsonl"), &jsonl, true)?;
            let runs = runs_of_month(read_runs(&dir, &self.cipher)?, month, records.len());
            if !runs.is_empty() {
                out.put(
                    format!("{base}/{READINGS_FILE}"),
                    serde_json::to_string_pretty(&runs)?.as_bytes(),
                    true,
                )?;
            }
            let media = records
                .iter()
                .filter_map(|m| m.media.as_ref().map(|media| media.path.as_str()));
            let mut screens: Vec<&str> = screens_of(records.iter().copied()).into_iter().collect();
            screens.sort_unstable();
            for path in media.chain(screens) {
                let rel = path.replace('\\', "/");
                let name = if rel.starts_with("stickers/") {
                    rel.clone()
                } else {
                    format!("{base}/{rel}")
                };
                if added.contains(&name) {
                    continue;
                }
                // A file that is missing here is missing from the backup too; the archive
                // records what there is.
                if let Ok(Some(bytes)) = self.read_media_bytes(&info.chat_id, &rel) {
                    out.put(name.clone(), &bytes, false)?;
                    added.insert(name);
                }
            }
            messages += records.len();
            chats.push(ManifestChat {
                folder,
                chat_id: info.chat_id,
                title: info.title,
                messages: records.len(),
            });
        }
        if chats.is_empty() {
            bail!("{month} 沒有可封存的訊息");
        }
        let manifest = Manifest {
            format: FORMAT.to_string(),
            version: 1,
            month: month.to_string(),
            created_at: Local::now().fixed_offset(),
            chats,
            messages,
            media_files: added.len(),
        };
        out.put(
            MANIFEST.to_string(),
            serde_json::to_string_pretty(&manifest)?.as_bytes(),
            true,
        )?;
        out.finish()?;
        Ok(manifest)
    }

    /// Archive every finished month that has messages here and no archive yet, if the user
    /// asked for that. Returns the months archived.
    pub fn archive_due_months(&self) -> Result<Vec<String>> {
        if self.is_locked() {
            return Ok(Vec::new());
        }
        let overview = self.archive_overview()?;
        if !overview.auto || overview.target_dir.is_none() {
            return Ok(Vec::new());
        }
        let mut done = Vec::new();
        for month in overview.months.iter().rev() {
            if month.finished && month.local_messages > 0 && month.archive.is_none() {
                self.archive_month(&month.month)?;
                done.push(month.month.clone());
            }
        }
        Ok(done)
    }

    /// Remove an archived month from this computer, after reading the archive back and finding
    /// every message and file of the month in it. Returns how many messages were removed.
    pub fn remove_archived_month(&self, month: &str) -> Result<usize> {
        self.ensure_unlocked()?;
        let mut state = self.archive_state();
        let Some(entry) = state.entries.iter().find(|e| e.month == month).cloned() else {
            bail!("{month} 尚未封存");
        };
        let path = self.archive_dir(&state)?.join(&entry.file);
        if !path.is_file() {
            bail!(
                "找不到封存檔 {}，無法確認內容完整，因此不移除本機資料",
                path.display()
            );
        }
        // Opens the archive and reads every entry of it to its end, one at a time.
        let archived = ArchiveReader::open(&path, &self.cipher, None)
            .and_then(|mut reader| {
                let archived = reader.contents(month)?;
                reader.check_every_entry()?;
                Ok(archived)
            })
            .with_context(|| format!("無法確認封存檔 {} 的內容，因此不移除本機資料", entry.file))?;
        let by_chat: HashMap<&str, &ArchivedChat> = archived
            .chats
            .iter()
            .map(|chat| (chat.info.chat_id.as_str(), chat))
            .collect();

        // First check everything, then remove: a month is removed whole or not at all.
        let backup_dir = self.backup_dir();
        let mut plan: Vec<(String, HashSet<String>)> = Vec::new();
        for dir in chat_dirs(&backup_dir)? {
            let log = MessageLog::load(&dir, &self.cipher)?;
            let local: Vec<&MessageRecord> = log
                .records
                .iter()
                .filter(|m| m.deleted_at.is_none() && month_of(m) == month)
                .collect();
            let Some(first) = local.first() else {
                continue;
            };
            let chat_id = first.chat_id.clone();
            let Some(chat) = by_chat.get(chat_id.as_str()) else {
                bail!("封存檔缺少聊天室 {chat_id} 的訊息，請重新封存 {month} 後再試");
            };
            for m in &local {
                if !chat.ids.contains(&m.id) {
                    bail!("封存檔之後又有新的訊息備份進 {month}，請重新封存後再試");
                }
                if let Some(media) = &m.media
                    && self.resolve_media_file(&chat_id, &media.path).is_some()
                    && !chat.files.contains(&media.path.replace('\\', "/"))
                {
                    bail!("封存檔缺少檔案 {}，請重新封存 {month} 後再試", media.path);
                }
                if chat.readings.get(&m.id) != Some(&m.readings) {
                    bail!("封存檔之後又有來源讀到 {month} 的訊息，請重新封存後再試");
                }
            }
            plan.push((chat_id, local.iter().map(|m| m.id.clone()).collect()));
        }

        let mut removed = 0usize;
        for (chat_id, ids) in plan {
            removed += self.remove_messages_for_good(&chat_id, |m| ids.contains(&m.id))?;
        }
        if let Some(entry) = state.entries.iter_mut().find(|e| e.month == month) {
            entry.removed_local = true;
        }
        self.save_archive_state(&state)?;
        info!("Removed {removed} archived message(s) of {month} from this computer");
        Ok(removed)
    }

    /// Bring the content of an archive file in the archive folder back into the backup.
    ///
    /// `password` is needed for an encrypted archive that the key of this backup does not open:
    /// the password the backup had when the archive was made.
    pub fn import_archive(&self, file: &str, password: Option<&str>) -> Result<ArchiveImport> {
        self.ensure_unlocked()?;
        if !is_archive_file_name(file) {
            bail!("封存檔名稱無效");
        }
        let mut state = self.archive_state();
        let path = self.archive_dir(&state)?.join(file);
        if !path.is_file() {
            bail!("找不到封存檔 {}", path.display());
        }
        let mut reader = ArchiveReader::open(&path, &self.cipher, password)?;
        let archived = reader.contents("")?;
        let backup_dir = self.backup_dir();
        let mut result = ArchiveImport::default();

        {
            // One file at a time goes from the archive to the backup; a file that is here
            // already is not read.
            let _write = self.write_guard();
            for name in &archived.stickers {
                let Some(rel) = plain_relative(name) else {
                    continue;
                };
                let dest = backup_dir.join(rel);
                if !dest.exists() {
                    self.cipher.write_file(&dest, &reader.read(name)?)?;
                }
            }
        }
        for chat in archived.chats {
            result.chats += 1;
            result.messages_in_archive += chat.records.len();
            let here = chat.info.chat_id.clone();
            let back = Returning {
                runs: runs_of_month(chat.runs, &archived.month, chat.records.len()),
                info: chat.info,
                records: chat.records,
                purged: Purged::default(),
                wanted_again: true,
            };
            let _write = self.write_guard();
            let brought = self.bring_back(back, |rel| {
                chat.files
                    .contains(rel)
                    .then(|| reader.read(&format!("{}{rel}", chat.base)))
                    .transpose()
            })?;
            result.messages_added += brought.outcome.result.appended_count;
            result.beside += usize::from(brought.chat_id != here);
        }
        if let Some(entry) = state.entries.iter_mut().find(|e| e.month == archived.month) {
            entry.removed_local = false;
            self.save_archive_state(&state)?;
        }
        info!(
            "Imported archive {file}: {} of {} message(s) were not here yet",
            result.messages_added, result.messages_in_archive
        );
        Ok(result)
    }
}

struct ArchivedChat {
    info: ChatInfo,
    records: Vec<MessageRecord>,
    ids: HashSet<String>,
    /// What the sources said of each message, by its id.
    readings: HashMap<String, Vec<Reading>>,
    runs: Vec<ReadingRun>,
    /// `chats/<folder>/`, the start of the names of this chat's entries.
    base: String,
    /// Chat-relative paths (`media/...`, `screens/...`, `stickers/...`) of the files the archive holds.
    files: HashSet<String>,
}

/// What an archive holds, without the content of its media files.
struct Archived {
    month: String,
    chats: Vec<ArchivedChat>,
    /// The names of the `stickers/...` entries.
    stickers: Vec<String>,
}

/// Reads an archive one entry at a time, so that a month with gigabytes of videos needs no
/// more memory than its largest file.
struct ArchiveReader {
    zip: zip::ZipArchive<fs::File>,
    key: Option<LessSafeKey>,
    /// The name of each entry as the archive format knows it -> its name in the ZIP file.
    /// The two differ in an encrypted archive.
    entries: HashMap<String, String>,
}

impl ArchiveReader {
    fn open(path: &Path, cipher: &VaultCipher, password: Option<&str>) -> Result<Self> {
        let file = fs::File::open(path).with_context(|| format!("無法開啟 {}", path.display()))?;
        let mut zip = zip::ZipArchive::new(file).context("封存檔已損毀或不是 GLB 封存檔")?;
        let stored: Vec<String> = zip.file_names().map(str::to_string).collect();

        if !stored.iter().any(|name| name == KEY_ENTRY) {
            let entries = stored
                .into_iter()
                .filter(|name| !name.ends_with('/'))
                .map(|name| (name.replace('\\', "/"), name))
                .collect();
            return Ok(Self {
                zip,
                key: None,
                entries,
            });
        }
        let header: ArchiveKeyHeader = serde_json::from_slice(&read_entry(&mut zip, KEY_ENTRY)?)
            .context("封存檔的金鑰資訊已損毀")?;
        let key = cipher.open_archive_key(&header, password)?;
        let index = read_entry(&mut zip, INDEX_ENTRY).context("加密封存檔缺少索引")?;
        let names: Vec<String> = serde_json::from_slice(&decrypt_strict(&key, &index)?)
            .context("加密封存檔的索引已損毀")?;
        let entries = names
            .into_iter()
            .enumerate()
            .map(|(number, name)| (name, numbered_entry(number)))
            .collect();
        Ok(Self {
            zip,
            key: Some(key),
            entries,
        })
    }

    /// The content of one entry. Reading it to its end checks it: its checksum, and in an
    /// encrypted archive that it is what was encrypted.
    fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let stored = self
            .entries
            .get(name)
            .with_context(|| format!("封存檔缺少 {name}"))?;
        let bytes = read_entry(&mut self.zip, stored)
            .with_context(|| format!("封存檔中的 {name} 已損毀"))?;
        match &self.key {
            Some(key) => {
                decrypt_strict(key, &bytes).with_context(|| format!("封存檔中的 {name} 已損毀"))
            }
            None => Ok(bytes),
        }
    }

    /// Read every entry to its end and keep none: the archive is complete and undamaged if
    /// this returns.
    fn check_every_entry(&mut self) -> Result<()> {
        let names: Vec<String> = self.entries.keys().cloned().collect();
        for name in names {
            if self.key.is_some() {
                self.read(&name)?;
                continue;
            }
            // Nothing to decrypt, so the content need not be held at all.
            let stored = &self.entries[&name];
            let mut entry = self.zip.by_name(stored).context("封存檔已損毀")?;
            std::io::copy(&mut entry, &mut std::io::sink())
                .with_context(|| format!("封存檔中的 {name} 已損毀"))?;
        }
        Ok(())
    }

    /// The chats and messages of the archive and the names of its files. `month` must be the
    /// month of the archive unless it is empty.
    fn contents(&mut self, month: &str) -> Result<Archived> {
        if !self.entries.contains_key(MANIFEST) {
            bail!("這不是 GLB 封存檔（缺少 archive.json）");
        }
        let manifest: Manifest = serde_json::from_slice(&self.read(MANIFEST)?)
            .context("封存檔的 archive.json 已損毀")?;
        if manifest.format != FORMAT {
            bail!("這不是 GLB 封存檔");
        }
        if !month.is_empty() && manifest.month != month {
            bail!("封存檔的月份是 {}，不是 {month}", manifest.month);
        }
        let stickers: Vec<String> = self
            .entries
            .keys()
            .filter(|name| name.starts_with("stickers/"))
            .cloned()
            .collect();

        let mut chats = Vec::new();
        for chat in &manifest.chats {
            if sanitize_path_segment(&chat.folder) != chat.folder {
                bail!("封存檔中的資料夾名稱無效");
            }
            let base = format!("chats/{}/", chat.folder);
            let info: ChatInfo =
                serde_json::from_slice(&self.read(&format!("{base}chat.json"))?)
                    .with_context(|| format!("封存檔中聊天室 {} 的資料已損毀", chat.title))?;
            let records: Vec<MessageRecord> = self
                .read(&format!("{base}messages.jsonl"))?
                .split(|b| *b == b'\n')
                .filter(|line| !line.trim_ascii().is_empty())
                .map(serde_json::from_slice)
                .collect::<std::result::Result<_, _>>()
                .with_context(|| format!("封存檔中聊天室 {} 的訊息已損毀", chat.title))?;
            if records.len() != chat.messages {
                bail!("封存檔中聊天室 {} 的訊息數量不符", chat.title);
            }
            let media: Vec<String> = self
                .entries
                .keys()
                .filter(|name| {
                    name.strip_prefix(&base)
                        .is_some_and(|rel| rel.starts_with("media/") || rel.starts_with("screens/"))
                })
                .cloned()
                .collect();
            let mut files: HashSet<String> = media
                .iter()
                .map(|name| name[base.len()..].to_string())
                .collect();
            files.extend(stickers.iter().cloned());
            // Archives from before readings were noted have none.
            let runs_name = format!("{base}{READINGS_FILE}");
            let runs = if self.entries.contains_key(&runs_name) {
                serde_json::from_slice(&self.read(&runs_name)?).unwrap_or_default()
            } else {
                Vec::new()
            };
            chats.push(ArchivedChat {
                readings: records
                    .iter()
                    .map(|m| (m.id.clone(), m.readings.clone()))
                    .collect(),
                runs,
                ids: records.iter().map(|m| m.id.clone()).collect(),
                info,
                records,
                base,
                files,
            });
        }
        Ok(Archived {
            month: manifest.month,
            chats,
            stickers,
        })
    }
}

fn read_entry(zip: &mut zip::ZipArchive<fs::File>, stored: &str) -> Result<Vec<u8>> {
    let mut entry = zip.by_name(stored).context("封存檔已損毀")?;
    let mut bytes = Vec::with_capacity(entry.size().min(1 << 30) as usize);
    entry.read_to_end(&mut bytes)?;
    Ok(bytes)
}
