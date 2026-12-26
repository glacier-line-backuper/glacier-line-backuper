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
//! stickers/...                      shared by all chats
//! ```

use crate::canonical::{MessageLog, read_chat_info, sanitize_path_segment};
use crate::trash::forget_purged;
use crate::{BackupStore, chat_dirs, recover_chat_info};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset, Local};
use glb_model::{ChatInfo, MessageRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use tracing::info;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

/// Kept in the backup folder: where archives go and which months have one.
const STATE_FILE: &str = "archives.json";
const MANIFEST: &str = "archive.json";
const FORMAT: &str = "glb-archive";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ArchiveState {
    #[serde(default)]
    target_dir: Option<String>,
    /// Archive each month by itself once it is over.
    #[serde(default)]
    auto: bool,
    #[serde(default)]
    entries: Vec<ArchiveEntry>,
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
    /// Whether archives can be made: not while the backup is encrypted, see `archive_month`.
    pub available: bool,
    /// Newest first.
    pub months: Vec<ArchiveMonth>,
    /// Archive files in the archive folder, for importing one made elsewhere.
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArchiveImport {
    pub chats: usize,
    pub messages_in_archive: usize,
    pub messages_added: usize,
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
        self.write_sidecar_file(STATE_FILE, serde_json::to_string_pretty(state)?.as_bytes())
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
        Ok(ArchiveOverview {
            target_dir: state.target_dir,
            auto: state.auto,
            available: !self.cipher.is_encrypted(),
            months: months.into_values().rev().collect(),
            files: dir.as_deref().map(archive_files).unwrap_or_default(),
        })
    }

    /// Pack one month into the archive folder, replacing an earlier archive of that month.
    pub fn archive_month(&self, month: &str) -> Result<ArchiveEntry> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        if !is_month(month) {
            bail!("月份格式應為 YYYY-MM");
        }
        // An archive is not encrypted. Writing one from an encrypted backup would put its
        // content in the open in a folder that is usually synced elsewhere.
        if self.cipher.is_encrypted() {
            bail!("備份資料庫已加密，目前不支援封存（封存檔不會加密）");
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
        let text = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(true);
        let stored = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);
        let mut zip = zip::ZipWriter::new(out);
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

            zip.start_file(format!("{base}/chat.json"), text)?;
            zip.write_all(serde_json::to_string_pretty(&info)?.as_bytes())?;
            zip.start_file(format!("{base}/messages.jsonl"), text)?;
            for record in &records {
                serde_json::to_writer(&mut zip, record)?;
                zip.write_all(b"\n")?;
            }
            for media in records.iter().filter_map(|m| m.media.as_ref()) {
                let rel = media.path.replace('\\', "/");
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
                    zip.start_file(name.as_str(), stored)?;
                    zip.write_all(&bytes)?;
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
        zip.start_file(MANIFEST, text)?;
        zip.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;
        zip.finish()?.sync_all()?;
        Ok(manifest)
    }

    /// Archive every finished month that has messages here and no archive yet, if the user
    /// asked for that. Returns the months archived.
    pub fn archive_due_months(&self) -> Result<Vec<String>> {
        if self.is_locked() {
            return Ok(Vec::new());
        }
        let overview = self.archive_overview()?;
        if !overview.auto || !overview.available || overview.target_dir.is_none() {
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
        let archived = read_archive(&path, month)?;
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
    pub fn import_archive(&self, file: &str) -> Result<ArchiveImport> {
        self.ensure_unlocked()?;
        if sanitize_path_segment(file) != file || file.starts_with('.') {
            bail!("封存檔名稱無效");
        }
        let mut state = self.archive_state();
        let path = self.archive_dir(&state)?.join(file);
        if !path.is_file() {
            bail!("找不到封存檔 {}", path.display());
        }
        let archived = read_archive(&path, "")?;
        let backup_dir = self.backup_dir();
        let mut result = ArchiveImport::default();

        {
            let _write = self.write_guard();
            for (name, bytes) in &archived.stickers {
                let dest = backup_dir.join(name);
                if !dest.exists() {
                    self.cipher.write_file(&dest, bytes)?;
                }
            }
            for chat in &archived.chats {
                let chat_dir = self.chat_dir(&chat.info.chat_id);
                for (rel, bytes) in &chat.media {
                    let dest = chat_dir.join(rel);
                    if !dest.exists() {
                        self.cipher.write_file(&dest, bytes)?;
                    }
                }
                forget_purged(&chat_dir, &self.cipher, &chat.records)?;
            }
        }
        for chat in archived.chats {
            result.chats += 1;
            result.messages_in_archive += chat.records.len();
            let outcome = self.ingest_history_backfill(chat.info, chat.records)?;
            result.messages_added += outcome.result.appended_count;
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
    /// Chat-relative paths (`media/...`, `stickers/...`) of the files the archive holds.
    files: HashSet<String>,
    /// `media/...` path -> content.
    media: Vec<(PathBuf, Vec<u8>)>,
}

struct Archived {
    month: String,
    chats: Vec<ArchivedChat>,
    stickers: Vec<(PathBuf, Vec<u8>)>,
}

/// Read a whole archive. Every entry is read to its end, which checks its checksum, so an
/// archive that comes back from here is complete and undamaged. `month` must match unless empty.
fn read_archive(path: &Path, month: &str) -> Result<Archived> {
    let file = fs::File::open(path).with_context(|| format!("無法開啟 {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("封存檔已損毀或不是 GLB 封存檔")?;
    let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).context("封存檔已損毀")?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().replace('\\', "/");
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut bytes)
            .with_context(|| format!("封存檔中的 {name} 已損毀"))?;
        entries.insert(name, bytes);
    }
    let manifest: Manifest = entries
        .get(MANIFEST)
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .context("這不是 GLB 封存檔（缺少 archive.json）")?;
    if manifest.format != FORMAT {
        bail!("這不是 GLB 封存檔");
    }
    if !month.is_empty() && manifest.month != month {
        bail!("封存檔的月份是 {}，不是 {month}", manifest.month);
    }

    let stickers: Vec<(PathBuf, Vec<u8>)> = entries
        .iter()
        .filter(|(name, _)| name.starts_with("stickers/"))
        .filter_map(|(name, bytes)| Some((plain_relative(name)?, bytes.clone())))
        .collect();
    let sticker_names: HashSet<String> = entries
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
        let info: ChatInfo = entries
            .get(&format!("{base}chat.json"))
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .with_context(|| format!("封存檔缺少聊天室 {} 的資料", chat.title))?;
        let jsonl = entries
            .get(&format!("{base}messages.jsonl"))
            .with_context(|| format!("封存檔缺少聊天室 {} 的訊息", chat.title))?;
        let records: Vec<MessageRecord> = jsonl
            .split(|b| *b == b'\n')
            .filter(|line| !line.trim_ascii().is_empty())
            .map(serde_json::from_slice)
            .collect::<std::result::Result<_, _>>()
            .with_context(|| format!("封存檔中聊天室 {} 的訊息已損毀", chat.title))?;
        if records.len() != chat.messages {
            bail!("封存檔中聊天室 {} 的訊息數量不符", chat.title);
        }
        let media: Vec<(PathBuf, Vec<u8>)> = entries
            .iter()
            .filter_map(|(name, bytes)| {
                let rel = name.strip_prefix(&base)?;
                rel.starts_with("media/")
                    .then(|| Some((plain_relative(rel)?, bytes.clone())))?
            })
            .collect();
        let mut files: HashSet<String> = media
            .iter()
            .map(|(rel, _)| rel.to_string_lossy().replace('\\', "/"))
            .collect();
        files.extend(sticker_names.iter().cloned());
        chats.push(ArchivedChat {
            ids: records.iter().map(|m| m.id.clone()).collect(),
            info,
            records,
            files,
            media,
        });
    }
    Ok(Archived {
        month: manifest.month,
        chats,
        stickers,
    })
}
