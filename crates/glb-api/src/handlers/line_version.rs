//! After an update of LINE its chats may be shown in a way the reader does not know. Before a
//! whole backup with a version of LINE that was never read well, one short chat is read that
//! the backup holds already, and compared with it; nothing of that is stored.

use super::line_app::Event;
use super::transcripts::{Transcript, plain_name};
use crate::AppState;
use anyhow::{Context, Result};
use chrono::FixedOffset;
use glb_model::{
    ChatSummary, CollectorConfig, LineAppDevice, LineAppMethod, MessageRecord, MessageType,
    ReadingMethod, ReadingPlatform,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// A chat that is read to try LINE out has at least so many messages, and at most so many.
const SHORT: std::ops::RangeInclusive<u64> = 5..=300;
/// How many chats are tried until one can be read and compared.
const TRIES: usize = 3;
/// How long the reader may take for one of them.
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// What came of looking at a version of LINE that is new here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    /// A short chat was read as the backup has it.
    Passed,
    /// What was read is not what the backup has: nothing was backed up.
    Failed,
    /// There was no chat to compare with, or none could be read.
    NotCompared,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct VersionCheck {
    /// The version of LINE that was found.
    pub version: String,
    /// The version that was read well before.
    pub before: String,
    pub outcome: Outcome,
}

fn device_name(device: LineAppDevice) -> &'static str {
    match device {
        LineAppDevice::Computer => "computer",
        LineAppDevice::Android => "android",
    }
}

/// The versions of LINE that were read well, by device: next to the index, for they are of
/// this computer.
#[derive(Default, Serialize, Deserialize)]
struct ReadWell(BTreeMap<String, String>);

fn file(state: &AppState) -> PathBuf {
    state
        .store()
        .index_path()
        .with_file_name("line-app-versions.json")
}

async fn read_well(state: &AppState) -> ReadWell {
    let bytes = tokio::fs::read(file(state)).await.unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// The version of LINE that was read well on this device before.
pub(super) async fn before(state: &AppState, device: LineAppDevice) -> Option<String> {
    let mut known = read_well(state).await;
    known.0.remove(device_name(device))
}

/// Note that this version of LINE was read well on this device.
pub(super) async fn remember(state: &AppState, device: LineAppDevice, version: &str) {
    let mut known = read_well(state).await;
    let was = known
        .0
        .insert(device_name(device).into(), version.to_string());
    if was.as_deref() == Some(version) {
        return;
    }
    let written = match serde_json::to_vec_pretty(&known) {
        Ok(bytes) => tokio::fs::write(file(state), bytes).await,
        Err(error) => Err(error.into()),
    };
    if let Err(error) = written {
        tracing::warn!("The version of LINE was not noted: {error}");
    }
}

/// The arguments that say which device is meant.
fn device_arguments(config: &CollectorConfig) -> Vec<String> {
    let mut arguments = Vec::new();
    if config.line_app_device == LineAppDevice::Android {
        arguments.push("--android".to_string());
        if let Some(serial) = &config.line_app_android_serial
            && !serial.trim().is_empty()
        {
            arguments.extend(["--serial".to_string(), serial.trim().to_string()]);
        }
    }
    arguments
}

/// The version of LINE on the device, or nothing where it cannot be told.
pub(super) async fn ask(reader: &Path, config: &CollectorConfig) -> Option<String> {
    #[derive(Deserialize)]
    struct Told {
        event: String,
        version: Option<String>,
    }
    let run = tokio::process::Command::new(reader)
        .args(device_arguments(config))
        .arg("version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .ok()?
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Told>(line).ok())
        .find(|told| told.event == "version")?
        .version
}

/// How far a reading agrees with what the backup holds.
#[derive(Debug, Default, PartialEq, Eq)]
struct Agreement {
    /// Messages of the backup that the reading should have by its first and last message.
    expected: usize,
    /// Those of them it has.
    found: usize,
    /// Messages it has between them that the backup does not.
    unknown: usize,
    /// Those that say something else, or are said to be from somebody else.
    other: usize,
}

impl Agreement {
    /// `existing` is the chat as the backup holds it, `read` what was read now.
    fn between(existing: &[MessageRecord], read: Vec<MessageRecord>) -> Self {
        let minute = |m: &MessageRecord| m.timestamp.timestamp().div_euclid(60);
        let talk = |m: &MessageRecord| m.msg_type != MessageType::System;
        let range = |messages: &[MessageRecord]| {
            let told = || messages.iter().filter(|m| m.time_is_told()).map(minute);
            told().min().unwrap_or(i64::MAX)..=told().max().unwrap_or(i64::MIN)
        };
        let (held, seen) = (range(existing), range(&read));
        let out = glb_dedup::merge_history_slice(existing, read);
        // A device set to another time zone is not a LINE that is read wrongly.
        let ahead = out.clock_off_minutes;
        let expected: Vec<usize> = (0..existing.len())
            .filter(|&at| {
                let m = &existing[at];
                talk(m)
                    && m.deleted_at.is_none()
                    && !m.unsent
                    && seen.contains(&(minute(m) + ahead))
            })
            .collect();
        let mut agreement = Self {
            expected: expected.len(),
            unknown: out
                .to_append
                .iter()
                .chain(out.to_backfill.iter().map(|(_, m)| m))
                .filter(|m| talk(m) && held.contains(&minute(m)))
                .count()
                + out.left_out,
            ..Self::default()
        };
        for (message, at) in &out.matched {
            if expected.binary_search(at).is_err() {
                continue;
            }
            agreement.found += 1;
            let mut both = existing[*at].clone();
            both.readings.clear();
            both.add_readings_of(message, |a, b| out.people.is_same(a, b));
            agreement.other += usize::from(both.readings_differ());
        }
        agreement
    }

    /// Whether there was enough to compare.
    fn tells(&self) -> bool {
        self.expected >= 3
    }

    /// One in ten may be off: LINE drops what was unsent and shows some things differently on
    /// each device.
    fn is_good(&self) -> bool {
        self.found * 10 >= self.expected * 9
            && self.unknown * 10 <= self.expected
            && self.other * 10 <= self.expected
    }
}

/// Short chats of the backup, those read from this device first, the latest first.
fn chats_to_try(state: &AppState, config: &CollectorConfig) -> Result<Vec<ChatSummary>> {
    let store = state.store();
    let of_device = |platform: Option<ReadingPlatform>| match config.line_app_device {
        LineAppDevice::Android => platform == Some(ReadingPlatform::Android),
        LineAppDevice::Computer => platform == ReadingPlatform::this_computer(),
    };
    let mut chats: Vec<(bool, ChatSummary)> = store
        .list_chats()?
        .into_iter()
        .filter(|chat| {
            SHORT.contains(&chat.message_count)
                && !config.excluded_chat_titles.contains(&chat.title)
                && (config.select_all_chats || config.selected_chat_titles.contains(&chat.title))
        })
        .map(|chat| {
            let runs = store.reading_runs(&chat.chat_id).unwrap_or_default();
            let known = runs.iter().any(|run| {
                of_device(run.source.platform) && run.source.method != ReadingMethod::Recognition
            });
            (known, chat)
        })
        .collect();
    chats.sort_by_key(|(known, chat)| std::cmp::Reverse((*known, chat.last_message_at)));
    chats.truncate(TRIES);
    Ok(chats.into_iter().map(|(_, chat)| chat).collect())
}

/// Read one chat and give what was read, without storing any of it.
async fn read_one(
    reader: &Path,
    config: &CollectorConfig,
    title: &str,
    folder: &Path,
) -> Result<Option<(Transcript, Option<FixedOffset>)>> {
    let mut arguments = device_arguments(config);
    arguments.extend(
        ["sync", "--out", &folder.to_string_lossy(), "--chat", title]
            .into_iter()
            .chain(["--max-chats", "1", "--method", "screen"])
            .map(str::to_string),
    );
    let run = tokio::process::Command::new(reader)
        .args(arguments)
        // Words are compared, no photos.
        .env("GLB_READER_PHOTOS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(PATIENCE, run)
        .await
        .context("the reader took too long for one short chat")??;
    let told = String::from_utf8_lossy(&out.stdout).to_string();
    let Some(event) = told
        .lines()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .find(|event| event.event == "chat" && event.kind == "transcript")
    else {
        return Ok(None);
    };
    let name = plain_name(event.file.as_deref().context("the reader named no file")?)?;
    let bytes = tokio::fs::read(folder.join(name)).await?;
    let clock = event
        .utc_offset
        .and_then(|minutes| FixedOffset::east_opt(minutes * 60));
    Ok(Some((serde_json::from_slice(&bytes)?, clock)))
}

/// Read a short chat with the version of LINE that is there now, and compare.
pub(super) async fn check(
    state: &AppState,
    reader: &Path,
    config: &CollectorConfig,
) -> Result<Outcome> {
    let own_name = config
        .self_display_name
        .clone()
        .filter(|name| !name.trim().is_empty());
    // A chat a phone reads from its files says nothing about the screen.
    if config.line_app_methods.as_slice() == [LineAppMethod::Files] {
        return Ok(Outcome::NotCompared);
    }
    let mut outcome = Outcome::NotCompared;
    for chat in chats_to_try(state, config)? {
        let folder = tempfile::Builder::new().prefix("glb-line-try-").tempdir()?;
        let read = read_one(reader, config, &chat.title, folder.path()).await;
        let (transcript, clock) = match read {
            Ok(Some(read)) => read,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!("A chat to try LINE out was not read: {error:#}");
                continue;
            }
        };
        let own_name = own_name.clone();
        let agreement = state
            .with_store(move |store| {
                let read = transcript.messages(&chat.chat_id, own_name.as_deref(), clock);
                let existing = store.read_messages_jsonl_on_disk(&chat.chat_id)?;
                Ok(Agreement::between(&existing, read))
            })
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        tracing::info!("LINE was tried out with one chat: {agreement:?}");
        if !agreement.tells() {
            continue;
        }
        if agreement.is_good() {
            return Ok(Outcome::Passed);
        }
        // One chat may be a wrong one, two are not.
        if outcome == Outcome::Failed {
            return Ok(Outcome::Failed);
        }
        outcome = Outcome::Failed;
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_of_another_time_zone_reads_well() {
        let export = |hour: i64| {
            let mut text = "[LINE] T的聊天記錄\n\n2026/12/20\n".to_string();
            for i in 0..40 {
                let minutes = hour * 60 + i * 20;
                let (h, m) = (minutes / 60, minutes % 60);
                text += &format!("{h:02}:{m:02}\t小安\t第{i}句話在這裡\n");
            }
            glb_collector_txt::parse_line_txt(&text, None, &Default::default())
                .unwrap()
                .messages
        };
        let held = export(9);
        let read = export(1)[20..].to_vec();
        let agreement = Agreement::between(&held, read);
        assert!(agreement.tells() && agreement.is_good(), "{agreement:?}");
        assert_eq!(agreement.found, 20);
    }
}
