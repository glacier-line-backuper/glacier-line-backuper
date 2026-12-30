//! What is kept of the readings of a chat beside its messages: which source read it when and
//! how far (`readings.json`), and the pictures of the screen it was read from (`screens/`).
//!
//! What each source said of a message is in the message itself, see [`glb_model::Reading`].

use crate::canonical::{
    MessageLog, read_note, sanitize_filename, sanitize_path_segment, write_note,
};
use crate::crypto::VaultCipher;
use crate::{BackupStore, SearchFilter, sha256_hex};
use anyhow::{Context, Result, bail};
use glb_model::{
    ChatCoverage, MessageRecord, MessageType, Reading, ReadingGap, ReadingRun,
    sniff_mime_from_bytes,
};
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

/// The runs noted for a chat. A file that is there but cannot be reached is an error, or the
/// next run would be written in place of all of them; of a damaged one nothing is known.
pub(crate) fn read_runs(chat_dir: &Path, cipher: &VaultCipher) -> Result<Vec<ReadingRun>> {
    let read: Option<ReadingsFile> = read_note(&chat_dir.join(READINGS_FILE), cipher)?.ok();
    Ok(read.map(|file| file.runs).unwrap_or_default())
}

pub(crate) fn write_runs(
    chat_dir: &Path,
    runs: Vec<ReadingRun>,
    cipher: &VaultCipher,
) -> Result<()> {
    write_note(
        &chat_dir.join(READINGS_FILE),
        &ReadingsFile { runs },
        cipher,
    )
}

/// Add a run to those of the chat. Runs of one source that meet are one: a backup a day must
/// not grow a list of a run a day.
pub(crate) fn add_run(runs: &mut Vec<ReadingRun>, mut new: ReadingRun) {
    let mut kept = Vec::with_capacity(runs.len() + 1);
    for old in runs.drain(..) {
        let is_over = old.from <= new.to && new.from <= old.to;
        let meets = old.source == new.source && is_over;
        if !meets {
            let mut old = old;
            // This one had messages in common with both.
            old.by_name_only &= new.by_name_only || !is_over;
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

/// What is known of how whole the chat is, given the messages that are kept.
pub(crate) fn coverage(runs: &[ReadingRun], records: &[MessageRecord]) -> Option<ChatCoverage> {
    let mut coverage = ChatCoverage::of(runs)?;
    let oldest = records.iter().map(|m| m.timestamp).min();
    // The backup had older messages before readings were noted: nothing is known of them, and
    // "read back to" a later day would be wrong.
    if let (Some(back_to), Some(oldest)) = (coverage.read_back_to, oldest)
        && oldest.timestamp().div_euclid(60) < back_to.timestamp().div_euclid(60)
    {
        coverage.read_back_to = None;
        coverage.ended = None;
        coverage.whole = true;
        // Where the readings have none of the messages that were here before, nobody read what
        // lies between the two.
        let run = runs.iter().min_by_key(|run| run.from)?;
        let to = run.gaps.first().map_or(run.to, |gap| gap.after);
        let was_here = |m: &&MessageRecord| match m.readings.as_slice() {
            [] => true,
            [only] => only.read_at.is_none(),
            _ => true,
        };
        let meets = records
            .iter()
            .filter(|m| m.timestamp >= back_to && m.timestamp <= to)
            .any(|m| was_here(&m));
        let last_before = records
            .iter()
            .map(|m| m.timestamp)
            .filter(|at| *at < back_to)
            .max();
        if let (false, Some(after)) = (meets, last_before) {
            coverage.gaps.insert(
                0,
                ReadingGap {
                    after,
                    before: back_to,
                },
            );
        }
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
    let runs = read_runs(chat_dir, cipher)?;
    let json = coverage(&runs, records)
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
pub(crate) fn id_of_title(title: &str) -> String {
    let digest = Sha256::digest(title.trim().as_bytes());
    format!("chat_txt_{}", crate::to_hex(&digest[..8]))
}

/// The first people who wrote in a chat, for telling chats without members apart.
fn writers(messages: &[MessageRecord]) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for message in messages {
        let name = message.sender.display_name.trim();
        if message.msg_type != MessageType::System
            && message.sender_is_told()
            && !matches!(name, "" | "本人" | "我")
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names.truncate(3);
    (!names.is_empty()).then(|| names.join("、"))
}

/// The stored chat a source read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMatch {
    pub chat_id: String,
    /// What it is called here.
    pub title: String,
    /// Nothing but the name says that it is this chat.
    pub by_name_only: bool,
}

impl BackupStore {
    /// Which stored chat a source read that only knows the chat's title, and what that chat is
    /// called here. Several chats can have one title: two friends of the same name, and every
    /// chat whose members have all left. They are told apart by their messages. A second one is
    /// called `title (2)`, and one without members by who wrote in it.
    ///
    /// Where the messages do not tell and only one chat has the title, it is taken to be that
    /// one, and said so. Which of several is meant is not guessed: that is an error.
    pub fn match_chat(&self, title: &str, messages: &[MessageRecord]) -> Result<ChatMatch> {
        self.ensure_unlocked()?;
        let title = title.trim();
        let nobody = NOBODY.iter().any(|name| title.eq_ignore_ascii_case(name));
        // The names a chat of this title may have here.
        let is_variant = |name: &str| {
            name.trim()
                .strip_prefix(title)
                .is_some_and(|rest| rest.starts_with(" (") && rest.ends_with(')'))
        };
        let mut same_title = Vec::new();
        let mut variants = Vec::new();
        let mut taken = HashSet::new();
        for dir in crate::chat_dirs(&self.backup_dir())? {
            let Some(info) = crate::read_chat_info(&dir, &self.cipher)? else {
                continue;
            };
            taken.insert(info.title.trim().to_string());
            if info.title.trim() == title || info.previous_titles.iter().any(|t| t.trim() == title)
            {
                same_title.push((info.chat_id, info.title));
            } else if is_variant(&info.title) {
                variants.push((info.chat_id, info.title));
            }
        }
        // Those called so now come before those that were once.
        same_title.sort_by_key(|(_, name)| name.trim() != title);
        let exact = same_title.len();
        let mut candidates = same_title;
        candidates.extend(variants);
        if nobody {
            // It had another name while somebody was in it.
            for id in self.chats_with_the_words_of(messages)? {
                if !candidates.iter().any(|(known, _)| *known == id)
                    && let Some(info) = crate::read_chat_info(&self.chat_dir(&id), &self.cipher)?
                {
                    candidates.push((id, info.title));
                }
            }
        }
        let mut best: Option<(usize, ChatMatch)> = None;
        let mut possible: Vec<(bool, ChatMatch)> = Vec::new();
        for (index, (id, name)) in candidates.into_iter().enumerate() {
            let stored = MessageLog::load(&self.chat_dir(&id), &self.cipher)?.records;
            match glb_dedup::fit(&stored, messages) {
                glb_dedup::Fit::Same => {
                    let common = glb_dedup::messages_in_common(&stored, messages);
                    if best.as_ref().is_none_or(|(most, _)| common > *most) {
                        let found = ChatMatch {
                            chat_id: id,
                            title: name,
                            by_name_only: false,
                        };
                        best = Some((common, found));
                    }
                }
                glb_dedup::Fit::Unknown if !nobody => {
                    // One that was only once called so stands back behind those that are.
                    let is_called_so = index >= exact || name.trim() == title;
                    possible.push((
                        is_called_so,
                        ChatMatch {
                            chat_id: id,
                            title: name,
                            by_name_only: !stored.is_empty() && !messages.is_empty(),
                        },
                    ));
                }
                _ => {}
            }
        }
        if let Some((_, found)) = best {
            return Ok(found);
        }
        if possible.iter().any(|(is_called_so, _)| *is_called_so) {
            possible.retain(|(is_called_so, _)| *is_called_so);
        }
        if possible.len() > 1 {
            let names: Vec<&str> = possible.iter().map(|(_, m)| m.title.as_str()).collect();
            bail!(
                "有幾個聊天都叫「{title}」（{}），從這次讀到的訊息看不出是哪一個。請指定完整的聊天名稱，或讀得更早一些",
                names.join("、")
            );
        }
        if let Some((_, found)) = possible.pop() {
            return Ok(found);
        }
        let first = match writers(messages) {
            Some(writers) if nobody => format!("{title} ({writers})"),
            _ => title.to_string(),
        };
        let mut names =
            std::iter::once(first.clone()).chain((2..).map(|n| format!("{first} ({n})")));
        let free = names
            .find(|name| !taken.contains(name) && !self.holds_a_chat(&id_of_title(name)))
            .context("no name is left for the chat")?;
        Ok(ChatMatch {
            chat_id: id_of_title(&free),
            title: free,
            by_name_only: false,
        })
    }

    /// Whether there is a chat under an identifier: a folder alone is none, pictures are kept
    /// before the messages they belong to.
    pub(crate) fn holds_a_chat(&self, chat_id: &str) -> bool {
        let dir = self.chat_dir(chat_id);
        dir.join("chat.json").is_file() || dir.join("messages.jsonl").is_file()
    }

    /// The stored chats that hold several of the longer texts of these messages.
    fn chats_with_the_words_of(&self, messages: &[MessageRecord]) -> Result<Vec<String>> {
        let mut texts: Vec<&str> = messages
            .iter()
            .filter(|m| m.msg_type == MessageType::Text)
            .filter_map(|m| m.text.as_deref())
            .map(str::trim)
            .filter(|text| (6..=60).contains(&text.chars().count()) && !text.contains('\n'))
            .collect();
        texts.sort_by_key(|text| std::cmp::Reverse(text.chars().count()));
        texts.dedup();
        let mut hits: HashMap<String, usize> = HashMap::new();
        for text in texts.into_iter().take(5) {
            let filter = SearchFilter {
                query: text,
                chat_id: None,
                msg_type: None,
                date_from: None,
                date_to: None,
            };
            let chats: HashSet<String> = self
                .search_messages(filter, 20)?
                .into_iter()
                .map(|hit| hit.message.chat_id)
                .collect();
            for id in chats {
                *hits.entry(id).or_default() += 1;
            }
        }
        Ok(hits
            .into_iter()
            .filter(|(_, count)| *count >= 2)
            .map(|(id, _)| id)
            .collect())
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
        let mut runs = read_runs(&chat_dir, &self.cipher)?;
        add_run(&mut runs, run);
        let records = MessageLog::load(&chat_dir, &self.cipher)?.records;
        let known = coverage(&runs, &records);
        write_runs(&chat_dir, runs, &self.cipher)?;
        index_coverage(&self.conn(), chat_id, &chat_dir, &records, &self.cipher)?;
        Ok(known)
    }

    /// What is known of how whole a chat is.
    pub fn coverage_of(&self, chat_id: &str) -> Result<Option<ChatCoverage>> {
        let records = self.read_messages_jsonl_on_disk(chat_id)?;
        Ok(coverage(&self.reading_runs(chat_id)?, &records))
    }

    pub fn reading_runs(&self, chat_id: &str) -> Result<Vec<ReadingRun>> {
        self.ensure_unlocked()?;
        read_runs(&self.chat_dir(chat_id), &self.cipher)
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
