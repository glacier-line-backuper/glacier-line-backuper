//! Backups from the LINE app that is signed in on this device.
//!
//! The chats are read by a program of its own, `glb-line-reader`, that is started here and hands
//! over one file per chat. What it hands over goes the same way as a file the user imports, so
//! the same messages are recognised whichever way they came.

use super::line_version::{self, Outcome, VersionCheck};
use super::transcripts::{Folders, take_in, take_keepsakes, take_thumbnails};
use crate::AppState;
use crate::error::ApiError;
use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::State;
use chrono::{DateTime, FixedOffset, Local};
use glb_model::{
    BackupSource, ChatSummary, CollectorConfig, LineAppDevice, LineAppMethod, RemoteChatEntry,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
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
    /// Chats that were to be read and were not come to, or could not be told from another.
    pub chats_not_reached: usize,
    /// Chats that show no last message in the list: whether they have unread ones is not known,
    /// so they were not opened.
    pub chats_silent: usize,
    /// Messages that were read and not stored, because they fit nowhere into the chat.
    pub messages_left_out: usize,
    /// What came of trying out a version of LINE that is new here, where there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_check: Option<VersionCheck>,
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
    /// Whether LINE on this computer can be told to stay behind the other windows (a Mac).
    pub background: bool,
    /// Whether there is a LINE app for this computer to read at all: not on Linux.
    pub computer: bool,
    pub running: bool,
    /// Whether the run in progress stands still because the user asked for a pause.
    pub paused: bool,
    /// The run in progress, or the last one.
    pub run: Option<Run>,
    /// When the last run that ended without an error ended.
    pub last_success: Option<DateTime<FixedOffset>>,
}

/// The configuration for one of the devices that are read.
fn config_of(config: &CollectorConfig, device: LineAppDevice) -> CollectorConfig {
    let mut config = config.clone();
    config.line_app_device = device;
    if device == LineAppDevice::Android && !config.line_app_android_methods.is_empty() {
        config.line_app_methods = config.line_app_android_methods.clone();
    }
    config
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
    /// The chats the reader named and that could not be read or taken in, by account: they may
    /// not be in the backup, and the user can choose about them all the same. Only in memory.
    not_taken: Mutex<HashMap<String, BTreeSet<String>>>,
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

    /// Note whether a chat the reader named is in the backup now.
    fn note_chat(&self, account: &str, title: &str, taken: bool) {
        let mut not_taken = self
            .not_taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let titles = not_taken.entry(account.to_string()).or_default();
        if taken {
            titles.remove(title.trim());
        } else if !title.trim().is_empty() {
            titles.insert(title.trim().to_string());
        }
    }

    fn chats_not_taken(&self, account: &str) -> Vec<String> {
        self.not_taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .map(|titles| titles.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn snapshot(&self) -> Status {
        let mut status = self.lock().clone();
        status.available = reader_path().is_some();
        status.background = cfg!(target_os = "macos");
        status.computer = cfg!(any(target_os = "macos", windows));
        status
    }
}

/// The chats to choose from: those LINE's Chrome extension lists, those the backup has, those
/// the reader named, and those the settings name. A chat LINE has and none of these know is not
/// among them; whether it is backed up is for `select_all_chats` to say.
fn chats_to_choose(
    config: &CollectorConfig,
    listed: Vec<RemoteChatEntry>,
    backed_up: Vec<ChatSummary>,
    named: Vec<String>,
) -> Vec<RemoteChatEntry> {
    let bare = |title: String| RemoteChatEntry {
        title,
        preview: String::new(),
        date_label: String::new(),
        unread_count: 0,
        selected: false,
    };
    let backed_up = backed_up.into_iter().map(|chat| RemoteChatEntry {
        preview: chat.last_message_preview.unwrap_or_default(),
        date_label: chat
            .last_message_at
            .map(|at| at.format("%Y/%m/%d").to_string())
            .unwrap_or_default(),
        ..bare(chat.title)
    });
    let in_settings = config
        .selected_chat_titles
        .iter()
        .chain(&config.excluded_chat_titles)
        .cloned();
    let mut seen = HashSet::new();
    listed
        .into_iter()
        .chain(backed_up)
        .chain(named.into_iter().chain(in_settings).map(bare))
        // Chats of one title are chosen together: the settings know them by it.
        .filter(|chat| seen.insert(chat.title.trim().to_string()))
        .map(|chat| RemoteChatEntry {
            selected: config.includes_chat(&chat.title),
            ..chat
        })
        .collect()
}

/// The chats to choose from where the LINE app is a source, `listed` being those of the Chrome
/// extension.
pub(super) async fn with_known_chats(
    state: &AppState,
    config: &CollectorConfig,
    listed: Vec<RemoteChatEntry>,
) -> Result<Vec<RemoteChatEntry>, ApiError> {
    let backed_up = state
        .with_store(|store| (!store.is_locked()).then(|| store.list_chats()).transpose())
        .await?;
    let Some(backed_up) = backed_up else {
        return Ok(listed);
    };
    let named = state
        .line_app
        .chats_not_taken(&state.accounts.active_account_id());
    Ok(chats_to_choose(config, listed, backed_up, named))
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
#[derive(Deserialize, Default)]
pub(super) struct Event {
    pub(super) event: String,
    #[serde(default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) file: Option<String>,
    #[serde(default)]
    pub(super) title: Option<String>,
    /// With `started`: the way of reading that is being used.
    #[serde(default)]
    pub(super) method: Option<String>,
    /// With `note`: what the reader has to say, such as why a way of reading did not work.
    #[serde(default)]
    pub(super) text: Option<String>,
    /// With `progress`: how many chats there are to read.
    #[serde(default)]
    pub(super) total: usize,
    /// With `chat`: how many minutes the clock of the device the chat was read on is ahead of
    /// world time, where that is not this computer.
    #[serde(default)]
    pub(super) utc_offset: Option<i32>,
    /// With `finished`: how many chats were left alone because they may have unread messages.
    #[serde(default)]
    left_unread: usize,
    /// With `finished`: the run ended early because LINE's memory was nearly used up.
    #[serde(default)]
    line_is_full: bool,
    /// With `finished`: how many chats could not be read.
    #[serde(default)]
    failed: usize,
    /// With `finished`: how many chats were to be read and were not come to.
    #[serde(default)]
    not_reached: usize,
    /// With `finished`: how many chats show no last message in the list and were not opened.
    #[serde(default)]
    nothing_shown: usize,
    /// With `finished`: how many rows of the list were left alone because they may be a chat
    /// that was read already.
    #[serde(default)]
    not_told_apart: usize,
    /// With `thumbnails`, `album` and `notes`: the file name of the transcript of the chat they are of.
    #[serde(default)]
    transcript: Option<String>,
    /// With `finished`: how many folders of thumbnails LINE has on the device, and how many of
    /// them are of no chat for certain and were left out.
    #[serde(default)]
    thumbnail_folders: Option<usize>,
    #[serde(default)]
    thumbnail_folders_left_out: Option<usize>,
    /// With `finished`: what ended the run (`done`, `enough`, `stopped`, `full`).
    #[serde(default)]
    ended: Option<String>,
}

impl Event {
    /// A chat that was read, left as `file`.
    pub(super) fn transcript(file: String, utc_offset: Option<i32>) -> Self {
        Self {
            event: "chat".to_string(),
            kind: "transcript".to_string(),
            file: Some(file),
            utc_offset,
            ..Self::default()
        }
    }
}

/// How much one run is to read.
#[derive(Debug, Clone, Copy, Default)]
struct Limits {
    /// Only chats with messages in the last so many days.
    days: Option<u32>,
    /// Stop after so many chats: a trial run.
    max_chats: Option<usize>,
    /// Do not try a new version of LINE out first: the user wants the backup as it is.
    unchecked: bool,
}

/// The ways the reader is to read in on the device of this configuration, each once. Those only
/// a phone has are left out on a computer; where none is left it is the best that works there.
fn ways_to_read(config: &CollectorConfig) -> Vec<LineAppMethod> {
    let asked = match config.line_app_methods.as_slice() {
        [] => std::slice::from_ref(&config.line_app_method),
        several => several,
    };
    let computer = config.line_app_device == LineAppDevice::Computer;
    let mut ways = Vec::new();
    for way in asked {
        let there = !(computer && matches!(way, LineAppMethod::Files | LineAppMethod::Ocr));
        if there && !ways.contains(way) {
            ways.push(*way);
        }
    }
    // Reading everything from pictures is only there alone: the reader refuses it beside others.
    if ways.len() > 1 {
        ways.retain(|way| *way != LineAppMethod::Ocr);
    }
    if ways.is_empty() {
        ways.push(LineAppMethod::Auto);
    }
    ways
}

/// Whether LINE for Mac is to be read behind the other windows.
fn goes_behind(config: &CollectorConfig) -> bool {
    config.line_app_background && config.line_app_device == LineAppDevice::Computer
}

/// So many photos and videos of albums and notes one run saves at most, each in some seconds.
/// What is left comes with the next runs.
const ITEMS_OF_A_RUN: usize = 300;

/// Whether albums and notes are read: the window for them is that of LINE for Mac.
fn reads_keepsakes(config: &CollectorConfig) -> bool {
    config.line_app_keepsakes && config.line_app_device == LineAppDevice::Computer
}

/// The recognition service of the configuration.
fn recognizer_address(config: &CollectorConfig) -> Option<&str> {
    config
        .line_app_recognizer
        .as_deref()
        .map(str::trim)
        .filter(|address| !address.is_empty())
}

pub(super) const NOTHING_CHOSEN: &str = "請至少勾選一個要備份的聊天室（或開啟「全選所有聊天室」）";

/// What keeps the ways that were chosen from being used, in words for the user.
fn not_set_up(config: &CollectorConfig) -> Option<&'static str> {
    // Told of no chat, the reader would read every one.
    if config.includes_no_chat() {
        return Some(NOTHING_CHOSEN);
    }
    (ways_to_read(config).contains(&LineAppMethod::Picture) && recognizer_address(config).is_none())
        .then_some(
            "Reading chats from pictures of the screen needs a recognition service, and none is \
             set. Enter its address in the settings of the LINE app, or choose another way of \
             reading",
        )
}

/// The arguments the reader is started with for this configuration.
fn reader_arguments(
    config: &CollectorConfig,
    out: &Path,
    limits: Limits,
    known: Option<&Path>,
    kept: Option<&Path>,
) -> Vec<String> {
    let Limits {
        days, max_chats, ..
    } = limits;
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
    if cfg!(target_os = "macos") && goes_behind(config) {
        arguments.push("--in-background".to_string());
    }
    let ways = ways_to_read(config);
    if ways != [LineAppMethod::Auto] {
        let names: Vec<&str> = ways.iter().map(|way| way.as_argument()).collect();
        arguments.extend(["--method".to_string(), names.join(",")]);
    }
    if (ways.contains(&LineAppMethod::Picture) || ways.contains(&LineAppMethod::Ocr))
        && let Some(address) = recognizer_address(config)
    {
        arguments.extend(["--ocr".to_string(), address.to_string()]);
    }
    if config.line_app_keep_screens {
        arguments.push("--keep-screens".to_string());
    }
    if cfg!(target_os = "macos") && reads_keepsakes(config) {
        arguments.extend(["--keepsakes".to_string(), ITEMS_OF_A_RUN.to_string()]);
    }
    if let Some(minutes) = config.line_app_chat_minutes.filter(|minutes| *minutes > 0) {
        arguments.extend([
            "--chat-seconds".to_string(),
            (u64::from(minutes) * 60).to_string(),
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
            .join(glb_store::LINE_SAVED_DIR)
            .join(Local::now().format("%Y%m%d-%H%M%S").to_string()),
    )
}

fn taken_path(state: &AppState, device: LineAppDevice) -> PathBuf {
    known_path(state, device).with_extension("taken")
}

fn known_path(state: &AppState, device: LineAppDevice) -> PathBuf {
    state.store().index_path().with_file_name(match device {
        LineAppDevice::Computer => "line-app-known.json",
        LineAppDevice::Android => "line-app-known-android.json",
    })
}

/// The next run reads every chat, and all of it: what was read before went elsewhere.
pub(super) async fn forget_what_was_read(state: &AppState) {
    for device in [LineAppDevice::Computer, LineAppDevice::Android] {
        let _ = tokio::fs::remove_file(known_path(state, device)).await;
        let _ = tokio::fs::remove_file(taken_path(state, device)).await;
    }
}

/// Read every LINE app that is set up, one after the other. One that fails does not keep the
/// next from being read; the first failure is what the run reports.
async fn run_reader(state: &AppState, line_app: &LineApp, limits: Limits) -> Result<()> {
    let config = state.collector().status().config;
    let mut failure = None;
    for device in config.line_app_devices_in_use() {
        let config = config_of(&config, device);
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
    if let Some(why) = not_set_up(config) {
        bail!(why);
    }
    let device = config.line_app_device;
    let account = state.accounts.active_account_id();
    let version = line_version::ask(&reader, config).await;
    let before = line_version::before(state, device).await;
    if let (Some(version), Some(before)) = (&version, &before)
        && version != before
        && !limits.unchecked
    {
        let outcome = line_version::check(state, &reader, config).await?;
        tracing::info!("LINE is now {version}, was {before}: {outcome:?}");
        let run_check = VersionCheck {
            version: version.clone(),
            before: before.clone(),
            outcome,
        };
        line_app
            .lock()
            .run
            .get_or_insert_with(Run::default)
            .version_check = Some(run_check);
        match outcome {
            Outcome::Passed => line_version::remember(state, device, version).await,
            Outcome::Failed => bail!(
                "LINE was updated from {before} to {version}, and what is read of a chat is not \
                 what the backup has of it. Nothing was backed up"
            ),
            Outcome::NotCompared => {}
        }
    }
    let (chats_then, failed_then) = line_app
        .lock()
        .run
        .as_ref()
        .map_or((0, 0), |run| (run.chats, run.chats_not_read));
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
    let mut not_met = false;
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
        // How many chats each way of reading handed over: read in several ways, a chat comes
        // once for each of them and is still one chat.
        let mut by_way: HashMap<Option<String>, usize> = HashMap::new();
        // The chats of this run in the backup, by the names of their transcripts.
        let mut handed: HashMap<String, String> = HashMap::new();
        let chats_before = line_app.lock().run.as_ref().map_or(0, |run| run.chats);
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
            if event.event == "thumbnails" {
                // (None for a chat that is not to be backed up.)
                let chat = event.transcript.as_ref().and_then(|name| handed.get(name));
                let Some(chat) = chat else { continue };
                let taken = taken_path(state, device);
                match take_thumbnails(state, &folder, &event, chat, &taken).await {
                    Ok(added) => {
                        let mut status = line_app.lock();
                        status.run.get_or_insert_with(Run::default).files_added += added;
                    }
                    Err(error) => {
                        tracing::warn!("LINE's thumbnails of a chat were not stored: {error:#}");
                    }
                }
                continue;
            }
            if matches!(event.event.as_str(), "album" | "notes") {
                let chat = event.transcript.as_ref().and_then(|name| handed.get(name));
                let Some(chat) = chat else { continue };
                let taken = taken_path(state, device);
                match take_keepsakes(state, &folder, &event, chat, &taken).await {
                    Ok(added) => {
                        let mut status = line_app.lock();
                        status.run.get_or_insert_with(Run::default).files_added += added;
                    }
                    Err(error) => {
                        tracing::warn!("An album or notes of a chat were not stored: {error:#}");
                    }
                }
                continue;
            }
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
                        if let Some(title) = &event.title {
                            line_app.note_chat(&account, title, false);
                        }
                        tracing::warn!(
                            "A chat was not read ({:?}): {:?}",
                            event.method,
                            event.text
                        );
                        run.note = event.text;
                    }
                    "finished" => {
                        run.chats_unread += event.left_unread;
                        run.line_was_full |=
                            event.line_is_full || event.ended.as_deref() == Some("full");
                        run.chats_not_reached += event.not_reached + event.not_told_apart;
                        run.chats_silent += event.nothing_shown;
                        // Those that were told of one by one are among them.
                        run.chats_not_read = run.chats_not_read.max(failed_then + event.failed);
                        if let (Some(all), Some(left)) =
                            (event.thumbnail_folders, event.thumbnail_folders_left_out)
                        {
                            tracing::info!(
                                "Folders of LINE's thumbnails: {all}, {left} of them of no chat \
                                 for certain and left out"
                            );
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let pictures = event.kind == "pictures";
            let taken = take_in(
                state,
                Folders {
                    device,
                    out: &folder,
                    kept: kept.as_deref(),
                },
                &event,
                own_name.as_deref(),
                &mut latest,
            )
            .await;
            if let Some(title) = &event.title {
                line_app.note_chat(&account, title, taken.is_ok());
            }
            let mut status = line_app.lock();
            let run = status.run.get_or_insert_with(Run::default);
            match taken {
                Ok(taken) => {
                    if let (Some(file), Some(chat)) = (event.file.clone(), taken.chat_id) {
                        handed.insert(file, chat);
                    }
                    // Pictures belong to a chat that was counted already.
                    if !pictures {
                        *by_way.entry(event.method.clone()).or_default() += 1;
                    }
                    run.chats = chats_before + by_way.values().max().copied().unwrap_or(0);
                    run.messages_added += taken.messages;
                    run.files_added += taken.files;
                    run.messages_left_out += taken.left_out;
                    not_met |= taken.not_met && limits.days.is_none();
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
    // So is one that was only read back to where the reader knew it, and of which nothing up to
    // there is in this backup: it was removed here, or the backup is another one.
    if failed || not_met || !heard_out {
        let _ = tokio::fs::remove_file(known_path(state, device)).await;
        let _ = tokio::fs::remove_file(taken_path(state, device)).await;
    }
    // Chats were read to the end of the run and all taken in: this LINE can be read.
    let went_well = outcome.is_ok()
        && !failed
        && line_app
            .lock()
            .run
            .as_ref()
            .is_some_and(|run| run.chats > chats_then && run.chats_not_read == failed_then);
    if let Some(version) = version.filter(|_| went_well) {
        line_version::remember(state, device, &version).await;
    }
    outcome
}

/// Start a run in the background, unless one is running.
fn start(state: &AppState, limits: Limits) -> bool {
    let line_app = Arc::clone(&state.line_app);
    let began = Local::now().fixed_offset();
    {
        let mut status = line_app.lock();
        if status.running {
            return false;
        }
        status.running = true;
        status.run = Some(Run {
            started_at: Some(began),
            ..Run::default()
        });
    }
    let state = state.clone();
    tokio::spawn(async move {
        let outcome = run_reader(&state, &line_app, limits).await;
        let now = Local::now().fixed_offset();
        let mut guard = line_app.lock();
        let status = &mut *guard;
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
        if run.messages_left_out > 0 {
            tracing::warn!(
                "{} message(s) were read and not stored: they fit nowhere into their chats",
                run.messages_left_out
            );
        }
        drop(guard);
        if line_app
            .again
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            start(&state, limits);
        }
    });
    true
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
        let due = {
            let status = state.line_app.lock();
            let last_try = status
                .run
                .as_ref()
                .and_then(|run| run.finished_at.or(run.started_at));
            let interval = chrono::Duration::minutes(i64::from(config.interval_minutes.max(5)));
            !status.running && last_try.is_none_or(|at| now - at >= interval)
        };
        if due && reader_path().is_some() {
            // The reader knows of each chat how far it has to look back.
            start(&state, Limits::default());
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
    /// Back up although a new version of LINE was not read well when it was tried out.
    #[serde(default)]
    unchecked: bool,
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
    if state.collector().status().config.includes_no_chat() {
        return Err(ApiError::bad_request(NOTHING_CHOSEN));
    }
    if req.full && !state.line_app.lock().running {
        forget_what_was_read(&state).await;
    }
    start(
        &state,
        Limits {
            days: req.days,
            max_chats: req.max_chats,
            unchecked: req.unchecked,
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
    let running = state.line_app.lock().running;
    if running {
        state
            .line_app
            .again
            .store(true, std::sync::atomic::Ordering::SeqCst);
        state.line_app.wake.notify_one();
    } else {
        start(&state, Limits::default());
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
                unchecked: false,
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
    fn a_choice_of_no_chat_is_not_read_as_all_of_them() {
        let mut config = CollectorConfig {
            select_all_chats: false,
            ..CollectorConfig::default()
        };
        assert_eq!(not_set_up(&config), Some(NOTHING_CHOSEN));
        config.selected_chat_titles = vec!["A".to_string()];
        assert_eq!(not_set_up(&config), None);
    }

    #[test]
    fn the_chats_to_choose_from_are_all_that_are_known() {
        let chat = |title: &str| ChatSummary {
            chat_id: title.to_string(),
            title: title.to_string(),
            is_group: false,
            member_count: 1,
            message_count: 1,
            last_message_at: DateTime::parse_from_rfc3339("2026-12-20T23:30:00+08:00").ok(),
            last_message_preview: Some("嗨".to_string()),
            coverage: None,
            differing_count: 0,
        };
        let listed = RemoteChatEntry {
            title: "A".to_string(),
            preview: "new".to_string(),
            date_label: "昨天".to_string(),
            unread_count: 2,
            selected: false,
        };
        let mut config = CollectorConfig {
            excluded_chat_titles: vec!["B".to_string(), "gone".to_string()],
            ..CollectorConfig::default()
        };
        let choose = |config: &CollectorConfig| {
            let known = vec![chat("B"), chat("A"), chat("C"), chat("C")];
            let named = vec!["failed".to_string(), "C".to_string()];
            chats_to_choose(config, vec![listed.clone()], known, named)
        };
        let told = |chats: &[RemoteChatEntry]| -> Vec<(String, bool)> {
            chats
                .iter()
                .map(|c| (c.title.clone(), c.selected))
                .collect()
        };
        let expected = [
            ("A", true),
            ("B", false),
            ("C", true),
            ("failed", true),
            ("gone", false),
        ];
        let chats = choose(&config);
        assert_eq!(told(&chats), expected.map(|(t, s)| (t.to_string(), s)));
        // What LINE itself lists says more than the backup does.
        assert_eq!(
            (chats[0].preview.as_str(), chats[0].unread_count),
            ("new", 2)
        );
        assert_eq!(
            (chats[1].preview.as_str(), chats[1].date_label.as_str()),
            ("嗨", "2026/12/20")
        );

        // Only the chosen ones: also one that none has seen yet.
        config.select_all_chats = false;
        config.excluded_chat_titles.clear();
        config.selected_chat_titles = vec!["C".to_string(), "not yet".to_string()];
        let expected = [
            ("A", false),
            ("B", false),
            ("C", true),
            ("failed", false),
            ("not yet", true),
        ];
        assert_eq!(
            told(&choose(&config)),
            expected.map(|(t, s)| (t.to_string(), s))
        );
    }

    #[test]
    fn a_chat_that_was_not_taken_in_is_known_until_it_is() {
        let line_app = LineApp::default();
        line_app.note_chat("one", " A ", false);
        line_app.note_chat("one", "B", false);
        line_app.note_chat("one", "", false);
        line_app.note_chat("two", "C", false);
        line_app.note_chat("one", "A", true);
        assert_eq!(line_app.chats_not_taken("one"), ["B"]);
        assert_eq!(line_app.chats_not_taken("two"), ["C"]);
        assert!(line_app.chats_not_taken("three").is_empty());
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
                "/x"
            ]
        );
    }

    #[test]
    fn several_ways_are_asked_for_at_once() {
        let mut config = CollectorConfig {
            line_app_methods: vec![
                LineAppMethod::Export,
                LineAppMethod::Files,
                LineAppMethod::Picture,
                LineAppMethod::Export,
            ],
            line_app_recognizer: Some(" http://127.0.0.1:8097 ".to_string()),
            line_app_keep_screens: true,
            line_app_chat_minutes: Some(10),
            preserve_unread_badge: true,
            ..CollectorConfig::default()
        };
        let told = |config: &CollectorConfig| {
            reader_arguments(config, Path::new("/x"), Limits::default(), None, None).join(" ")
        };
        assert_eq!(
            told(&config),
            "sync --out /x --method export,picture --ocr http://127.0.0.1:8097 --keep-screens \
             --chat-seconds 600"
        );
        config.line_app_device = LineAppDevice::Android;
        assert!(told(&config).contains("--method export,files,picture "));
        // `ocr` is only there alone.
        let mut both = config.clone();
        both.line_app_device = LineAppDevice::Android;
        both.line_app_methods = vec![LineAppMethod::Ocr, LineAppMethod::Screen];
        assert!(told(&both).contains("--method screen"));
        both.line_app_methods = vec![LineAppMethod::Ocr];
        assert!(told(&both).contains("--method ocr"));
        // What only a phone has is the best that works on a computer.
        config.line_app_device = LineAppDevice::Computer;
        config.line_app_methods = vec![LineAppMethod::Files];
        assert!(!told(&config).contains("--method"));
    }

    #[test]
    fn albums_and_notes_are_read_only_where_asked_for_and_in_line_for_mac() {
        let mut config = CollectorConfig::default();
        let asked = |config: &CollectorConfig| {
            reader_arguments(config, Path::new("/x"), Limits::default(), None, None)
                .join(" ")
                .contains("--keepsakes 300")
        };
        assert!(!asked(&config));
        config.line_app_keepsakes = true;
        assert_eq!(asked(&config), cfg!(target_os = "macos"));
        config.line_app_device = LineAppDevice::Android;
        assert!(!asked(&config));
    }

    #[test]
    fn line_for_mac_stays_behind_other_windows_where_that_is_wanted() {
        let mut config = CollectorConfig {
            line_app_methods: vec![LineAppMethod::Export, LineAppMethod::Screen],
            line_app_keep_screens: true,
            line_app_background: true,
            preserve_unread_badge: true,
            ..CollectorConfig::default()
        };
        let told = |config: &CollectorConfig| {
            reader_arguments(config, Path::new("/x"), Limits::default(), None, None).join(" ")
        };
        if cfg!(target_os = "macos") {
            assert_eq!(
                told(&config),
                "sync --out /x --in-background --method export,screen --keep-screens"
            );
            assert!(not_set_up(&config).is_none());
        } else {
            assert!(!told(&config).contains("--in-background"));
        }
        // A phone is no window of this computer.
        config.line_app_device = LineAppDevice::Android;
        assert!(!told(&config).contains("--in-background"));
        assert!(told(&config).contains("--keep-screens"));
    }

    #[test]
    fn a_recognition_service_is_named_for_every_way_that_reads_pictures() {
        let mut config = CollectorConfig {
            line_app_device: LineAppDevice::Android,
            line_app_methods: vec![LineAppMethod::Ocr],
            line_app_recognizer: Some("http://127.0.0.1:8097".to_string()),
            ..CollectorConfig::default()
        };
        let told = |config: &CollectorConfig| {
            reader_arguments(config, Path::new("/x"), Limits::default(), None, None).join(" ")
        };
        assert!(told(&config).contains("--method ocr --ocr http://127.0.0.1:8097"));
        // Tesseract does without one, reading from pictures alone does not.
        config.line_app_recognizer = Some("  ".to_string());
        assert!(!told(&config).contains("--ocr") && not_set_up(&config).is_none());
        config.line_app_methods = vec![LineAppMethod::Picture];
        assert!(not_set_up(&config).unwrap().contains("recognition service"));
    }
}
