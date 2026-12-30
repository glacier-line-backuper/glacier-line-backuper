//! Structured chat export (CSV / JSON), optionally limited to a date range, for handover,
//! evidence keeping and analysis in spreadsheets or scripts.

use crate::BackupStore;
use crate::canonical::{MessageLog, read_chat_info, sanitize_path_segment};
use anyhow::Result;
use chrono::{Local, NaiveDate};
use glb_model::{ChatInfo, MessageRecord, Reading};
use serde::Serialize;
use std::fmt::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataExportFormat {
    Csv,
    Json,
}

impl DataExportFormat {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// Inclusive calendar-date range, compared against each message's own local date (the date shown
/// in LINE), not its UTC date.
#[derive(Debug, Clone, Copy, Default)]
pub struct DateRange {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

impl DateRange {
    fn contains(&self, message: &MessageRecord) -> bool {
        let date = message.timestamp.date_naive();
        self.from.is_none_or(|from| date >= from) && self.to.is_none_or(|to| date <= to)
    }

    fn filename_suffix(&self) -> String {
        match (self.from, self.to) {
            (None, None) => String::new(),
            (from, to) => format!(
                "_{}_{}",
                from.map(|d| d.to_string()).unwrap_or_default(),
                to.map(|d| d.to_string()).unwrap_or_default()
            ),
        }
    }
}

#[derive(Serialize)]
struct JsonExport<'a> {
    format_version: u32,
    exported_at: String,
    date_from: Option<NaiveDate>,
    date_to: Option<NaiveDate>,
    message_count: usize,
    chat: &'a ChatInfo,
    messages: Vec<&'a MessageRecord>,
}

impl BackupStore {
    /// Export a chat's messages as `(filename, content)` in the given format.
    pub fn export_chat_data(
        &self,
        chat_id: &str,
        format: DataExportFormat,
        range: DateRange,
    ) -> Result<Option<(String, String)>> {
        self.ensure_unlocked()?;
        let chat_dir = self.chat_dir(chat_id);
        let Some(chat) = read_chat_info(&chat_dir, &self.cipher)? else {
            return Ok(None);
        };
        let records = MessageLog::load(&chat_dir, &self.cipher)?.into_visible();
        let messages: Vec<&MessageRecord> = records.iter().filter(|m| range.contains(m)).collect();

        let content = match format {
            DataExportFormat::Csv => render_csv(&messages),
            DataExportFormat::Json => serde_json::to_string_pretty(&JsonExport {
                format_version: glb_model::FORMAT_VERSION,
                exported_at: Local::now().fixed_offset().to_rfc3339(),
                date_from: range.from,
                date_to: range.to,
                message_count: messages.len(),
                chat: &chat,
                messages,
            })?,
        };
        let filename = format!(
            "{}{}.{}",
            sanitize_path_segment(&chat.title),
            range.filename_suffix(),
            format.extension()
        );
        Ok(Some((filename, content)))
    }
}

/// `ui-tree@android`.
pub(crate) fn source_name(reading: &Reading) -> String {
    let method = reading.source.method.as_str();
    match reading.source.platform {
        Some(platform) => format!("{method}@{}", platform.as_str()),
        None => method.to_string(),
    }
}

/// What a source says differently from what is shown, on one line; `None` if nothing.
fn other_version(reading: &Reading) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(at) = &reading.timestamp {
        parts.push(at.format("%Y-%m-%d %H:%M").to_string());
    }
    if let Some(sender) = &reading.sender {
        parts.push(sender.display_name.clone());
    }
    if let Some(kind) = reading.msg_type {
        parts.push(format!("[{}]", kind.as_str()));
    }
    if let Some(text) = &reading.text {
        parts.push(text.clone());
    }
    (!parts.is_empty()).then(|| format!("{}: {}", source_name(reading), parts.join(" · ")))
}

const CSV_HEADER: &str = "seq,timestamp,date,time,sender,sender_id,type,text,media_path,media_mime,media_size,reply_to,unsent,edited,source,message_id,read_by,other_readings";

/// RFC 4180 CSV with CRLF line endings and a UTF-8 byte-order mark, which Excel needs to read
/// Chinese, Japanese and Thai text correctly.
fn render_csv(messages: &[&MessageRecord]) -> String {
    let mut csv = String::with_capacity(128 + messages.len() * 160);
    csv.push('\u{feff}');
    csv.push_str(CSV_HEADER);
    csv.push_str("\r\n");
    for m in messages {
        let media = m.media.as_ref();
        let _ = write!(csv, "{},{},", m.seq, m.timestamp.to_rfc3339());
        let _ = write!(
            csv,
            "{},{},",
            m.timestamp.format("%Y-%m-%d"),
            m.timestamp.format("%H:%M:%S")
        );
        push_text_field(&mut csv, &m.sender.display_name);
        csv.push(',');
        push_text_field(&mut csv, &m.sender.id);
        csv.push(',');
        csv.push_str(m.msg_type.as_str());
        csv.push(',');
        push_text_field(&mut csv, m.text.as_deref().unwrap_or(""));
        csv.push(',');
        push_text_field(&mut csv, media.map_or("", |a| a.path.as_str()));
        csv.push(',');
        push_text_field(
            &mut csv,
            media.and_then(|a| a.mime.as_deref()).unwrap_or(""),
        );
        csv.push(',');
        if let Some(size) = media.and_then(|a| a.size) {
            let _ = write!(csv, "{size}");
        }
        csv.push(',');
        push_text_field(&mut csv, m.reply_to.as_deref().unwrap_or(""));
        let _ = write!(csv, ",{},{},{},", m.unsent, m.edited, m.source.as_str());
        push_text_field(&mut csv, &m.id);
        // Which sources had the message, and what they said where it is not what is shown.
        let readings = m.all_readings();
        let sources: Vec<String> = readings.iter().map(source_name).collect();
        let others: Vec<String> = readings.iter().filter_map(other_version).collect();
        csv.push(',');
        push_text_field(&mut csv, &sources.join(" "));
        csv.push(',');
        push_text_field(&mut csv, &others.join("\n"));
        csv.push_str("\r\n");
    }
    csv
}

/// Append a quoted CSV field. Text written by other people must not be run as a formula when the
/// file is opened in a spreadsheet, so a value starting with a formula character is prefixed with
/// an apostrophe; the JSON export keeps the text exactly as it is.
fn push_text_field(csv: &mut String, value: &str) {
    if value.is_empty() {
        return;
    }
    csv.push('"');
    if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        csv.push('\'');
    }
    for ch in value.chars() {
        if ch == '"' {
            csv.push('"');
        }
        csv.push(ch);
    }
    csv.push('"');
}
