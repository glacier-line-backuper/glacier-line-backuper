//! Backups from the LINE app that is signed in on this device.
//!
//! The chats are read by a program of its own, `glb-line-reader`, that is started here and hands
//! over one file per chat. What it hands over goes the same way as a file the user imports, so
//! the same messages are recognised whichever way they came.

use super::chats::{ImportTxtRequest, import_transcript};
use crate::AppState;
use crate::error::ApiError;
use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::State;
use chrono::{DateTime, FixedOffset, Local};
use glb_model::{BackupSource, CollectorConfig, LineAppDevice, MessageType};
use glb_store::MediaUpload;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

const READER_NAME: &str = if cfg!(windows) {
    "glb-line-reader.exe"
} else {
    "glb-line-reader"
};

/// What one run of the reader brought.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Run {
    pub started_at: Option<DateTime<FixedOffset>>,
    pub finished_at: Option<DateTime<FixedOffset>>,
    pub chats: usize,
    /// How many chats this run is to read, where the reader can tell; 0 where it cannot.
    pub total: usize,
    pub messages_added: usize,
    /// Photos, videos, voice messages and files that came with the messages.
    pub files_added: usize,
    /// Chats that were read but could not be taken in.
    pub failed_chats: usize,
    /// Chats the reader itself could not read, or left out on purpose, and said so.
    pub chats_not_read: usize,
    /// Chats left alone because opening them would mark their messages as read.
    pub chats_unread: usize,
    /// The run ended early because LINE's memory was nearly used up.
    pub line_was_full: bool,
    pub error: Option<String>,
    /// The way of reading the reader ended up using (`files`, `export`, `screen`, `ocr`).
    pub method: Option<String>,
    /// What the reader said on the way, such as why the first way of reading did not work.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Status {
    /// Whether the reader program is there to be started.
    pub available: bool,
    pub running: bool,
    /// Whether the run in progress stands still because the user asked for a pause.
    pub paused: bool,
    /// The run in progress, or the last one.
    pub run: Option<Run>,
    /// When the last run that ended without an error ended.
    pub last_success: Option<DateTime<FixedOffset>>,
}

/// The state of backups from the LINE app, shared by the API and the schedule.
#[derive(Default)]
pub(crate) struct LineApp {
    status: Mutex<Status>,
    /// Takes what the running reader is told: `pause`, `resume`, `stop`.
    commands: Mutex<Option<tokio::sync::mpsc::UnboundedSender<&'static str>>>,
    /// The user asked the run to stop: the devices still to come are left out too.
    stopped: std::sync::atomic::AtomicBool,
    /// The user asked for the run to be begun anew: the reader is ended where it stands, and a
    /// new run follows it.
    again: std::sync::atomic::AtomicBool,
    /// Wakes the run when `again` was set.
    wake: tokio::sync::Notify,
}

impl LineApp {
    fn lock(&self) -> std::sync::MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tell the running reader something. Whether there is one to tell.
    fn tell(&self, command: &'static str) -> bool {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|commands| commands.send(command).is_ok())
    }

    pub(crate) fn snapshot(&self) -> Status {
        let mut status = self.lock().clone();
        status.available = reader_path().is_some();
        status
    }
}

/// The reader program: named by `GLB_LINE_READER`, or next to this program.
fn reader_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GLB_LINE_READER").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    [
        folder.join(READER_NAME),
        // Inside a macOS app bundle.
        folder.join("../Resources").join(READER_NAME),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// One line of what the reader reports while it runs.
#[derive(Deserialize)]
struct Event {
    event: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    title: Option<String>,
    /// With `started`: the way of reading that is being used.
    #[serde(default)]
    method: Option<String>,
    /// With `note`: what the reader has to say, such as why a way of reading did not work.
    #[serde(default)]
    text: Option<String>,
    /// With `progress`: how many chats there are to read.
    #[serde(default)]
    total: usize,
    /// With `chat`: how many minutes the clock of the device the chat was read on is ahead of
    /// world time, where that is not this computer.
    #[serde(default)]
    utc_offset: Option<i32>,
    /// With `finished`: how many chats were left alone because they may have unread messages.
    #[serde(default)]
    left_unread: usize,
    /// With `finished`: the run ended early because LINE's memory was nearly used up.
    #[serde(default)]
    line_is_full: bool,
}

/// A chat the reader read off the screen itself.
#[derive(Deserialize)]
struct Transcript {
    title: String,
    /// The name of the signed-in user, where the reader could tell it.
    #[serde(default)]
    own_name: Option<String>,
    lines: Vec<TranscriptLine>,
}

#[derive(Deserialize)]
struct TranscriptLine {
    date: chrono::NaiveDate,
    time: String,
    sender: Option<String>,
    text: String,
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

/// What files that are only the small picture of a photo are called in the backup, so that the
/// photo itself can take their place when a later backup brings it.
const PREVIEW_PREFIX: &str = "preview-";
/// The folder of a backup where the files LINE for Windows saved itself stay under the names
/// LINE knows them by.
const KEPT_FOLDER: &str = "line-saved";

fn kind_of(media: &TranscriptMedia) -> Option<MessageType> {
    Some(match media.kind.as_str() {
        "image" => MessageType::Image,
        "video" => MessageType::Video,
        "audio" => MessageType::Audio,
        "file" => MessageType::File,
        _ => return None,
    })
}

/// A file name of the reader's own folder and nothing else: the reader must not point anywhere
/// else.
fn plain_name(name: &str) -> Result<&str> {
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
        in_backup
            .entry((
                at.date(),
                at.format("%H:%M").to_string(),
                record.msg_type.as_str(),
            ))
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
        if let Some(kind) = kind {
            read.entry((line.date, line.time.clone(), kind.as_str()))
                .or_default()
                .push(index);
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
        if let Some(name) = name.filter(|_| !placed.contains(&index)) {
            named
                .entry((line.date, line.time.clone(), name.to_string()))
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
struct Folders<'a> {
    /// Where the transcripts go, and whatever is only there for the run.
    out: &'a Path,
    /// Where the files LINE saves itself stay, if anywhere.
    kept: Option<&'a Path>,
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

/// Write a transcript the way LINE's phone apps export a chat, which the importer reads.
fn transcript_as_export(transcript: &Transcript, own_name: Option<&str>) -> String {
    // What the user set wins; then what the reader found; then a plain "me".
    let own_name = own_name.or(transcript.own_name.as_deref()).unwrap_or("我");
    let mut out = format!("[LINE] {}的聊天記錄\n", transcript.title);
    let mut day = None;
    for line in &transcript.lines {
        if day != Some(line.date) {
            day = Some(line.date);
            out.push_str(&format!("\n{}\n", line.date.format("%Y/%m/%d")));
        }
        match &line.sender {
            Some(sender) => {
                let sender = if sender.is_empty() {
                    own_name
                } else {
                    sender.as_str()
                };
                out.push_str(&format!("{}\t{}\t{}\n", line.time, sender, line.text));
            }
            None => out.push_str(&format!("{}\t{}\n", line.time, line.text)),
        }
    }
    out
}

/// How much one run is to read.
#[derive(Debug, Clone, Copy, Default)]
struct Limits {
    /// Only chats with messages in the last so many days.
    days: Option<u32>,
    /// Stop after so many chats: a trial run.
    max_chats: Option<usize>,
}

/// The arguments the reader is started with for this configuration.
fn reader_arguments(
    config: &CollectorConfig,
    out: &Path,
    limits: Limits,
    known: Option<&Path>,
    kept: Option<&Path>,
) -> Vec<String> {
    let Limits { days, max_chats } = limits;
    let mut arguments = Vec::new();
    if config.line_app_device == LineAppDevice::Android {
        arguments.push("--android".to_string());
        if let Some(serial) = config
            .line_app_android_serial
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            arguments.extend(["--serial".to_string(), serial.trim().to_string()]);
        }
    }
    arguments.extend([
        "sync".to_string(),
        "--out".to_string(),
        out.to_string_lossy().to_string(),
    ]);
    if let Some(days) = days {
        arguments.extend(["--days".to_string(), days.to_string()]);
    }
    if config.line_app_method != glb_model::LineAppMethod::Auto {
        arguments.extend([
            "--method".to_string(),
            config.line_app_method.as_argument().to_string(),
        ]);
    }
    if !config.select_all_chats {
        for title in &config.selected_chat_titles {
            arguments.extend(["--chat".to_string(), title.clone()]);
        }
    }
    for title in &config.excluded_chat_titles {
        arguments.extend(["--exclude".to_string(), title.clone()]);
    }
    // The reader leaves chats with unread messages alone unless it is told otherwise.
    if !config.preserve_unread_badge {
        arguments.push("--with-unread".to_string());
    }
    if let Some(max) = max_chats {
        arguments.extend(["--max-chats".to_string(), max.to_string()]);
    }
    if let Some(known) = known {
        arguments.extend(["--state".to_string(), known.to_string_lossy().to_string()]);
    }
    if let Some(kept) = kept {
        arguments.extend([
            "--media-dir".to_string(),
            kept.to_string_lossy().to_string(),
        ]);
    }
    arguments
}

async fn take_in(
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
    let mut with_files = None;
    let (content, title) = match event.kind.as_str() {
        "line-export" => (
            String::from_utf8_lossy(&bytes).to_string(),
            event.title.clone(),
        ),
        "transcript" => {
            let transcript: Transcript = serde_json::from_slice(&bytes)?;
            let content = transcript_as_export(&transcript, own_name);
            let title = Some(transcript.title.clone());
            with_files = Some(transcript);
            (content, title)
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
            return Ok(Taken { messages: 0, files });
        }
        other => bail!("the reader handed over something unknown: {other}"),
    };
    let result = import_transcript(
        state,
        ImportTxtRequest {
            content,
            filename: None,
            chat_title: title,
            utc_offset_minutes: event.utc_offset,
        },
    )
    .await
    .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    *latest = Some((
        event
            .title
            .clone()
            .unwrap_or_else(|| result.chat_title.clone()),
        result.chat_id.clone(),
    ));
    let mut files = 0;
    if let Some(transcript) = &with_files {
        // A file that does not find its message is no reason to call the chat failed.
        match attach_media(state, folders, &result.chat_id, transcript).await {
            Ok(attached) => files = attached,
            Err(error) => {
                tracing::warn!("Files of a chat from the LINE app were not stored: {error:#}")
            }
        }
    }
    Ok(Taken {
        messages: result.appended_count,
        files,
    })
}

/// What one chat of the reader added to the backup.
struct Taken {
    messages: usize,
    files: usize,
}

/// Where the reader keeps how far each chat was read: next to the index, not in the backup.
/// Where the files LINE saves itself in this run are to stay: in the backup, in a folder of
/// the run's own. Only for LINE for Windows, which saves each photo once and shows from then
/// on where it went; and not in an encrypted backup, where nothing is to lie about readable.
fn kept_folder(state: &AppState, device: LineAppDevice) -> Option<PathBuf> {
    if !cfg!(windows)
        || device != LineAppDevice::Computer
        || state.store().encryption_status().encrypted
    {
        return None;
    }
    Some(
        state
            .store()
            .backup_dir()
            .join(KEPT_FOLDER)
            .join(Local::now().format("%Y%m%d-%H%M%S").to_string()),
    )
}

fn known_path(state: &AppState, device: LineAppDevice) -> PathBuf {
    state.store().index_path().with_file_name(match device {
        LineAppDevice::Computer => "line-app-known.json",
        LineAppDevice::Android => "line-app-known-android.json",
    })
}

/// Read every LINE app that is set up, one after the other. One that fails does not keep the
/// next from being read; the first failure is what the run reports.
async fn run_reader(state: &AppState, line_app: &LineApp, limits: Limits) -> Result<()> {
    let config = state.collector().status().config;
    let mut failure = None;
    for device in config.line_app_devices_in_use() {
        let mut config = config.clone();
        config.line_app_device = device;
        // A way of reading only a phone has falls back to the best on a computer.
        if device == LineAppDevice::Computer
            && matches!(
                config.line_app_method,
                glb_model::LineAppMethod::Files | glb_model::LineAppMethod::Ocr
            )
        {
            config.line_app_method = glb_model::LineAppMethod::Auto;
        }
        if let Err(error) = run_device(state, line_app, limits, &config).await {
            tracing::warn!("Backup from the LINE app ({device:?}) failed: {error:#}");
            failure.get_or_insert(error);
        }
        if line_app
            .stopped
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            break;
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Run the reader once and take in what it reads. `days` limits it to chats with messages in the
/// last so many days.
async fn run_device(
    state: &AppState,
    line_app: &LineApp,
    limits: Limits,
    config: &CollectorConfig,
) -> Result<()> {
    let reader = reader_path().context(
        "The reader for the LINE app (glb-line-reader) is not installed next to this program",
    )?;
    let device = config.line_app_device;
    let failed_before = line_app
        .lock()
        .run
        .as_ref()
        .map_or(0, |run| run.failed_chats);
    let own_name = config
        .self_display_name
        .clone()
        .filter(|name| !name.trim().is_empty());
    let folder = std::env::temp_dir().join(format!(
        "glb-line-reader-{}-{}",
        std::process::id(),
        Local::now().timestamp_millis()
    ));
    tokio::fs::create_dir_all(&folder).await?;
    let kept = kept_folder(state, device);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
    }

    // Whether everything the reader handed over was taken up, however the reader ended.
    let mut heard_out = false;
    let outcome = async {
        let mut child = tokio::process::Command::new(&reader)
            .args(reader_arguments(
                config,
                &folder,
                limits,
                Some(&known_path(state, device)),
                kept.as_deref(),
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("could not start the reader for the LINE app")?;
        let stdout = child.stdout.take().context("the reader has no output")?;
        // What the user asks of the run (pause, resume, stop) goes to the reader as words.
        let mut stdin = child.stdin.take().context("the reader takes no input")?;
        let (commands, mut asked) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
        *line_app
            .commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(commands);
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Some(command) = asked.recv().await {
                if stdin
                    .write_all(format!("{command}\n").as_bytes())
                    .await
                    .is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let mut stderr = child
            .stderr
            .take()
            .context("the reader has no error output")?;
        let errors = tokio::spawn(async move {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text).await;
            text
        });
        let mut lines = BufReader::new(stdout).lines();
        // The chat taken in last, by its title, with the name the backup knows it by.
        let mut latest: Option<(String, String)> = None;
        loop {
            let line = tokio::select! {
                line = lines.next_line() => line?,
                () = line_app.wake.notified() => {
                    // A wake left over from a run that ended by itself is not for this one.
                    if !line_app.again.load(std::sync::atomic::Ordering::SeqCst) {
                        continue;
                    }
                    // A reader that hangs hears nothing it is told: it is ended.
                    let _ = child.kill().await;
                    bail!("The backup was begun anew");
                }
            };
            let Some(line) = line else {
                heard_out = true;
                break;
            };
            let Ok(event) = serde_json::from_str::<Event>(&line) else {
                continue;
            };
            if event.event != "chat" {
                let mut guard = line_app.lock();
                let status = &mut *guard;
                let run = status.run.get_or_insert_with(Run::default);
                match event.event.as_str() {
                    "progress" => run.total = event.total,
                    "paused" => status.paused = true,
                    "resumed" => status.paused = false,
                    "started" => run.method = event.method,
                    "note" => {
                        tracing::warn!("The reader of the LINE app: {:?}", event.text);
                        run.note = event.text;
                    }
                    "chat_failed" => {
                        // The run goes on, and the next one tries that chat again.
                        run.chats_not_read += 1;
                        tracing::warn!(
                            "A chat was not read ({:?}): {:?}",
                            event.method,
                            event.text
                        );
                        run.note = event.text;
                    }
                    "finished" => {
                        run.chats_unread += event.left_unread;
                        run.line_was_full |= event.line_is_full;
                    }
                    _ => {}
                }
                continue;
            }
            let pictures = event.kind == "pictures";
            let taken = take_in(
                state,
                Folders {
                    out: &folder,
                    kept: kept.as_deref(),
                },
                &event,
                own_name.as_deref(),
                &mut latest,
            )
            .await;
            let mut status = line_app.lock();
            let run = status.run.get_or_insert_with(Run::default);
            match taken {
                Ok(taken) => {
                    // Pictures belong to a chat that was counted already.
                    run.chats += usize::from(!pictures);
                    run.messages_added += taken.messages;
                    run.files_added += taken.files;
                }
                Err(error) => {
                    run.failed_chats += 1;
                    tracing::warn!("A chat from the LINE app could not be taken in: {error:#}");
                }
            }
        }
        let exit = child.wait().await?;
        if !exit.success() {
            let text = errors.await.unwrap_or_default();
            let last = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            bail!("{}", last.strip_prefix("Error: ").unwrap_or(last));
        }
        Ok(())
    }
    .await;
    *line_app
        .commands
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    let _ = tokio::fs::remove_dir_all(&folder).await;
    if let Some(kept) = &kept {
        // Nothing saved: no empty folder is left behind.
        let _ = tokio::fs::remove_dir(kept).await;
    }
    // The reader notes a chat as read once it has handed it over. One that could not be taken
    // in would be left out from now on: rather read every chat again next time. A run that
    // broke off goes on from where it was.
    let failed = line_app
        .lock()
        .run
        .as_ref()
        .is_some_and(|run| run.failed_chats > failed_before);
    if failed || !heard_out {
        let _ = tokio::fs::remove_file(known_path(state, device)).await;
    }
    outcome
}

/// Start a run in the background, unless one is running.
fn start(state: &AppState, limits: Limits) -> bool {
    let line_app = Arc::clone(&state.line_app);
    {
        let mut status = line_app.lock();
        if status.running {
            return false;
        }
        status.running = true;
        status.run = Some(Run {
            started_at: Some(Local::now().fixed_offset()),
            ..Run::default()
        });
    }
    let state = state.clone();
    tokio::spawn(async move {
        let outcome = run_reader(&state, &line_app, limits).await;
        let now = Local::now().fixed_offset();
        let mut status = line_app.lock();
        status.running = false;
        status.paused = false;
        let run = status.run.get_or_insert_with(Run::default);
        run.finished_at = Some(now);
        match outcome {
            Ok(()) => {
                tracing::info!(
                    "Backup from the LINE app: {} chat(s), {} new message(s), {} file(s)",
                    run.chats,
                    run.messages_added,
                    run.files_added
                );
                status.last_success = Some(now);
            }
            Err(error) => {
                tracing::warn!("Backup from the LINE app failed: {error:#}");
                run.error = Some(format!("{error:#}"));
            }
        }
        drop(status);
        if line_app
            .again
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            start(&state, limits);
        }
    });
    true
}

/// How many days back a scheduled run looks: since the last one that worked, with a day to
/// spare; everything the first time.
fn days_since(
    last_success: Option<DateTime<FixedOffset>>,
    now: DateTime<FixedOffset>,
) -> Option<u32> {
    let last = last_success?;
    let days = (now - last).num_days().max(0) + 1;
    Some(u32::try_from(days).unwrap_or(u32::MAX))
}

/// Start a backup from the LINE app whenever the schedule says so and that source is chosen.
pub(crate) async fn schedule(state: AppState) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let config = state.collector().status().config;
        let now = Local::now().fixed_offset();
        if !config.uses(BackupSource::LineApp)
            || !config.schedule_enabled
            || config.paused_until.is_some_and(|until| until > now)
        {
            continue;
        }
        let (due, last_success) = {
            let status = state.line_app.lock();
            let last_try = status
                .run
                .as_ref()
                .and_then(|run| run.finished_at.or(run.started_at));
            let interval = chrono::Duration::minutes(i64::from(config.interval_minutes.max(5)));
            (
                !status.running && last_try.is_none_or(|at| now - at >= interval),
                status.last_success,
            )
        };
        if due && reader_path().is_some() {
            start(
                &state,
                Limits {
                    days: days_since(last_success, now),
                    max_chats: None,
                },
            );
        }
    }
}

pub(crate) async fn status(State(state): State<AppState>) -> Json<Status> {
    Json(state.line_app.snapshot())
}

#[derive(Deserialize, Default)]
pub(crate) struct SyncRequest {
    /// Only chats with messages in the last so many days; all chats if absent.
    #[serde(default)]
    days: Option<u32>,
    /// Read every chat again, also those nothing was written in since they were last read.
    #[serde(default)]
    full: bool,
    /// Stop after so many chats: to try the backup out.
    #[serde(default)]
    max_chats: Option<usize>,
}

pub(crate) async fn sync(
    State(state): State<AppState>,
    Json(req): Json<SyncRequest>,
) -> Result<Json<Status>, ApiError> {
    if reader_path().is_none() {
        return Err(ApiError::from(anyhow::anyhow!(
            "The reader for the LINE app (glb-line-reader) is not installed next to this program"
        ))
        .into_bad_request());
    }
    if req.full && !state.line_app.lock().running {
        for device in [LineAppDevice::Computer, LineAppDevice::Android] {
            let _ = tokio::fs::remove_file(known_path(&state, device)).await;
        }
    }
    start(
        &state,
        Limits {
            days: req.days,
            max_chats: req.max_chats,
        },
    );
    Ok(Json(state.line_app.snapshot()))
}

/// Hold the run back after the chat it is reading: LINE is the user's until it goes on.
pub(crate) async fn pause(State(state): State<AppState>) -> Json<Status> {
    state.line_app.tell("pause");
    Json(state.line_app.snapshot())
}

pub(crate) async fn resume(State(state): State<AppState>) -> Json<Status> {
    state.line_app.tell("resume");
    Json(state.line_app.snapshot())
}

/// Begin the backup anew: a run in progress is ended where it stands, also one that hangs, and
/// a new one is started. What was read stays.
pub(crate) async fn restart(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    if reader_path().is_none() {
        return Err(ApiError::from(anyhow::anyhow!(
            "The reader for the LINE app (glb-line-reader) is not installed next to this program"
        ))
        .into_bad_request());
    }
    let (running, last_success) = {
        let status = state.line_app.lock();
        (status.running, status.last_success)
    };
    if running {
        state
            .line_app
            .again
            .store(true, std::sync::atomic::Ordering::SeqCst);
        state.line_app.wake.notify_one();
    } else {
        start(
            &state,
            Limits {
                days: days_since(last_success, Local::now().fixed_offset()),
                max_chats: None,
            },
        );
    }
    Ok(Json(state.line_app.snapshot()))
}

/// End the run after the chat it is reading; what was read stays.
pub(crate) async fn stop(State(state): State<AppState>) -> Json<Status> {
    if state.line_app.tell("stop") {
        state
            .line_app
            .stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    Json(state.line_app.snapshot())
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
            time: time.to_string(),
            sender: Some("Alice".to_string()),
            text: text.to_string(),
            media: file.map(|(file, preview)| TranscriptMedia {
                file: file.to_string(),
                kind: "image".to_string(),
                name: None,
                preview,
            }),
        };
        let transcript = Transcript {
            title: "讀書會".to_string(),
            own_name: None,
            lines: vec![
                line("09:05", "早", None),
                // Two photos in one minute: the device holds only the second.
                line("09:06", "[照片]", None),
                line("09:06", "[照片]", Some(("media-000001", true))),
                line("09:07", "[照片]", Some(("media-000002", false))),
            ],
        };
        let text = transcript_as_export(&transcript, None);
        let options = glb_collector_txt::ParseOptions {
            tz_offset: FixedOffset::east_opt(0),
            ..Default::default()
        };
        let mut stored = glb_collector_txt::parse_line_txt(&text, None, &options)
            .unwrap()
            .messages;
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
    fn a_file_goes_to_the_message_that_says_its_name() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        let file = |time: &str, name: &str| TranscriptLine {
            date: day,
            time: time.to_string(),
            sender: Some(String::new()),
            text: format!("[檔案] {name}"),
            media: Some(TranscriptMedia {
                file: "media-0001-000.pdf".to_string(),
                kind: "file".to_string(),
                name: Some(name.to_string()),
                preview: false,
            }),
        };
        let transcript = Transcript {
            title: "Amy".to_string(),
            own_name: None,
            lines: vec![file("14:23", "a report.pdf"), file("14:30", "gone.pdf")],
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

    #[test]
    fn a_transcript_reads_like_an_export_of_the_phone_app() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let line = |time: &str, sender: Option<&str>, text: &str| TranscriptLine {
            date: day,
            time: time.to_string(),
            sender: sender.map(str::to_string),
            text: text.to_string(),
            media: None,
        };
        let transcript = Transcript {
            title: "讀書會".to_string(),
            own_name: None,
            lines: vec![
                line("09:05", Some("Alice"), "早"),
                line("09:05", None, "Bob加入聊天"),
                line("09:06", Some(""), "早安"),
            ],
        };
        // What the user set wins over what the reader found, and that over a plain "me".
        let mut named = Transcript {
            title: "A".to_string(),
            own_name: Some("小明".to_string()),
            lines: vec![line("09:06", Some(""), "早安")],
        };
        assert!(transcript_as_export(&named, Some("阿明")).contains("\t阿明\t"));
        assert!(transcript_as_export(&named, None).contains("\t小明\t"));
        named.own_name = None;
        assert!(transcript_as_export(&named, None).contains("\t我\t"));
        let text = transcript_as_export(&transcript, None);
        assert_eq!(
            text,
            "[LINE] 讀書會的聊天記錄\n\n2026/12/27\n09:05\tAlice\t早\n09:05\tBob加入聊天\n09:06\t我\t早安\n"
        );
        let parsed = glb_collector_txt::parse_line_txt(&text, None, &Default::default()).unwrap();
        assert_eq!(parsed.chat.title, "讀書會");
        assert_eq!(parsed.messages.len(), 3);
        assert_eq!(parsed.messages[2].sender.display_name, "我");
    }

    #[test]
    fn the_reader_is_told_what_the_settings_say() {
        let config = CollectorConfig {
            select_all_chats: false,
            selected_chat_titles: vec!["A".to_string()],
            excluded_chat_titles: vec!["B".to_string()],
            preserve_unread_badge: true,
            ..CollectorConfig::default()
        };
        let arguments = reader_arguments(
            &config,
            Path::new("/x"),
            Limits {
                days: Some(3),
                max_chats: Some(7),
            },
            Some(Path::new("/k")),
            Some(Path::new("/m")),
        );
        assert_eq!(
            arguments,
            [
                "sync",
                "--out",
                "/x",
                "--days",
                "3",
                "--chat",
                "A",
                "--exclude",
                "B",
                "--max-chats",
                "7",
                "--state",
                "/k",
                "--media-dir",
                "/m"
            ]
        );
    }

    #[test]
    fn the_reader_is_told_which_device_to_read() {
        let config = CollectorConfig {
            line_app_device: LineAppDevice::Android,
            line_app_android_serial: Some(" emulator-5554 ".to_string()),
            ..CollectorConfig::default()
        };
        assert_eq!(
            reader_arguments(&config, Path::new("/x"), Limits::default(), None, None),
            [
                "--android",
                "--serial",
                "emulator-5554",
                "sync",
                "--out",
                "/x",
                "--with-unread"
            ]
        );
    }

    #[test]
    fn a_scheduled_run_looks_back_to_the_last_one() {
        let now = Local::now().fixed_offset();
        assert_eq!(days_since(None, now), None);
        assert_eq!(
            days_since(Some(now - chrono::Duration::hours(3)), now),
            Some(1)
        );
        assert_eq!(
            days_since(Some(now - chrono::Duration::days(4)), now),
            Some(5)
        );
    }
}
