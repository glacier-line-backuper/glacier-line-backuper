//! Albums and notes, kept beside the messages of a chat in `keepsakes.json`, their files in
//! `media/albums/<album>/` and `media/notes/<note>/`.
//!
//! What LINE does not show any more is marked and stays. LINE tells no identifiers: an album is
//! the same if its name is, or if most of its files are; a note if author and time are.
//!
//! They belong to no month, so an archive of a month does not hold them and removing that month
//! from this computer leaves them.

use crate::canonical::{read_chat_info, read_note, write_note};
use crate::{BackupStore, SearchFilter, chat_dirs, sha256_hex};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset};
use glb_model::{
    Album, ChatInfo, Keepsakes, KeptCounts, KeptItem, Note, NoteComment, NoteHit, ext_for_mime,
    guess_mime_from_filename, sniff_mime_from_bytes,
};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// What the album is called that has the thumbnails LINE still had as files and of which nothing
/// tells the message.
pub const THUMBNAILS_ALBUM: &str = "LINE 留下的縮圖（不知道屬於哪則訊息）";

pub(crate) const KEEPSAKES_FILE: &str = "keepsakes.json";

/// A thumbnail LINE still has, of a message nobody knows, and the photo or video itself where
/// LINE has that.
pub struct LeftFile {
    pub file: KeepsakeFile,
    pub itself: Option<KeepsakeFile>,
}

/// A file of an album or a note as it comes in.
pub struct KeepsakeFile {
    pub filename: String,
    pub bytes: Vec<u8>,
}

/// An album as it was read in LINE.
pub struct AlbumRead {
    pub name: String,
    pub files: Vec<KeepsakeFile>,
    /// How many items LINE says it has.
    pub told: Option<usize>,
    /// Whether `files` is all the album has now: what is not among them is gone from LINE.
    pub all: bool,
    /// The sums of files of it that were handed in just before: an album can be too big to be
    /// held in memory at once.
    pub before: Vec<String>,
}

pub struct NoteRead {
    pub author: String,
    pub at: DateTime<FixedOffset>,
    pub text: String,
    pub files: Vec<KeepsakeFile>,
    pub comments: Vec<NoteComment>,
}

/// An identifier that is the same wherever the same is read, and fit for a folder.
fn id_of(parts: &[&str]) -> String {
    sha256_hex(parts.join("\u{1f}").as_bytes())[..16].to_string()
}

impl BackupStore {
    pub fn keepsakes(&self, chat_id: &str) -> Result<Keepsakes> {
        self.ensure_unlocked()?;
        let path = self.chat_dir(chat_id).join(KEEPSAKES_FILE);
        Ok(read_note(&path, &self.cipher)?.unwrap_or_default())
    }

    /// Add an album, or what is new in one the backup has.
    pub fn keep_album(
        &self,
        chat_id: &str,
        read: AlbumRead,
        now: DateTime<FixedOffset>,
    ) -> Result<Album> {
        let name = read.name.trim().to_string();
        if name.is_empty() {
            bail!("相簿沒有名稱");
        }
        self.change_keepsakes(chat_id, |store, dir, kept| {
            let sums: HashSet<String> = (read.files.iter())
                .map(|f| sha256_hex(&f.bytes))
                .chain(read.before)
                .collect();
            let by_name = kept.albums.iter().position(|album| album.name == name);
            // A new name for an album whose files are mostly these. Only the whole album tells:
            // a single photo may be in two.
            let same_files = || read.all.then(|| album_of_files(kept, &sums)).flatten();
            let at = match by_name.or_else(same_files) {
                Some(at) => at,
                None => new_album(kept, &name, now),
            };
            let album = &mut kept.albums[at];
            if album.name != name {
                let before = std::mem::replace(&mut album.name, name.clone());
                album.earlier_names.push(before);
            }
            let folder = format!("media/albums/{}", album.id);
            store.keep_items(dir, &folder, &mut album.items, read.files, now)?;
            for item in &mut album.items {
                if sums.contains(&item.sha256) {
                    item.gone_since = None;
                } else if read.all {
                    item.gone_since.get_or_insert(now);
                }
            }
            album.told = read.told.or(album.told);
            album.whole = is_whole(album);
            album.read_at = now;
            album.gone_since = None;
            Ok(album.clone())
        })
    }

    /// Add a file to the album of this name, which is made if there is none. Somebody brings it
    /// in, so it tells nothing of what LINE shows now. Returns the album and whether the file is
    /// new in it.
    pub fn add_to_album(
        &self,
        chat_id: &str,
        name: &str,
        file: KeepsakeFile,
        now: DateTime<FixedOffset>,
    ) -> Result<(Album, bool)> {
        let name = name.trim();
        if name.is_empty() {
            bail!("相簿沒有名稱");
        }
        if file.bytes.is_empty() {
            bail!("{} 是空的檔案", file.filename);
        }
        let mime = mime_of(&file);
        if !mime.starts_with("image/") && !mime.starts_with("video/") {
            bail!("{} 不是照片或影片，不能放進相簿", file.filename);
        }
        self.change_keepsakes(chat_id, |store, dir, kept| {
            let at = match kept.albums.iter().position(|album| album.name == name) {
                Some(at) => at,
                None => new_album(kept, name, now),
            };
            let album = &mut kept.albums[at];
            let before = album.items.len();
            let folder = format!("media/albums/{}", album.id);
            store.keep_items(dir, &folder, &mut album.items, vec![file], now)?;
            album.whole = is_whole(album);
            Ok((album.clone(), album.items.len() > before))
        })
    }

    /// Keep the thumbnails LINE still has of a chat and of which nothing tells the message, as an
    /// album in the order they come in. Those `of_messages` are only noted, so that they do not
    /// get in later either, and what a message of the chat has as its file is not added again.
    /// Where LINE has the photo or video itself, that is kept in place of the thumbnail, also of
    /// one kept before. What LINE has no more stays. Returns how many are new.
    pub fn keep_thumbnails(
        &self,
        chat_id: &str,
        files: Vec<LeftFile>,
        of_messages: &[Vec<u8>],
        now: DateTime<FixedOffset>,
    ) -> Result<usize> {
        let of_messages: Vec<String> = of_messages.iter().map(|b| sha256_hex(b)).collect();
        let attached: HashSet<String> = self
            .read_messages_jsonl_on_disk(chat_id)?
            .into_iter()
            .filter_map(|message| message.media?.sha256)
            .collect();
        self.change_keepsakes(chat_id, |store, dir, kept| {
            let mut noted: HashSet<String> = kept.thumbnails_of_messages.iter().cloned().collect();
            for sum in of_messages {
                if noted.insert(sum.clone()) {
                    kept.thumbnails_of_messages.push(sum);
                }
            }
            let is_had = |file: &KeepsakeFile| {
                let sum = sha256_hex(&file.bytes);
                noted.contains(&sum) || attached.contains(&sum)
            };
            let files: Vec<LeftFile> = (files.into_iter())
                .filter(|one| {
                    !one.file.bytes.is_empty()
                        && !is_had(&one.file)
                        && !one.itself.as_ref().is_some_and(is_had)
                })
                .collect();
            if files.is_empty() {
                return Ok(0);
            }
            let at = (kept.albums.iter())
                .position(|album| album.name == THUMBNAILS_ALBUM)
                .unwrap_or_else(|| new_album(kept, THUMBNAILS_ALBUM, now));
            let album = &mut kept.albums[at];
            let before = album.items.len();
            let folder = format!("media/albums/{}", album.id);
            for LeftFile { file, itself } in files {
                let Some(itself) = itself.filter(|itself| !itself.bytes.is_empty()) else {
                    store.keep_items(dir, &folder, &mut album.items, vec![file], now)?;
                    continue;
                };
                let small = sha256_hex(&file.bytes);
                let had = album.items.iter().position(|item| item.sha256 == small);
                let end = album.items.len();
                store.keep_items(dir, &folder, &mut album.items, vec![itself], now)?;
                if let Some(had) = had
                    && album.items.len() > end
                {
                    // It takes the place of its thumbnail.
                    let item = album.items.pop().expect("just added");
                    let small = std::mem::replace(&mut album.items[had], item);
                    let _ = std::fs::remove_file(dir.join(small.path));
                }
            }
            album.read_at = now;
            Ok(album.items.len() - before)
        })
    }

    /// Add notes, or what has changed in those the backup has. Returns how many are new.
    pub fn keep_notes(
        &self,
        chat_id: &str,
        read: Vec<NoteRead>,
        now: DateTime<FixedOffset>,
    ) -> Result<usize> {
        self.change_keepsakes(chat_id, |store, dir, kept| {
            let mut new = 0;
            for read in read {
                let found = (kept.notes.iter())
                    .position(|note| note.author == read.author && note.at == read.at);
                let at = found.unwrap_or_else(|| {
                    new += 1;
                    kept.notes.push(Note {
                        id: id_of(&["note", &read.author, &read.at.to_rfc3339()]),
                        author: read.author.clone(),
                        at: read.at,
                        text: read.text.clone(),
                        earlier_texts: Vec::new(),
                        items: Vec::new(),
                        comments: Vec::new(),
                        read_at: now,
                        gone_since: None,
                    });
                    kept.notes.len() - 1
                });
                let note = &mut kept.notes[at];
                if note.text != read.text {
                    let before = std::mem::replace(&mut note.text, read.text);
                    note.earlier_texts.push(before);
                }
                for comment in read.comments {
                    if !note.comments.contains(&comment) {
                        note.comments.push(comment);
                    }
                }
                let sums: HashSet<String> =
                    read.files.iter().map(|f| sha256_hex(&f.bytes)).collect();
                let folder = format!("media/notes/{}", note.id);
                store.keep_items(dir, &folder, &mut note.items, read.files, now)?;
                for item in &mut note.items {
                    if sums.contains(&item.sha256) {
                        item.gone_since = None;
                    }
                }
                note.read_at = now;
                note.gone_since = None;
            }
            kept.notes.sort_by_key(|note| note.at);
            Ok(new)
        })
    }

    fn change_keepsakes<T>(
        &self,
        chat_id: &str,
        change: impl FnOnce(&Self, &Path, &mut Keepsakes) -> Result<T>,
    ) -> Result<T> {
        let _write = self.write_guard();
        self.ensure_unlocked()?;
        let dir = self.chat_dir(chat_id);
        read_chat_info(&dir, &self.cipher)?.context("找不到這個聊天室")?;
        let path = dir.join(KEEPSAKES_FILE);
        let mut kept: Keepsakes = read_note(&path, &self.cipher)?.unwrap_or_default();
        let done = change(self, &dir, &mut kept)?;
        write_note(&path, &kept, &self.cipher)?;
        Ok(done)
    }

    /// Add the albums and notes of a copy of the chat in `from`, which is about to be removed.
    /// Its files have been copied already, under the paths they had.
    pub(crate) fn merge_keepsakes(&self, chat_dir: &Path, from: &Path) -> Result<()> {
        let source = from.join(KEEPSAKES_FILE);
        if !source.is_file() {
            return Ok(());
        }
        let path = chat_dir.join(KEEPSAKES_FILE);
        let Ok(back) = read_note::<Keepsakes>(&source, &self.cipher)? else {
            // Nothing can be read of it, but it is not ours to throw away.
            let sum = sha256_hex(&fs::read(&source)?);
            let copy = format!("{KEEPSAKES_FILE}.damaged-{}", &sum[..8]);
            fs::copy(&source, chat_dir.join(copy))?;
            return Ok(());
        };
        let mut kept: Keepsakes = read_note(&path, &self.cipher)?.unwrap_or_default();
        for album in back.albums {
            add_album(&mut kept, album);
        }
        for note in back.notes {
            add_note(&mut kept, note);
        }
        for sum in back.thumbnails_of_messages {
            if !kept.thumbnails_of_messages.contains(&sum) {
                kept.thumbnails_of_messages.push(sum);
            }
        }
        kept.notes.sort_by_key(|note| note.at);
        write_note(&path, &kept, &self.cipher)
    }

    /// The chats that have albums or notes. They are few, and what they have is no more than a
    /// small file each, so it is read from there and is not in the index.
    fn chats_with_keepsakes(&self) -> Result<Vec<(ChatInfo, Keepsakes)>> {
        self.ensure_unlocked()?;
        let mut found = Vec::new();
        for dir in chat_dirs(&self.backup_dir())? {
            let path = dir.join(KEEPSAKES_FILE);
            if !path.is_file() {
                continue;
            }
            if let Some(info) = read_chat_info(&dir, &self.cipher)? {
                let kept = read_note(&path, &self.cipher)?.unwrap_or_default();
                found.push((info, kept));
            }
        }
        Ok(found)
    }

    pub fn keepsake_counts(&self) -> Result<KeptCounts> {
        let mut counts = KeptCounts::default();
        for (_, kept) in self.chats_with_keepsakes()? {
            counts.albums += kept.albums.len() as u64;
            counts.album_items += kept
                .albums
                .iter()
                .map(|a| a.items.len() as u64)
                .sum::<u64>();
            counts.notes += kept.notes.len() as u64;
        }
        Ok(counts)
    }

    /// Search the notes as [`BackupStore::search_messages`] does the messages, newest first.
    pub fn search_notes(&self, filter: SearchFilter<'_>, limit: usize) -> Result<Vec<NoteHit>> {
        let given = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let query = filter.query.trim().to_lowercase();
        let (mut from, mut to) = (given(filter.date_from), given(filter.date_to));
        if let (Some(first), Some(last)) = (&from, &to)
            && first > last
        {
            std::mem::swap(&mut from, &mut to);
        }
        // (A note is no message of any type.)
        if given(filter.msg_type).is_some() || (query.is_empty() && from.is_none() && to.is_none())
        {
            return Ok(Vec::new());
        }
        let chat_id = given(filter.chat_id);
        let mut hits = Vec::new();
        for (chat, kept) in self.chats_with_keepsakes()? {
            if chat_id.as_ref().is_some_and(|id| *id != chat.chat_id) {
                continue;
            }
            for note in kept.notes {
                let day = note.at.format("%Y-%m-%d").to_string();
                if from.as_ref().is_some_and(|from| day < *from)
                    || to.as_ref().is_some_and(|to| day > *to)
                {
                    continue;
                }
                let has = |text: &str| text.to_lowercase().contains(&query);
                let of_comment = |c: &NoteComment| format!("{}: {}", c.author, c.text);
                let Some(text) = (has(&note.text) || has(&note.author))
                    .then(|| note.text.clone())
                    .or_else(|| note.earlier_texts.iter().rev().find(|t| has(t)).cloned())
                    .or_else(|| note.comments.iter().map(of_comment).find(|c| has(c)))
                else {
                    continue;
                };
                hits.push(NoteHit {
                    chat_id: chat.chat_id.clone(),
                    chat_title: chat.title.clone(),
                    note_id: note.id,
                    author: note.author,
                    at: note.at,
                    text,
                });
            }
        }
        hits.sort_by_key(|hit| std::cmp::Reverse(hit.at));
        hits.truncate(limit.clamp(1, 500));
        Ok(hits)
    }

    /// Store the files that are not among `items` yet.
    fn keep_items(
        &self,
        dir: &Path,
        folder: &str,
        items: &mut Vec<KeptItem>,
        files: Vec<KeepsakeFile>,
        now: DateTime<FixedOffset>,
    ) -> Result<()> {
        for file in files {
            let sha256 = sha256_hex(&file.bytes);
            if let Some(item) = items.iter().find(|item| item.sha256 == sha256) {
                // The file itself may have got lost.
                let there = dir.join(&item.path);
                if !there.is_file() {
                    self.cipher.write_file(&there, &file.bytes)?;
                }
                continue;
            }
            let mime = mime_of(&file);
            let path = match ext_for_mime(mime) {
                Some(ending) => format!("{folder}/{}.{ending}", &sha256[..24]),
                None => format!("{folder}/{}", &sha256[..24]),
            };
            self.cipher.write_file(&dir.join(&path), &file.bytes)?;
            items.push(KeptItem {
                path,
                mime: Some(mime.to_string()),
                size: file.bytes.len() as u64,
                sha256,
                since: now,
                gone_since: None,
            });
        }
        Ok(())
    }
}

fn mime_of(file: &KeepsakeFile) -> &'static str {
    sniff_mime_from_bytes(&file.bytes).unwrap_or_else(|| guess_mime_from_filename(&file.filename))
}

/// Whether as many items are here as LINE said.
fn is_whole(album: &Album) -> bool {
    let here = (album.items.iter().filter(|i| i.gone_since.is_none())).count();
    album.told.is_some_and(|told| here >= told)
}

/// The album that has most of these files, if these are most of its files too.
fn album_of_files(kept: &Keepsakes, sums: &HashSet<String>) -> Option<usize> {
    kept.albums.iter().position(|album| {
        let shared = (album
            .items
            .iter()
            .filter(|item| sums.contains(&item.sha256)))
        .count();
        shared > 0 && shared * 2 > album.items.len().max(sums.len())
    })
}

/// Returns its place among the albums.
fn new_album(kept: &mut Keepsakes, name: &str, now: DateTime<FixedOffset>) -> usize {
    // (An album of that name may have been given another name since.)
    let mut id = id_of(&["album", name]);
    if kept.albums.iter().any(|album| album.id == id) {
        id = id_of(&["album", name, &now.to_rfc3339()]);
    }
    kept.albums.push(Album {
        id,
        name: name.to_string(),
        earlier_names: Vec::new(),
        items: Vec::new(),
        told: None,
        whole: false,
        read_at: now,
        gone_since: None,
    });
    kept.albums.len() - 1
}

/// Add an album of another copy of the chat. What the two disagree on is as the one read last
/// has it.
fn add_album(kept: &mut Keepsakes, mut other: Album) {
    let sums = other.items.iter().map(|item| item.sha256.clone()).collect();
    let at = (kept.albums.iter().position(|album| album.id == other.id))
        .or_else(|| kept.albums.iter().position(|a| a.name == other.name))
        .or_else(|| album_of_files(kept, &sums));
    let Some(at) = at else {
        kept.albums.push(other);
        return;
    };
    let album = &mut kept.albums[at];
    if other.read_at > album.read_at {
        std::mem::swap(album, &mut other);
    }
    add_items(&mut album.items, other.items);
    let mut names = other.earlier_names;
    names.push(other.name);
    names.append(&mut album.earlier_names);
    album.earlier_names = without_repeats(names, &album.name);
    album.told = album.told.or(other.told);
    album.whole = is_whole(album);
}

fn add_note(kept: &mut Keepsakes, mut other: Note) {
    let same = |note: &Note| note.author == other.author && note.at == other.at;
    let Some(at) = kept.notes.iter().position(same) else {
        kept.notes.push(other);
        return;
    };
    let note = &mut kept.notes[at];
    if other.read_at > note.read_at {
        std::mem::swap(note, &mut other);
    }
    add_items(&mut note.items, other.items);
    let mut texts = other.earlier_texts;
    texts.push(other.text);
    texts.append(&mut note.earlier_texts);
    note.earlier_texts = without_repeats(texts, &note.text);
    for comment in other.comments {
        if !note.comments.contains(&comment) {
            note.comments.push(comment);
        }
    }
}

fn add_items(items: &mut Vec<KeptItem>, others: Vec<KeptItem>) {
    for other in others {
        match items.iter_mut().find(|item| item.sha256 == other.sha256) {
            Some(item) => item.since = item.since.min(other.since),
            None => items.push(other),
        }
    }
}

/// What was there before `now`, each once.
fn without_repeats(before: Vec<String>, now: &str) -> Vec<String> {
    let mut seen = HashSet::from([now.to_string()]);
    (before.into_iter())
        .filter(|one| seen.insert(one.clone()))
        .collect()
}

/// The files of the albums and notes of a chat.
pub(crate) fn files_of(kept: &Keepsakes) -> impl Iterator<Item = &KeptItem> {
    let albums = kept.albums.iter().flat_map(|album| &album.items);
    albums.chain(kept.notes.iter().flat_map(|note| &note.items))
}
