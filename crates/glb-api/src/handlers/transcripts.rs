//! Chats another program read from LINE's window: taken into the backup as readings of the
//! messages, with what the program could not tell said to be untold.
//!
//! They come from the reader of the LINE app and from files the user imports (what the app for
//! reading LINE on a phone writes has the same form).

use super::chats::{ImportTxtRequest, take_transcript};
use super::line_app::Event;
use crate::AppState;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveTime, TimeZone};
use glb_collector_txt::{classify_txt_body, derive_txt_sender_id};
use glb_model::{
    ChatInfo, FORMAT_VERSION, ImportResult, LineAppDevice, MessageRecord, MessageSource,
    MessageType, NoteComment, Reading, ReadingGap, ReadingMethod, ReadingPlatform, ReadingRun,
    ReadingSource, Sender, TimestampPrecision, UNKNOWN_SENDER_ID, Untold,
};
use glb_store::{AlbumRead, BackupStore, ChatMatch, KeepsakeFile, LeftFile, MediaUpload, NoteRead};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use tokio::io::AsyncWriteExt as _;

/// A chat read off the screen. Every field that came later has a default.
#[derive(Deserialize, Default)]
pub(super) struct Transcript {
    /// `glb-line-transcript/…`, or the form of the app for phones.
    #[serde(default)]
    format: String,
    title: String,
    /// Which LINE it was read from: `line-mac`, `line-windows`, `line-android`,
    /// `line-android-app`.
    #[serde(default)]
    source: String,
    /// `tree`, `picture`, `files` or `app`.
    #[serde(default)]
    method: Option<String>,
    /// The name of the signed-in user, where the reader could tell it.
    #[serde(default)]
    own_name: Option<String>,
    #[serde(default)]
    chat_kind: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    reached_start: Option<bool>,
    #[serde(default)]
    gaps: usize,
    #[serde(default)]
    ended: Option<String>,
    #[serde(default)]
    read_back_to: Option<NaiveDate>,
    /// The folder of the kept pictures of the screen, beside the file.
    #[serde(default)]
    screens: Option<String>,
    lines: Vec<TranscriptLine>,
}

#[derive(Deserialize, Default)]
struct TranscriptLine {
    date: NaiveDate,
    /// Missing where LINE shows none, as for notices.
    #[serde(default)]
    time: Option<String>,
    /// Missing for a notice; empty for the signed-in user.
    #[serde(default)]
    sender: Option<String>,
    /// Somebody's message, but LINE does not tell whose.
    #[serde(default)]
    sender_unknown: bool,
    #[serde(default)]
    text: String,
    #[serde(default)]
    kind: Option<String>,
    /// Messages may be missing between this line and the one before it.
    #[serde(default)]
    gap_before: bool,
    /// LINE showed only the beginning of the text.
    #[serde(default)]
    cut: bool,
    /// How much of the text was also seen in the pictures of the screen, 0 to 100.
    #[serde(default)]
    seen: Option<u8>,
    #[serde(default)]
    screens: Vec<String>,
    /// The photo, video, voice message or file the message is, where the reader got hold of it.
    #[serde(default)]
    media: Option<TranscriptMedia>,
}

#[derive(Deserialize)]
struct TranscriptMedia {
    /// The name of the file in the reader's folder.
    file: String,
    kind: String,
    #[serde(default)]
    name: Option<String>,
    /// Only the small picture the app shows in the chat: the device did not hold the original.
    #[serde(default)]
    preview: bool,
}

/// What readers write in place of something they saw but could not tell.
const UNTOLD_MEDIA: [&str; 2] = ["[照片、貼圖或檔案]", "[未能讀出的內容]"];

impl Transcript {
    /// Whether the times of notices are times LINE showed. The first form of the file gave
    /// each line a time, for a notice that of the line before it.
    fn notices_have_times(&self) -> bool {
        !self.format.ends_with("-transcript/1")
    }

    /// Whether a file the user gave is one of these, and not a text export.
    pub(super) fn is_one(content: &str) -> bool {
        content
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('{')
    }

    pub(super) fn parse(content: &str) -> Result<Self> {
        let transcript: Self = serde_json::from_str(content.trim_start_matches('\u{feff}'))
            .context("這個檔案不是聊天記錄（JSON 格式不符）")?;
        if !transcript.format.is_empty() && !transcript.format.contains("-transcript/") {
            bail!("不認得的聊天記錄格式：{}", transcript.format);
        }
        if transcript.lines.is_empty() {
            bail!("檔案裡沒有訊息");
        }
        Ok(transcript)
    }

    fn read_by(&self) -> ReadingSource {
        ReadingSource {
            method: match self.method.as_deref() {
                Some("picture" | "ocr") => ReadingMethod::Recognition,
                Some("files") => ReadingMethod::LineFiles,
                Some("export") => ReadingMethod::TxtExport,
                _ => ReadingMethod::UiTree,
            },
            platform: match self.source.as_str() {
                "line-mac" => Some(ReadingPlatform::Macos),
                "line-windows" => Some(ReadingPlatform::Windows),
                "line-android" | "line-android-app" => Some(ReadingPlatform::Android),
                _ => None,
            },
        }
    }

    /// The messages as they would be stored in this chat.
    pub(super) fn messages(
        &self,
        chat_id: &str,
        own_name: Option<&str>,
        clock: Option<FixedOffset>,
    ) -> Vec<MessageRecord> {
        let read_at = Local::now().fixed_offset();
        self.records(chat_id, own_name, clock, read_at, &HashMap::new())
    }

    /// Every line as a message, in the order of the chat.
    fn records(
        &self,
        chat_id: &str,
        own_name: Option<&str>,
        clock: Option<FixedOffset>,
        read_at: DateTime<FixedOffset>,
        screens: &HashMap<String, String>,
    ) -> Vec<MessageRecord> {
        let own = own_name
            .or(self.own_name.as_deref())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("本人");
        let source = self.read_by();
        let mut before: Option<DateTime<FixedOffset>> = None;
        let mut alike: HashMap<String, usize> = HashMap::new();
        let mut records = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            let mut reading = Reading::new(source, Some(read_at));
            let notice = !line.sender_unknown
                && (line.kind.as_deref() == Some("notice") || line.sender.is_none());
            let time = line
                .time
                .as_deref()
                .filter(|_| !notice || self.notices_have_times())
                .and_then(|time| NaiveTime::parse_from_str(time.trim(), "%H:%M").ok());
            let timestamp = match time {
                Some(time) => at(line.date, time, clock),
                None => {
                    reading.untold.push(Untold::Time);
                    // It stands after the message before it, on its own day.
                    before
                        .filter(|before| before.date_naive() == line.date)
                        .unwrap_or_else(|| at(line.date, NaiveTime::MIN, clock))
                }
            };
            before = Some(timestamp);

            let mut msg_type = line
                .media
                .as_ref()
                .and_then(kind_of)
                .unwrap_or_else(|| classify_txt_body(&line.text));
            match line.kind.as_deref() {
                Some("photo") => msg_type = MessageType::Image,
                Some("video") => msg_type = MessageType::Video,
                Some("voice") => msg_type = MessageType::Audio,
                Some("sticker") => msg_type = MessageType::Sticker,
                Some("file") => msg_type = MessageType::File,
                Some("media") if line.media.is_none() => {
                    msg_type = MessageType::Unknown;
                    reading.untold.push(Untold::Kind);
                }
                // A line that says nothing at all is a picture LINE has no word for.
                _ if line.media.is_none()
                    && (line.text.trim().is_empty()
                        || UNTOLD_MEDIA.contains(&line.text.trim())) =>
                {
                    msg_type = MessageType::Unknown;
                    reading.untold.push(Untold::Kind);
                }
                _ => {}
            }
            let sender = if notice {
                msg_type = MessageType::System;
                Sender {
                    id: "system".to_string(),
                    display_name: "System".to_string(),
                }
            } else {
                match line.sender.as_deref().map(str::trim) {
                    Some(name) if !line.sender_unknown => {
                        let name = if name.is_empty() { own } else { name };
                        Sender {
                            id: derive_txt_sender_id(name),
                            display_name: name.to_string(),
                        }
                    }
                    _ => {
                        reading.untold.push(Untold::Sender);
                        Sender {
                            id: UNKNOWN_SENDER_ID.to_string(),
                            display_name: String::new(),
                        }
                    }
                }
            };
            reading.cut = line.cut;
            reading.certainty = line.seen.map(|seen| seen.min(100));
            reading.screens = line
                .screens
                .iter()
                .filter_map(|name| screens.get(name).cloned())
                .collect();

            // The same line of the same chat has the same name however often it is read.
            let mut hasher = Sha256::new();
            for part in [
                chat_id,
                &timestamp.to_rfc3339(),
                &sender.display_name,
                &line.text,
            ] {
                hasher.update(part.as_bytes());
                hasher.update(b"|");
            }
            let hash: String = hasher.finalize()[..10]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let nth = alike.entry(hash.clone()).or_default();
            *nth += 1;
            let id = match *nth {
                1 => format!("msg_seen_{hash}"),
                n => format!("msg_seen_{hash}_{n}"),
            };
            records.push(MessageRecord {
                more: Default::default(),
                format_version: FORMAT_VERSION,
                id,
                chat_id: chat_id.to_string(),
                seq: records.len() as u64 + 1,
                timestamp,
                timestamp_precision: TimestampPrecision::Minute,
                sender,
                msg_type,
                text: (!line.text.is_empty()).then(|| line.text.replace('\u{fffc}', "(emoji)")),
                media: None,
                reply_to: None,
                unsent: false,
                edited: false,
                reactions: Vec::new(),
                source: MessageSource::LinePc,
                raw: None,
                deleted_at: None,
                readings: vec![reading],
            });
        }
        records
    }

    /// How much of the chat this reading is.
    fn run(
        &self,
        records: &[MessageRecord],
        read_at: DateTime<FixedOffset>,
        clock: Option<FixedOffset>,
        to_the_newest: bool,
    ) -> Option<ReadingRun> {
        let first = records.first()?.timestamp;
        let last = records.last()?.timestamp;
        let gaps: Vec<ReadingGap> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(index, line)| line.gap_before && *index > 0)
            .map(|(index, _)| ReadingGap {
                after: records[index - 1].timestamp,
                before: records[index].timestamp,
            })
            .collect();
        // Asked to read back to a day, the reader saw that nothing older of that day is
        // there: the days up to its first message are read as well.
        let from = match (self.ended.as_deref(), self.read_back_to) {
            (Some("since"), Some(day)) => at(day, NaiveTime::MIN, clock).min(first),
            _ => first,
        };
        let whole = self.reached_start == Some(true) || self.ended.as_deref() == Some("beginning");
        Some(ReadingRun {
            source: self.read_by(),
            read_at,
            from,
            to: if to_the_newest {
                read_at.max(last)
            } else {
                last
            },
            messages: records.len(),
            reached_start: Some(whole),
            ended: self.ended.clone(),
            gaps_elsewhere: self.gaps.saturating_sub(gaps.len()),
            by_name_only: false,
            gaps,
        })
    }
}

fn at(date: NaiveDate, time: NaiveTime, clock: Option<FixedOffset>) -> DateTime<FixedOffset> {
    let moment = date.and_time(time);
    match clock {
        Some(clock) => clock.from_local_datetime(&moment).single(),
        // `earliest` picks one of the two candidates when clocks are set back.
        None => Local
            .from_local_datetime(&moment)
            .earliest()
            .map(|at| at.fixed_offset()),
    }
    .unwrap_or_else(|| moment.and_utc().fixed_offset())
}

/// Where a transcript comes from, beside what it says itself.
#[derive(Default)]
pub(super) struct Origin {
    pub(super) own_name: Option<String>,
    pub(super) title: Option<String>,
    pub(super) clock: Option<FixedOffset>,
    /// It was read just now, up to the newest message, and is not a file from some time ago.
    pub(super) just_read: bool,
    /// What chats are called here that are not to be backed up.
    pub(super) excluded: Vec<String>,
    /// Kept pictures of the screen by their names.
    pub(super) screens: Vec<(String, Vec<u8>)>,
}

/// What came of a transcript: what is new, what the chat held before, and what was read.
pub(super) struct Stored {
    pub(super) result: ImportResult,
    pub(super) existing: Vec<MessageRecord>,
    pub(super) records: Vec<MessageRecord>,
}

/// Take a transcript into the backup, or nothing of a chat that is not to be backed up: messages that are not there are added, those that are get
/// one reading more.
pub(super) fn store_transcript(
    store: &BackupStore,
    transcript: &Transcript,
    origin: Origin,
) -> Result<Option<Stored>> {
    let read_at = Local::now().fixed_offset();
    let title = origin
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(&transcript.title);
    let own_name = origin.own_name.as_deref();
    let probe = transcript.records("", own_name, origin.clock, read_at, &HashMap::new());
    let ChatMatch {
        chat_id,
        title,
        by_name_only,
    } = store.match_chat(title, &probe)?;
    if origin.excluded.contains(&title) {
        return Ok(None);
    }
    let screens = if origin.screens.is_empty() {
        HashMap::new()
    } else {
        let run = format!(
            "{}-{}",
            read_at.format("%Y%m%d-%H%M%S"),
            transcript.read_by().method.as_str()
        );
        store.store_screens(&chat_id, &run, origin.screens)?
    };
    let records = transcript.records(&chat_id, own_name, origin.clock, read_at, &screens);
    let mut members: BTreeMap<&str, &Sender> = BTreeMap::new();
    for record in &records {
        if record.msg_type != MessageType::System && record.sender_is_told() {
            members.insert(&record.sender.display_name, &record.sender);
        }
    }
    let kind = transcript
        .chat_kind
        .as_deref()
        .or(transcript.kind.as_deref());
    let chat = ChatInfo {
        more: Default::default(),
        chat_id: chat_id.clone(),
        title,
        is_group: matches!(kind, Some("group" | "community")) || members.len() > 2,
        members: members.into_values().cloned().collect(),
        line_room_mid: None,
        previous_titles: Vec::new(),
    };
    let existing = store.read_messages_jsonl_on_disk(&chat_id)?;
    let mut result = store.ingest_history_backfill(chat, records.clone())?.result;
    if let Some(mut run) = transcript
        .run(&records, read_at, origin.clock, origin.just_read)
        .filter(|_| result.left_out_count == 0)
    {
        run.by_name_only = by_name_only;
        result.coverage = store.record_reading_run(&chat_id, run)?;
    }
    Ok(Some(Stored {
        result,
        existing,
        records,
    }))
}

/// What files that are only the small picture of a photo are called in the backup, so that the
/// photo itself can take their place when a later backup brings it.
const PREVIEW_PREFIX: &str = "preview-";

/// What the reader writes for several photos sent at once: one message on a phone's screen, kept
/// as a text until a picture of it comes.
const SEVERAL_PHOTOS: &str = "[照片（多張）]";

fn kind_of(media: &TranscriptMedia) -> Option<MessageType> {
    Some(match media.kind.as_str() {
        "image" => MessageType::Image,
        "video" => MessageType::Video,
        "audio" => MessageType::Audio,
        "file" => MessageType::File,
        "sticker" => MessageType::Sticker,
        _ => return None,
    })
}

/// A file name of the reader's own folder and nothing else: the reader must not point anywhere
/// else.
pub(super) fn plain_name(name: &str) -> Result<&str> {
    if Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .as_deref()
        != Some(name)
    {
        bail!("the reader named a file outside its folder");
    }
    Ok(name)
}

/// Which stored message each file of a transcript belongs to. A transcript tells the minute a
/// message was sent and what kind it is; where several of a kind share a minute they are taken
/// in order, and only if the backup holds exactly as many, so that no file lands on the wrong
/// message.
fn media_targets(
    transcript: &Transcript,
    stored: &[glb_model::MessageRecord],
) -> Vec<(usize, String, u64)> {
    type Minute = (chrono::NaiveDate, String, &'static str);
    let mut in_backup: HashMap<Minute, Vec<&glb_model::MessageRecord>> = HashMap::new();
    for record in stored
        .iter()
        .filter(|r| r.deleted_at.is_none() && !r.unsent)
    {
        let at = record.timestamp.naive_local();
        let kind = if record.text.as_deref() == Some(SEVERAL_PHOTOS) {
            SEVERAL_PHOTOS
        } else {
            record.msg_type.as_str()
        };
        in_backup
            .entry((at.date(), at.format("%H:%M").to_string(), kind))
            .or_default()
            .push(record);
    }
    for records in in_backup.values_mut() {
        records.sort_by_key(|r| r.seq);
    }
    let mut read: HashMap<Minute, Vec<usize>> = HashMap::new();
    for (index, line) in transcript.lines.iter().enumerate() {
        // Lines without a file count too: they hold their place among the others.
        let kind = line
            .media
            .as_ref()
            .and_then(kind_of)
            .or_else(|| MessageType::from_placeholder(&line.text))
            .or_else(|| line.text.starts_with("[檔案]").then_some(MessageType::File));
        let kind = if line.text == SEVERAL_PHOTOS {
            Some(SEVERAL_PHOTOS)
        } else {
            kind.map(|kind| kind.as_str())
        };
        if let Some(kind) = kind {
            let Some(time) = line.time.clone() else {
                continue;
            };
            read.entry((line.date, time, kind)).or_default().push(index);
        }
    }
    let mut targets = Vec::new();
    for (minute, lines) in read {
        let Some(records) = in_backup.get(&minute).filter(|r| r.len() == lines.len()) else {
            continue;
        };
        for (line, record) in lines.into_iter().zip(records) {
            let Some(media) = &transcript.lines[line].media else {
                continue;
            };
            // What the backup already holds stays, except a small picture when the photo
            // itself has come.
            let replaceable = record.media.as_ref().is_none_or(|held| {
                !media.preview
                    && Path::new(&held.path)
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(PREVIEW_PREFIX))
            });
            if replaceable {
                targets.push((line, record.id.clone(), record.seq));
            }
        }
    }
    // A chat saved on a computer has a file as a message that is the file's name, which the
    // backup holds as text. Such a file belongs to the message of its minute that says its
    // name; as above, only where as many say it as files were read.
    let placed: std::collections::HashSet<usize> = targets.iter().map(|target| target.0).collect();
    let mut named: HashMap<(chrono::NaiveDate, String, String), Vec<usize>> = HashMap::new();
    for (index, line) in transcript.lines.iter().enumerate() {
        let name = line
            .media
            .as_ref()
            .filter(|media| media.kind == "file")
            .and_then(|media| media.name.as_deref())
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let Some(name) = name.filter(|_| !placed.contains(&index))
            && let Some(time) = line.time.clone()
        {
            named
                .entry((line.date, time, name.to_string()))
                .or_default()
                .push(index);
        }
    }
    for ((date, time, name), lines) in named {
        let mut records: Vec<&glb_model::MessageRecord> = stored
            .iter()
            .filter(|record| record.deleted_at.is_none() && !record.unsent)
            .filter(|record| {
                let at = record.timestamp.naive_local();
                at.date() == date && at.format("%H:%M").to_string() == time
            })
            .filter(|record| {
                record.text.as_deref().is_some_and(|text| {
                    let text = text.trim();
                    text == name
                        || text
                            .strip_suffix(name.as_str())
                            .is_some_and(|before| before.ends_with([' ', '\t']))
                })
            })
            .collect();
        records.sort_by_key(|record| record.seq);
        if records.len() != lines.len() {
            continue;
        }
        for (line, record) in lines.into_iter().zip(records) {
            if record.media.is_none() {
                targets.push((line, record.id.clone(), record.seq));
            }
        }
    }
    targets.sort();
    targets
}

/// Put the files the reader brought with a transcript onto the messages they belong to.
async fn attach_media(
    state: &AppState,
    folders: Folders<'_>,
    chat_id: &str,
    transcript: &Transcript,
) -> Result<usize> {
    if transcript.lines.iter().all(|line| line.media.is_none()) {
        return Ok(0);
    }
    let id = chat_id.to_string();
    let stored = state
        .with_store(move |store| store.read_messages_jsonl_on_disk(&id))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut uploads = Vec::new();
    let mut kept_files = Vec::new();
    for (line, target_id, seq) in media_targets(transcript, &stored) {
        let media = transcript.lines[line]
            .media
            .as_ref()
            .expect("chosen for it");
        let file = plain_name(&media.file)?;
        // What LINE saved itself is in the folder where it stays, the rest with the transcripts.
        let mut from_kept = None;
        if let Some(kept) = folders.kept
            && let Ok(bytes) = tokio::fs::read(kept.join(file)).await
        {
            from_kept = Some((kept.join(file), bytes));
        }
        let (kept_as, bytes) = match from_kept {
            Some((path, bytes)) => (Some(path), bytes),
            None => match tokio::fs::read(folders.out.join(file)).await {
                Ok(bytes) => (None, bytes),
                Err(_) => continue,
            },
        };
        kept_files.push(kept_as);
        let name = media
            .name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("line-{}", media.kind));
        uploads.push(MediaUpload {
            target_id: Some(target_id),
            target_seq: Some(seq),
            filename: if media.preview {
                format!("{PREVIEW_PREFIX}{name}")
            } else {
                name
            },
            mime: None,
            bytes,
        });
    }
    if uploads.is_empty() {
        return Ok(0);
    }
    let id = chat_id.to_string();
    let results = state
        .with_store(move |store| store.attach_media_files(&id, uploads))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    // What LINE saved stays where LINE says it is, as a second name of the backup's own file
    // rather than a second copy.
    for (kept, result) in kept_files.iter().zip(&results) {
        if let (Some(kept), Ok(record)) = (kept, result)
            && let Some(media) = &record.media
            && let Some(stored) = state.store().resolve_media_file(chat_id, &media.path)
        {
            same_file(&stored, kept);
        }
    }
    Ok(results.iter().filter(|r| r.is_ok()).count())
}

/// The folders of one run of the reader.
#[derive(Clone, Copy)]
pub(super) struct Folders<'a> {
    /// Which LINE is read.
    pub(super) device: LineAppDevice,
    /// Where the transcripts go, and whatever is only there for the run.
    pub(super) out: &'a Path,
    /// Where the files LINE saves itself stay, if anywhere.
    pub(super) kept: Option<&'a Path>,
}

/// Make `kept` another name of the file `stored` instead of a copy of it, where the disk can do
/// that. Where it cannot, the copy stays as it is.
fn same_file(stored: &Path, kept: &Path) {
    let link = kept.with_extension("glb-link");
    let _ = std::fs::remove_file(&link);
    if std::fs::hard_link(stored, &link).is_ok() && std::fs::rename(&link, kept).is_err() {
        let _ = std::fs::remove_file(&link);
    }
}

/// What one chat of the reader added to the backup.
#[derive(Default)]
pub(super) struct Taken {
    pub(super) messages: usize,
    pub(super) files: usize,
    /// Messages that fit nowhere into the chat and were not stored.
    pub(super) left_out: usize,
    /// The chat was read back to where it was read before, and none of that is in the backup.
    pub(super) not_met: bool,
    /// The chat of the backup it went to.
    pub(super) chat_id: Option<String>,
}

/// The pictures of the screen that the lines of a transcript name, from its folder.
async fn read_screens(out: &Path, transcript: &Transcript) -> Result<Vec<(String, Vec<u8>)>> {
    let Some(folder) = &transcript.screens else {
        return Ok(Vec::new());
    };
    let folder = out.join(plain_name(folder)?);
    let names: HashSet<&String> = transcript.lines.iter().flat_map(|l| &l.screens).collect();
    let mut screens = Vec::new();
    for name in names {
        if let Ok(bytes) = tokio::fs::read(folder.join(plain_name(name)?)).await {
            screens.push((name.clone(), bytes));
        }
    }
    Ok(screens)
}

pub(super) async fn take_in(
    state: &AppState,
    folders: Folders<'_>,
    event: &Event,
    own_name: Option<&str>,
    latest: &mut Option<(String, String)>,
) -> Result<Taken> {
    let name = plain_name(event.file.as_deref().context("the reader named no file")?)?;
    let path = folders.out.join(name);
    let bytes = tokio::fs::read(&path).await?;
    let _ = tokio::fs::remove_file(&path).await;
    let own_name = own_name.map(str::to_string);
    // Chats that share a name in LINE are left out here: the reader cannot tell them apart.
    let excluded = state.collector().status().config.excluded_chat_titles;
    let title_of = |title: &str| event.title.clone().unwrap_or_else(|| title.to_string());
    match event.kind.as_str() {
        "line-export" => {
            let result = take_transcript(
                state,
                ImportTxtRequest {
                    content: String::from_utf8_lossy(&bytes).to_string(),
                    filename: None,
                    chat_title: event.title.clone(),
                    utc_offset_minutes: event.utc_offset,
                    read_on: match folders.device {
                        LineAppDevice::Android => Some(ReadingPlatform::Android),
                        LineAppDevice::Computer => ReadingPlatform::this_computer(),
                    },
                },
                excluded,
            )
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            let Some(result) = result else {
                return Ok(Taken::default());
            };
            *latest = Some((title_of(&result.chat_title), result.chat_id));
            Ok(Taken {
                messages: result.appended_count,
                left_out: result.left_out_count,
                ..Taken::default()
            })
        }
        "transcript" => {
            let transcript: Transcript = serde_json::from_slice(&bytes)?;
            let screens = read_screens(folders.out, &transcript).await?;
            let origin = Origin {
                own_name,
                title: None,
                clock: event
                    .utc_offset
                    .and_then(|minutes| FixedOffset::east_opt(minutes * 60)),
                just_read: true,
                excluded,
                screens,
            };
            let collector = state.collector();
            let (stored, transcript) = state
                .with_store(move |store| {
                    let stored = store_transcript(store, &transcript, origin)?;
                    if let Some(stored) = &stored {
                        collector.resolve_history_gaps_verified(
                            &stored.result.chat_id,
                            &stored.existing,
                            &stored.records,
                        );
                    }
                    Ok((stored, transcript))
                })
                .await
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            let Some(Stored { result, .. }) = stored else {
                return Ok(Taken::default());
            };
            *latest = Some((title_of(&transcript.title), result.chat_id.clone()));
            // A file that does not find its message is no reason to call the chat failed.
            let files = match attach_media(state, folders, &result.chat_id, &transcript).await {
                Ok(attached) => attached,
                Err(error) => {
                    tracing::warn!("Files of a chat from the LINE app were not stored: {error:#}");
                    0
                }
            };
            Ok(Taken {
                messages: result.appended_count,
                files,
                left_out: result.left_out_count,
                not_met: transcript.ended.as_deref() == Some("since")
                    && result.duplicate_count == 0,
                chat_id: Some(result.chat_id),
            })
        }
        // Pictures of the photos of the chat that was handed over just before: nothing to
        // take in, only files for messages that are there already.
        "pictures" => {
            let transcript: Transcript = serde_json::from_slice(&bytes)?;
            let chat_id = latest
                .as_ref()
                .filter(|(title, _)| *title == transcript.title)
                .map(|(_, chat_id)| chat_id.clone())
                .context("pictures came without the chat they belong to")?;
            let files = attach_media(state, folders, &chat_id, &transcript).await?;
            Ok(Taken {
                files,
                ..Taken::default()
            })
        }
        other => bail!("the reader handed over something unknown: {other}"),
    }
}

/// Thumbnails LINE keeps as files of a chat that was handed over before. Those of no message
/// that was read go into an album: nothing tells their message, or their day.
#[derive(Deserialize)]
struct Thumbnails {
    #[serde(default)]
    files: Vec<ThumbnailFile>,
}

#[derive(Deserialize)]
struct ThumbnailFile {
    file: String,
    /// The photo or video itself, where LINE has that, too.
    #[serde(default)]
    itself: Option<String>,
    #[serde(default)]
    of_message: bool,
    #[serde(default)]
    mark: String,
}

/// So much is held in memory at once, or one file if that is larger.
const AT_ONCE: usize = 64 << 20;

/// Returns how many are new in the backup. Once they are in it, `taken` says so, by which the
/// reader does not bring them again.
pub(super) async fn take_thumbnails(
    state: &AppState,
    out: &Path,
    event: &Event,
    chat_id: &str,
    taken: &Path,
) -> Result<usize> {
    let name = plain_name(event.file.as_deref().context("the reader named no file")?)?;
    let told: Thumbnails = serde_json::from_slice(&tokio::fs::read(out.join(name)).await?)?;
    let mut new = 0;
    let mut rest = told.files.into_iter().peekable();
    while rest.peek().is_some() {
        let (mut files, mut of_messages, mut marks) = (Vec::new(), Vec::new(), String::new());
        let mut held = 0;
        while held < AT_ONCE {
            let Some(one) = rest.next() else { break };
            let Some(small) = read_and_remove(&out.join(plain_name(&one.file)?)).await else {
                continue;
            };
            let itself = match &one.itself {
                Some(file) => read_and_remove(&out.join(plain_name(file)?)).await,
                None => None,
            };
            held += small.len() + itself.as_ref().map_or(0, Vec::len);
            if one.of_message {
                of_messages.push(small);
            } else {
                files.push(LeftFile {
                    file: KeepsakeFile {
                        filename: one.file,
                        bytes: small,
                    },
                    itself: itself.map(|bytes| KeepsakeFile {
                        filename: one.itself.unwrap_or_default(),
                        bytes,
                    }),
                });
            }
            if !one.mark.is_empty() {
                marks.push_str(&one.mark);
                marks.push('\n');
            }
        }
        let id = chat_id.to_string();
        let now = Local::now().fixed_offset();
        new += state
            .with_store(move |store| store.keep_thumbnails(&id, files, &of_messages, now))
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let mut list = (tokio::fs::OpenOptions::new().create(true).append(true))
            .open(taken)
            .await?;
        list.write_all(marks.as_bytes()).await?;
        list.flush().await?;
    }
    Ok(new)
}

/// An album, or notes, of a chat that was handed over before.
#[derive(Deserialize)]
struct Keepsaken {
    #[serde(default)]
    album: Option<AlbumTold>,
    #[serde(default)]
    notes: Vec<NoteTold>,
    /// That the albums and notes of the chat were all gone through.
    #[serde(default)]
    mark: Option<String>,
}

#[derive(Deserialize)]
struct AlbumTold {
    name: String,
    #[serde(default)]
    told: Option<usize>,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    mark: String,
}

#[derive(Deserialize)]
struct NoteTold {
    author: String,
    at: DateTime<FixedOffset>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    comments: Vec<NoteComment>,
    #[serde(default)]
    mark: String,
}

/// Returns how many photos and videos came with them. Once they are in the backup, `taken` says
/// so, by which the reader passes over them from then on.
pub(super) async fn take_keepsakes(
    state: &AppState,
    out: &Path,
    event: &Event,
    chat_id: &str,
    taken: &Path,
) -> Result<usize> {
    let name = plain_name(event.file.as_deref().context("the reader named no file")?)?;
    let told: Keepsaken = serde_json::from_slice(&tokio::fs::read(out.join(name)).await?)?;
    let mut marks: Vec<String> = Vec::new();
    let mut came = 0;
    if let Some(album) = told.album {
        // A file that is not there makes the album one of which not all is known.
        let mut all = album.all;
        let mut lost = false;
        let mut before: Vec<String> = Vec::new();
        let mut rest = album.files.into_iter().peekable();
        loop {
            let (mut files, mut held) = (Vec::new(), 0);
            while held < AT_ONCE {
                let Some(filename) = rest.next() else { break };
                match read_and_remove(&out.join(plain_name(&filename)?)).await {
                    Some(bytes) if !bytes.is_empty() => {
                        held += bytes.len();
                        files.push(KeepsakeFile { filename, bytes });
                    }
                    _ => (all, lost) = (false, true),
                }
            }
            let last = rest.peek().is_none();
            came += files.len();
            let sums: Vec<String> = (files.iter())
                .map(|file| format!("{:x}", Sha256::digest(&file.bytes)))
                .collect();
            let read = AlbumRead {
                name: album.name.clone(),
                files,
                told: album.told,
                all: all && last,
                before: before.clone(),
            };
            before.extend(sums);
            let (id, now) = (chat_id.to_string(), Local::now().fixed_offset());
            state
                .with_store(move |store| store.keep_album(&id, read, now).map(|_| ()))
                .await
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            if last {
                break;
            }
        }
        if !lost {
            marks.push(album.mark);
        }
    }
    for note in told.notes {
        let (mut files, mut lost) = (Vec::new(), false);
        for filename in note.files {
            match read_and_remove(&out.join(plain_name(&filename)?)).await {
                Some(bytes) if !bytes.is_empty() => files.push(KeepsakeFile { filename, bytes }),
                _ => lost = true,
            }
        }
        came += files.len();
        let read = NoteRead {
            author: note.author,
            at: note.at,
            text: note.text,
            files,
            comments: note.comments,
        };
        let (id, now) = (chat_id.to_string(), Local::now().fixed_offset());
        state
            .with_store(move |store| store.keep_notes(&id, vec![read], now).map(|_| ()))
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        if !lost {
            marks.push(note.mark);
        }
    }
    marks.extend(told.mark);
    let marks: String = (marks.iter().filter(|mark| !mark.is_empty()))
        .map(|mark| format!("{mark}\n"))
        .collect();
    let mut list = (tokio::fs::OpenOptions::new().create(true).append(true))
        .open(taken)
        .await?;
    list.write_all(marks.as_bytes()).await?;
    list.flush().await?;
    Ok(came)
}

async fn read_and_remove(path: &Path) -> Option<Vec<u8>> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let _ = tokio::fs::remove_file(path).await;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_file_becomes_a_second_name_of_the_stored_one() {
        let folder = tempfile::tempdir().unwrap();
        let stored = folder.path().join("stored.jpg");
        let kept = folder.path().join("media-0001-000.jpg");
        std::fs::write(&stored, b"photo").unwrap();
        std::fs::write(&kept, b"photo").unwrap();
        same_file(&stored, &kept);
        assert_eq!(std::fs::read(&kept).unwrap(), b"photo");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(
                std::fs::metadata(&stored).unwrap().ino(),
                std::fs::metadata(&kept).unwrap().ino()
            );
        }
        // Without the stored file the kept one stays as it is.
        std::fs::remove_file(&stored).unwrap();
        same_file(&stored, &kept);
        assert_eq!(std::fs::read(&kept).unwrap(), b"photo");
    }

    #[test]
    fn a_file_goes_to_the_message_it_came_with() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let line = |time: &str, text: &str, file: Option<(&str, bool)>| TranscriptLine {
            date: day,
            time: Some(time.to_string()),
            sender: Some("Alice".to_string()),
            text: text.to_string(),
            media: file.map(|(file, preview)| TranscriptMedia {
                file: file.to_string(),
                kind: "image".to_string(),
                name: None,
                preview,
            }),
            ..Default::default()
        };
        let transcript = Transcript {
            title: "讀書會".to_string(),
            lines: vec![
                line("09:05", "早", None),
                // Two photos in one minute: the device holds only the second.
                line("09:06", "[照片]", None),
                line("09:06", "[照片]", Some(("media-000001", true))),
                line("09:07", "[照片]", Some(("media-000002", false))),
            ],
            ..Default::default()
        };
        let clock = FixedOffset::east_opt(0);
        let mut stored = transcript.records(
            "c",
            None,
            clock,
            Local::now().fixed_offset(),
            &HashMap::new(),
        );
        for (seq, record) in stored.iter_mut().enumerate() {
            record.seq = seq as u64 + 1;
            record.id = format!("m{}", seq + 1);
        }
        let targets = media_targets(&transcript, &stored);
        assert_eq!(
            targets,
            [(2, "m3".to_string(), 3), (3, "m4".to_string(), 4)]
        );

        // What the backup holds stays, except a small picture when the photo itself comes.
        let held = |name: &str| {
            Some(glb_model::MediaAttachment {
                more: Default::default(),
                path: format!("media/{name}"),
                mime: None,
                size: None,
                sha256: None,
            })
        };
        stored[2].media = held("preview-line-image.jpg");
        stored[3].media = held("preview-line-image-2.jpg");
        assert_eq!(
            media_targets(&transcript, &stored),
            [(3, "m4".to_string(), 4)]
        );
        stored[3].media = held("photo.jpg");
        assert!(media_targets(&transcript, &stored).is_empty());

        // One photo fewer in the backup than was read: nothing is guessed.
        stored.remove(1);
        stored[2].media = None;
        assert_eq!(
            media_targets(&transcript, &stored),
            [(3, "m4".to_string(), 4)]
        );
    }

    #[test]
    fn a_picture_of_several_photos_goes_to_the_message_that_stands_for_them() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        let line = |text: &str, file: Option<&str>| TranscriptLine {
            date: day,
            time: Some("14:23".to_string()),
            sender: Some("Amy".to_string()),
            text: text.to_string(),
            media: file.map(|file| TranscriptMedia {
                file: file.to_string(),
                kind: "image".to_string(),
                name: None,
                preview: true,
            }),
            ..Default::default()
        };
        let transcript = Transcript {
            title: "Amy".to_string(),
            lines: vec![
                line("[照片]", Some("one.png")),
                line(SEVERAL_PHOTOS, Some("several.png")),
            ],
            ..Default::default()
        };
        let now = Local::now().fixed_offset();
        let clock = FixedOffset::east_opt(0);
        let mut stored = transcript.records("c", None, clock, now, &HashMap::new());
        for (seq, record) in stored.iter_mut().enumerate() {
            record.seq = seq as u64 + 1;
            record.id = format!("m{}", seq + 1);
        }
        let both = [(0, "m1".to_string(), 1), (1, "m2".to_string(), 2)];
        assert_eq!(media_targets(&transcript, &stored), both);
        // Once it has its picture the backup calls it a photo.
        stored[1].msg_type = MessageType::Image;
        assert_eq!(media_targets(&transcript, &stored), both);
    }

    #[test]
    fn a_sticker_goes_to_the_sticker_of_its_minute() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        let line = |text: &str, kind: Option<&str>| TranscriptLine {
            date: day,
            time: Some("14:23".to_string()),
            sender: Some("Amy".to_string()),
            text: text.to_string(),
            media: kind.map(|kind| TranscriptMedia {
                file: "chat-0001-small-00001.png".to_string(),
                kind: kind.to_string(),
                name: None,
                preview: true,
            }),
            ..Default::default()
        };
        let transcript = Transcript {
            title: "Amy".to_string(),
            lines: vec![
                line("[照片]", None),
                line("[貼圖]", Some("sticker")),
                line("好", None),
            ],
            ..Default::default()
        };
        let now = Local::now().fixed_offset();
        let clock = FixedOffset::east_opt(0);
        let mut stored = transcript.records("c", None, clock, now, &HashMap::new());
        for (seq, record) in stored.iter_mut().enumerate() {
            record.seq = seq as u64 + 1;
            record.id = format!("m{}", seq + 1);
        }
        assert_eq!(
            media_targets(&transcript, &stored),
            [(1, "m2".to_string(), 2)]
        );
    }

    #[test]
    fn a_file_goes_to_the_message_that_says_its_name() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        let file = |time: &str, name: &str| TranscriptLine {
            date: day,
            time: Some(time.to_string()),
            sender: Some(String::new()),
            text: format!("[檔案] {name}"),
            media: Some(TranscriptMedia {
                file: "media-0001-000.pdf".to_string(),
                kind: "file".to_string(),
                name: Some(name.to_string()),
                preview: false,
            }),
            ..Default::default()
        };
        let transcript = Transcript {
            title: "Amy".to_string(),
            lines: vec![file("14:23", "a report.pdf"), file("14:30", "gone.pdf")],
            ..Default::default()
        };
        // What LINE for a computer saves of the chat: the file is a message of its name.
        let text = "[LINE] Amy的聊天記錄\n\n2026/12/18\n14:22\tAmy\tsee this\n\
                    14:23\tAmy\ta report.pdf\n14:23\tAmy\tnot a report.pdf at all\n";
        let options = glb_collector_txt::ParseOptions {
            tz_offset: FixedOffset::east_opt(0),
            ..Default::default()
        };
        let mut stored = glb_collector_txt::parse_line_txt(text, None, &options)
            .unwrap()
            .messages;
        for (seq, record) in stored.iter_mut().enumerate() {
            record.seq = seq as u64 + 1;
            record.id = format!("m{}", seq + 1);
        }
        // Only the message that is the name; a file no message names goes nowhere.
        assert_eq!(
            media_targets(&transcript, &stored),
            [(0, "m2".to_string(), 2)]
        );
    }

    fn example() -> Transcript {
        Transcript::parse(
            r#"{"format":"aletsch-transcript/2","source":"line-android-app","title":"週末爬山小隊",
            "reached_start":false,"ended":"time","read_back_to":"2026-03-13","gaps":2,
            "a_field_of_a_later_version":1,
            "lines":[
            {"date":"2026-03-13","time":"21:04","sender":"小安","text":"明天七點在捷運站集合可以嗎","seen":100},
            {"date":"2026-03-13","time":"21:05","sender":"","text":"我負責買早餐","seen":96},
            {"date":"2026-03-14","text":"小安已收回訊息"},
            {"date":"2026-03-14","time":"07:01","sender":"小安","text":"[照片]","gap_before":true},
            {"date":"2026-03-14","time":"07:02","sender_unknown":true,"text":"好"},
            {"date":"2026-03-14","time":"07:03","sender":"阿哲","text":"","kind":"media"},
            {"date":"2026-03-14","text":"阿哲加入聊天"}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn what_a_transcript_does_not_tell_is_not_made_up() {
        let transcript = example();
        let clock = FixedOffset::east_opt(8 * 3600);
        let now = Local::now().fixed_offset();
        let records = transcript.records("c", None, clock, now, &HashMap::new());
        let source = records[0].readings[0].source;
        assert_eq!(source.method, ReadingMethod::UiTree);
        assert_eq!(source.platform, Some(ReadingPlatform::Android));
        assert_eq!(records[1].sender.display_name, "本人");
        assert_eq!(records[1].readings[0].certainty, Some(96));
        // A notice has no time; it is put where it stands, and said to have none.
        assert_eq!(records[2].msg_type, MessageType::System);
        assert!(!records[2].time_is_told());
        assert_eq!(
            records[2].timestamp.to_rfc3339(),
            "2026-03-14T00:00:00+08:00"
        );
        assert_eq!(records[6].timestamp, records[5].timestamp);
        assert!(!records[4].sender_is_told() && records[4].time_is_told());
        assert_eq!(records[5].msg_type, MessageType::Unknown);
        assert_eq!(records[5].readings[0].untold, [Untold::Kind]);

        let run = transcript.run(&records, now, clock, false).unwrap();
        assert_eq!(run.reached_start, Some(false));
        assert_eq!((run.gaps.len(), run.gaps_elsewhere), (1, 1));
        assert_eq!(run.to, records[6].timestamp);
        // The same reading twice names its messages the same.
        let again = transcript.records("c", None, clock, now, &HashMap::new());
        assert_eq!(records[3].id, again[3].id);
    }

    #[test]
    fn words_that_stand_for_something_unknown_are_no_text() {
        let lines = r#""lines":[
            {"date":"2026-03-13","time":"21:04","sender":"小安","text":"[照片、貼圖或檔案]"},
            {"date":"2026-03-13","time":"21:05","sender":"小安","text":""},
            {"date":"2026-03-13","time":"21:06","sender":"小安","text":"好\ufffc"},
            {"date":"2026-03-13","time":"21:06","text":"阿哲加入聊天"}]}"#;
        let read = |format: &str| {
            Transcript::parse(&format!(r#"{{"format":"{format}","title":"a",{lines}"#))
                .unwrap()
                .records(
                    "c",
                    None,
                    None,
                    Local::now().fixed_offset(),
                    &HashMap::new(),
                )
        };
        let records = read("aletsch-transcript/2");
        for record in &records[..2] {
            assert_eq!(record.msg_type, MessageType::Unknown);
            assert_eq!(record.readings[0].untold, [Untold::Kind]);
        }
        assert_eq!(records[2].text.as_deref(), Some("好(emoji)"));
        assert!(records[3].time_is_told());
        // The first form gave a notice the time of the line before it.
        assert!(!read("aletsch-transcript/1")[3].time_is_told());
    }

    #[test]
    fn a_file_that_is_no_transcript_is_refused() {
        assert!(Transcript::is_one("\u{feff} {\"a\":1}"));
        assert!(!Transcript::is_one("[LINE] A的聊天記錄"));
        assert!(Transcript::parse("{\"title\":\"a\",\"lines\":[]}").is_err());
        assert!(
            Transcript::parse("{\"format\":\"other/1\",\"title\":\"a\",\"lines\":[]}").is_err()
        );
    }
}
