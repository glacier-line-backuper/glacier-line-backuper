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
use glb_model::{BackupSource, CollectorConfig, LineAppDevice};
use serde::{Deserialize, Serialize};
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
    /// Chats that were read but could not be taken in.
    pub failed_chats: usize,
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

    fn snapshot(&self) -> Status {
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
    if config.preserve_unread_badge {
        arguments.push("--skip-unread".to_string());
    }
    if let Some(max) = max_chats {
        arguments.extend(["--max-chats".to_string(), max.to_string()]);
    }
    if let Some(known) = known {
        arguments.extend(["--state".to_string(), known.to_string_lossy().to_string()]);
    }
    arguments
}

async fn take_in(
    state: &AppState,
    folder: &Path,
    event: &Event,
    own_name: Option<&str>,
) -> Result<usize> {
    let name = event.file.as_deref().context("the reader named no file")?;
    // Only a plain file name: the reader must not point anywhere else.
    if Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .as_deref()
        != Some(name)
    {
        bail!("the reader named a file outside its folder");
    }
    let path = folder.join(name);
    let bytes = tokio::fs::read(&path).await?;
    let _ = tokio::fs::remove_file(&path).await;
    let (content, title) = match event.kind.as_str() {
        "line-export" => (
            String::from_utf8_lossy(&bytes).to_string(),
            event.title.clone(),
        ),
        "transcript" => {
            let transcript: Transcript = serde_json::from_slice(&bytes)?;
            (
                transcript_as_export(&transcript, own_name),
                Some(transcript.title),
            )
        }
        other => bail!("the reader handed over something unknown: {other}"),
    };
    let result = import_transcript(
        state,
        ImportTxtRequest {
            content,
            filename: None,
            chat_title: title,
        },
    )
    .await
    .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok(result.appended_count)
}

/// Where the reader keeps how far each chat was read: next to the index, not in the backup.
fn known_path(state: &AppState) -> PathBuf {
    state
        .store()
        .index_path()
        .with_file_name("line-app-known.json")
}

/// Run the reader once and take in what it reads. `days` limits it to chats with messages in the
/// last so many days.
async fn run_reader(state: &AppState, line_app: &LineApp, limits: Limits) -> Result<()> {
    let reader = reader_path().context(
        "The reader for the LINE app (glb-line-reader) is not installed next to this program",
    )?;
    let config = state.collector().status().config;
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
    }

    let outcome = async {
        let mut child = tokio::process::Command::new(&reader)
            .args(reader_arguments(
                &config,
                &folder,
                limits,
                Some(&known_path(state)),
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
        while let Some(line) = lines.next_line().await? {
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
                    _ => {}
                }
                continue;
            }
            let taken = take_in(state, &folder, &event, own_name.as_deref()).await;
            let mut status = line_app.lock();
            let run = status.run.get_or_insert_with(Run::default);
            match taken {
                Ok(added) => {
                    run.chats += 1;
                    run.messages_added += added;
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
    // The reader notes a chat as read once it has handed it over. One that could not be taken
    // in would be left out from now on: rather read every chat again next time.
    let failed = line_app
        .lock()
        .run
        .as_ref()
        .is_some_and(|run| run.failed_chats > 0);
    if failed || outcome.is_err() {
        let _ = tokio::fs::remove_file(known_path(state)).await;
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
                    "Backup from the LINE app: {} chat(s), {} new message(s)",
                    run.chats,
                    run.messages_added
                );
                status.last_success = Some(now);
            }
            Err(error) => {
                tracing::warn!("Backup from the LINE app failed: {error:#}");
                run.error = Some(format!("{error:#}"));
            }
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
        if config.source != BackupSource::LineApp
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
        let _ = tokio::fs::remove_file(known_path(&state)).await;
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

/// End the run after the chat it is reading; what was read stays.
pub(crate) async fn stop(State(state): State<AppState>) -> Json<Status> {
    state.line_app.tell("stop");
    Json(state.line_app.snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_reads_like_an_export_of_the_phone_app() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let line = |time: &str, sender: Option<&str>, text: &str| TranscriptLine {
            date: day,
            time: time.to_string(),
            sender: sender.map(str::to_string),
            text: text.to_string(),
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
                "--skip-unread",
                "--max-chats",
                "7",
                "--state",
                "/k"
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
            reader_arguments(&config, Path::new("/x"), Limits::default(), None),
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
