//! Chats that come back from the trash or from an archive while the backup already has a chat
//! under their identifier. Mostly that is the same chat, backed up again in the meantime; where
//! the two do not fit together, both are kept.

use crate::canonical::{MessageLog, read_chat_info};
use crate::readings::{SCREENS_DIR, add_run, id_of_title, index_coverage, read_runs, write_runs};
use crate::trash::{merge_purged, take_from_purged};
use crate::{BackupStore, IngestOutcome, sha256_hex};
use anyhow::{Context, Result, bail};
use glb_dedup::{Fit, Purged, merge_history_slice};
use glb_model::{ChatInfo, MessageRecord, ReadingRun};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// What comes back of one chat.
pub(crate) struct Returning {
    pub(crate) info: ChatInfo,
    pub(crate) records: Vec<MessageRecord>,
    pub(crate) runs: Vec<ReadingRun>,
    /// The messages that were removed for good before the chat went.
    pub(crate) purged: Purged,
    /// The user asks for these messages: also those come back that were removed for good here.
    pub(crate) wanted_again: bool,
}

pub(crate) struct BroughtBack {
    pub(crate) chat_id: String,
    pub(crate) outcome: IngestOutcome,
}

impl BackupStore {
    /// Whether the messages could be merged into the stored chat without leaving any out.
    fn takes_all(&self, chat_id: &str, records: &[MessageRecord]) -> Result<(bool, Fit)> {
        let stored = MessageLog::load(&self.chat_dir(chat_id), &self.cipher)?.records;
        let left_out = merge_history_slice(&stored, records.to_vec()).left_out;
        Ok((left_out == 0, glb_dedup::fit(&stored, records)))
    }

    /// Under which identifier and title a chat is stored that does not fit the one that has its
    /// own; `None` where it does. The same chat coming back twice gets the same place.
    fn place_beside(
        &self,
        info: &ChatInfo,
        records: &[MessageRecord],
    ) -> Result<Option<(String, String)>> {
        if records.is_empty() || self.takes_all(&info.chat_id, records)?.0 {
            return Ok(None);
        }
        let title = info.title.trim();
        let mut taken = HashSet::new();
        for dir in crate::chat_dirs(&self.backup_dir())? {
            let Some(other) = read_chat_info(&dir, &self.cipher)? else {
                continue;
            };
            let name = other.title.trim();
            let is_numbered = name
                .strip_prefix(title)
                .and_then(|rest| rest.strip_prefix(" (")?.strip_suffix(')'))
                .is_some_and(|n| n.parse::<u32>().is_ok());
            if is_numbered && self.takes_all(&other.chat_id, records)? == (true, Fit::Same) {
                return Ok(Some((other.chat_id, other.title)));
            }
            taken.insert(name.to_string());
        }
        let free = (2..)
            .map(|n| format!("{title} ({n})"))
            .find(|name| !taken.contains(name) && !self.holds_a_chat(&id_of_title(name)))
            .context("no name is left for the chat")?;
        Ok(Some((id_of_title(&free), free)))
    }

    /// Store a chat that comes back, merged into the one that is there or beside it. `file`
    /// gives the content of one of its files by its path in the chat's folder. The caller holds
    /// the write lock, and removes what the chat came from only after this went well.
    pub(crate) fn bring_back(
        &self,
        mut back: Returning,
        mut file: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
    ) -> Result<BroughtBack> {
        if let Some((chat_id, title)) = self.place_beside(&back.info, &back.records)? {
            // The room in LINE belongs to the chat that has it already.
            if let Some(there) = read_chat_info(&self.chat_dir(&back.info.chat_id), &self.cipher)?
                && there.line_room_mid == back.info.line_room_mid
            {
                back.info.line_room_mid = None;
            }
            back.info.chat_id = chat_id;
            back.info.title = title;
        }
        let chat_id = back.info.chat_id.clone();
        let chat_dir = self.chat_dir(&chat_id);
        for record in &mut back.records {
            record.chat_id = chat_id.clone();
        }

        // Files first: a message must not point at one that is not there.
        let known: HashMap<String, String> = MessageLog::load(&chat_dir, &self.cipher)?
            .records
            .into_iter()
            .filter_map(|m| m.media)
            .filter_map(|media| Some((media.path, media.sha256?)))
            .collect();
        let mut placed: HashMap<String, String> = HashMap::new();
        for record in &mut back.records {
            let sha256 = record.media.as_ref().and_then(|media| media.sha256.clone());
            let paths = record
                .media
                .iter_mut()
                .map(|media| (&mut media.path, sha256.as_deref()));
            let screens = record.readings.iter_mut().flat_map(|r| &mut r.screens);
            for (path, sha256) in paths.chain(screens.map(|path| (path, None))) {
                let rel = path.replace('\\', "/");
                if !is_of_the_chat(&rel) {
                    continue;
                }
                if !placed.contains_key(&rel) {
                    let same = sha256.is_some() && known.get(&rel).map(String::as_str) == sha256;
                    let dest = chat_dir.join(&rel);
                    let place = if same && dest.exists() {
                        rel.clone()
                    } else {
                        match file(&rel)? {
                            Some(bytes) => self.put_file(&chat_dir, &rel, &bytes)?,
                            None => rel.clone(),
                        }
                    };
                    placed.insert(rel.clone(), place);
                }
                *path = placed[&rel].clone();
            }
        }

        if back.wanted_again {
            take_from_purged(&chat_dir, &self.cipher, &back.records)?;
        }
        let outcome = self.ingest_locked(back.info, back.records, merge_history_slice)?;
        if outcome.result.left_out_count > 0 {
            bail!("聊天室的訊息無法完整還原，因此保留原處的資料");
        }
        merge_purged(&chat_dir, &self.cipher, back.purged)?;
        if !back.runs.is_empty() {
            let mut runs = read_runs(&chat_dir, &self.cipher)?;
            for run in back.runs {
                if !runs.contains(&run) {
                    add_run(&mut runs, run);
                }
            }
            write_runs(&chat_dir, runs, &self.cipher)?;
            let records = MessageLog::load(&chat_dir, &self.cipher)?.records;
            index_coverage(&self.conn(), &chat_id, &chat_dir, &records, &self.cipher)?;
        }
        Ok(BroughtBack { chat_id, outcome })
    }

    /// Write a file of a chat, under another name where the chat has another of this name.
    /// Returns the path it has.
    fn put_file(&self, chat_dir: &Path, rel: &str, bytes: &[u8]) -> Result<String> {
        let dest = chat_dir.join(rel);
        if !dest.exists() {
            self.cipher.write_file(&dest, bytes)?;
            return Ok(rel.to_string());
        }
        if self
            .cipher
            .read_file(&dest)
            .is_ok_and(|there| there == bytes)
        {
            return Ok(rel.to_string());
        }
        let (folder, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        let other = format!("{folder}/{}-{name}", &sha256_hex(bytes)[..8]);
        self.cipher.write_file(&chat_dir.join(&other), bytes)?;
        Ok(other)
    }
}

/// Whether a path is of a file in a chat's own folder, and leads nowhere else.
fn is_of_the_chat(rel: &str) -> bool {
    let path = Path::new(rel);
    (path.starts_with("media") || path.starts_with(SCREENS_DIR))
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}
