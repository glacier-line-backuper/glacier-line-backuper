//! What is kept of the readings of a chat beside its messages: which source read it when and
//! how far (`readings.json`), and the pictures of the screen it was read from (`screens/`).
//!
//! What each source said of a message is in the message itself, see [`glb_model::Reading`].

use crate::canonical::{MessageLog, sanitize_filename, sanitize_path_segment};
use crate::crypto::VaultCipher;
use crate::{BackupStore, sha256_hex};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset};
use glb_model::{ChatCoverage, MessageRecord, Reading, ReadingRun, sniff_mime_from_bytes};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// In the chat's folder.
pub(crate) const READINGS_FILE: &str = "readings.json";
pub(crate) const SCREENS_DIR: &str = "screens";

#[derive(Default, Serialize, Deserialize)]
struct ReadingsFile {
    #[serde(default)]
    runs: Vec<ReadingRun>,
}

pub(crate) fn read_runs(chat_dir: &Path, cipher: &VaultCipher) -> Vec<ReadingRun> {
    let path = chat_dir.join(READINGS_FILE);
    if !path.is_file() {
        return Vec::new();
    }
    cipher
        .read_file(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ReadingsFile>(&bytes).ok())
        .map(|file| file.runs)
        .unwrap_or_default()
}

pub(crate) fn write_runs(
    chat_dir: &Path,
    runs: Vec<ReadingRun>,
    cipher: &VaultCipher,
) -> Result<()> {
    cipher.write_file(
        &chat_dir.join(READINGS_FILE),
        serde_json::to_string_pretty(&ReadingsFile { runs })?.as_bytes(),
    )
}

/// Add a run to those of the chat. Runs of one source that meet are one: a backup a day must
/// not grow a list of a run a day.
pub(crate) fn add_run(runs: &mut Vec<ReadingRun>, mut new: ReadingRun) {
    let mut kept = Vec::with_capacity(runs.len() + 1);
    for old in runs.drain(..) {
        let meets = old.source == new.source && old.from <= new.to && new.from <= old.to;
        if !meets {
            kept.push(old);
            continue;
        }
        // Where the newer run read a place without a gap, the older one's gap is closed.
        let mut gaps: Vec<_> = old
            .gaps
            .into_iter()
            .filter(|gap| {
                let read_again = new.from <= gap.after && new.to >= gap.before;
                let still_open = new
                    .gaps
                    .iter()
                    .any(|other| other.after < gap.before && gap.after < other.before);
                !read_again || still_open
            })
            .collect();
        gaps.append(&mut new.gaps);
        gaps.sort_by_key(|gap| (gap.after, gap.before));
        gaps.dedup();
        new.gaps = gaps;
        if !(new.from <= old.from && new.to >= old.to) {
            new.gaps_elsewhere = new.gaps_elsewhere.max(old.gaps_elsewhere);
        }
        if old.from < new.from {
            new.from = old.from;
            new.ended = old.ended;
            new.reached_start = old.reached_start;
        } else if old.reached_start == Some(true) {
            new.reached_start = Some(true);
            new.ended = old.ended;
        }
        new.to = new.to.max(old.to);
        new.messages = new.messages.max(old.messages);
    }
    kept.push(new);
    kept.sort_by_key(|run| (run.from, run.to));
    *runs = kept;
}

/// What is known of how whole the chat is, given the first message that is kept.
pub(crate) fn coverage(
    runs: &[ReadingRun],
    oldest: Option<DateTime<FixedOffset>>,
) -> Option<ChatCoverage> {
    let mut coverage = ChatCoverage::of(runs)?;
    // The backup had older messages before readings were noted: nothing is known of them, and
    // "read back to" a later day would be wrong.
    if let (Some(back_to), Some(oldest)) = (coverage.read_back_to, oldest)
        && oldest.timestamp().div_euclid(60) < back_to.timestamp().div_euclid(60)
    {
        coverage.read_back_to = None;
        coverage.ended = None;
        coverage.whole = true;
    }
    Some(coverage)
}

/// Put what is known of the chat into its row of the index.
pub(crate) fn index_coverage(
    conn: &Connection,
    chat_id: &str,
    chat_dir: &Path,
    records: &[MessageRecord],
    cipher: &VaultCipher,
) -> Result<()> {
    let runs = read_runs(chat_dir, cipher);
    let oldest = records.iter().map(|m| m.timestamp).min();
    let json = coverage(&runs, oldest)
        .map(|coverage| serde_json::to_string(&coverage))
        .transpose()?;
    conn.execute(
        "UPDATE chats SET coverage_json = ?2 WHERE chat_id = ?1",
        params![chat_id, json],
    )?;
    Ok(())
}

/// The pictures of the screen these messages are on, relative to the chat's folder.
pub(crate) fn screens_of<'a>(
    records: impl IntoIterator<Item = &'a MessageRecord>,
) -> HashSet<&'a str> {
    records
        .into_iter()
        .flat_map(|m| &m.readings)
        .flat_map(|reading: &Reading| &reading.screens)
        .map(String::as_str)
        .filter(|path| is_screen_path(path))
        .collect()
}

pub(crate) fn is_screen_path(rel: &str) -> bool {
    let path = Path::new(rel);
    path.starts_with(SCREENS_DIR)
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// What LINE calls every chat that has no members any more, in its languages.
const NOBODY: [&str; 7] = [
    "沒有成員",
    "無成員",
    "没有成员",
    "No members",
    "Empty chat",
    "メンバーがいません",
    "ไม่มีสมาชิก",
];

/// The identifier a chat gets that is only known by its title.
fn id_of_title(title: &str) -> String {
    let digest = Sha256::digest(title.trim().as_bytes());
    format!("chat_txt_{}", crate::to_hex(&digest[..8]))
}

impl BackupStore {
    /// Which stored chat a source read that only knows the chat's title, and what that chat is
    /// called here. Several chats can have one title: two friends of the same name, and every
    /// chat whose members have all left. They are told apart by their messages, and the second
    /// is called `title (2)`.
    pub fn chat_for_reading(
        &self,
        title: &str,
        messages: &[MessageRecord],
    ) -> Result<(String, String)> {
        self.ensure_unlocked()?;
        let title = title.trim();
        let nobody = NOBODY.iter().any(|name| title.eq_ignore_ascii_case(name));
        let mut free = None;
        let mut possible = None;
        for number in 1..=200 {
            let name = match number {
                1 => title.to_string(),
                n => format!("{title} ({n})"),
            };
            let id = id_of_title(&name);
            let stored = MessageLog::load(&self.chat_dir(&id), &self.cipher)?.records;
            if stored.is_empty() {
                free = Some((id, name));
                break;
            }
            match glb_dedup::fit(&stored, messages) {
                glb_dedup::Fit::Same => return Ok((id, name)),
                glb_dedup::Fit::Unknown if !nobody && possible.is_none() => {
                    possible = Some((id, name));
                }
                _ => {}
            }
        }
        possible
            .or(free)
            .context("同名的聊天室太多，無法分辨這是哪一個")
    }

    /// Note that a source has read a chat, and how far.
    pub fn record_reading_run(
        &self,
        chat_id: &str,
        run: ReadingRun,
    ) -> Result<Option<ChatCoverage>> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        if !chat_dir.is_dir() {
            bail!("找不到聊天室 {chat_id}");
        }
        let mut runs = read_runs(&chat_dir, &self.cipher);
        add_run(&mut runs, run);
        let records = MessageLog::load(&chat_dir, &self.cipher)?.records;
        let oldest = records.iter().map(|m| m.timestamp).min();
        let known = coverage(&runs, oldest);
        write_runs(&chat_dir, runs, &self.cipher)?;
        index_coverage(&self.conn(), chat_id, &chat_dir, &records, &self.cipher)?;
        Ok(known)
    }

    pub fn reading_runs(&self, chat_id: &str) -> Result<Vec<ReadingRun>> {
        self.ensure_unlocked()?;
        Ok(read_runs(&self.chat_dir(chat_id), &self.cipher))
    }

    /// Keep pictures of the screen for a chat. `run` names the reading they are from. Returns
    /// for each given name the path to note in the readings.
    pub fn store_screens(
        &self,
        chat_id: &str,
        run: &str,
        screens: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<HashMap<String, String>> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let folder = format!("{SCREENS_DIR}/{}", sanitize_path_segment(run));
        let mut paths = HashMap::new();
        for (name, bytes) in screens {
            if !sniff_mime_from_bytes(&bytes).is_some_and(|mime| mime.starts_with("image/")) {
                continue;
            }
            let mut rel = format!("{folder}/{}", sanitize_filename(&name));
            let mut file = self.chat_dir(chat_id).join(&rel);
            if file.exists() {
                rel = format!(
                    "{folder}/{}-{}",
                    &sha256_hex(&bytes)[..8],
                    sanitize_filename(&name)
                );
                file = self.chat_dir(chat_id).join(&rel);
            }
            self.cipher.write_file(&file, &bytes)?;
            paths.insert(name, rel);
        }
        Ok(paths)
    }
}
