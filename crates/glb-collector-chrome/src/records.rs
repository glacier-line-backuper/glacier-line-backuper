//! Conversion of captured DOM items into canonical message records.

use chrono::{
    DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
};
use glb_collector_txt::derive_txt_sender_id;
use glb_model::{
    ChatInfo, FORMAT_VERSION, MessageRecord, MessageSource, MessageType, Sender, TimestampPrecision,
};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Result of `js/extract_room.js`: everything currently rendered, oldest first.
#[derive(Debug, Deserialize)]
pub(crate) struct ExtractedRoom {
    pub title: String,
    #[serde(default)]
    pub room_mid: Option<String>,
    pub items: Vec<ExtractedItem>,
    #[serde(default)]
    pub avatars: Vec<ExtractedAvatar>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExtractedAvatar {
    pub sender_mid: Option<String>,
    pub sender_name: Option<String>,
    pub data_url: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExtractedItem {
    /// `"date"`, `"system"` or `"message"`.
    pub item_kind: String,
    pub date_text: Option<String>,
    pub is_self: Option<bool>,
    pub sender: Option<String>,
    pub sender_mid: Option<String>,
    pub server_id: Option<String>,
    pub created_time_ms: Option<i64>,
    pub related_message_id: Option<String>,
    pub reply_quote: Option<String>,
    pub time_text: Option<String>,
    pub msg_type: Option<String>,
    pub text: Option<String>,
    pub image_data_url: Option<String>,
}

pub(crate) struct RoomRecords {
    pub chat: ChatInfo,
    pub messages: Vec<MessageRecord>,
    /// `(index into messages, data: URL)` of media captured along with the messages.
    pub media: Vec<(usize, String)>,
}

/// Date and time carried over from earlier items: the DOM shows the date only in dividers, and
/// omits sender and time on grouped messages.
struct Cursor {
    date: NaiveDate,
    time: NaiveTime,
    peer: String,
}

impl Cursor {
    fn timestamp(&self) -> DateTime<FixedOffset> {
        let ndt = NaiveDateTime::new(self.date, self.time);
        Local
            .from_local_datetime(&ndt)
            .earliest()
            .map_or_else(|| ndt.and_utc().fixed_offset(), |dt| dt.fixed_offset())
    }
}

#[cfg(test)]
pub(crate) fn build_records(
    chat_id: &str,
    title: &str,
    self_name: &str,
    items: Vec<ExtractedItem>,
) -> RoomRecords {
    build_records_with_meta(chat_id, title, self_name, None, items)
}

pub(crate) fn build_records_with_meta(
    chat_id: &str,
    title: &str,
    self_name: &str,
    room_mid: Option<String>,
    mut items: Vec<ExtractedItem>,
) -> RoomRecords {
    // In LINE's DOM, consecutive bubbles in the same minute only show the time label on the
    // *last* bubble of the sender's group. Back-propagate that trailing time label within the
    // group so fallback DOM timestamps (when Fiber `created_time_ms` is absent) never inherit an
    // older speaker's timestamp.
    fill_grouped_dom_times(&mut items);

    let has_named_peer = items.iter().any(|i| {
        i.item_kind == "message"
            && !i.is_self.unwrap_or(false)
            && i.sender.as_deref().is_some_and(|s| !s.trim().is_empty())
    });
    let default_peer = if !has_named_peer && !title.trim().is_empty() {
        title.trim().to_string()
    } else {
        "對方".to_string()
    };

    let today = Local::now().date_naive();
    let mut cursor = Cursor {
        date: today,
        time: NaiveTime::MIN,
        peer: default_peer,
    };
    let mut members: BTreeMap<String, Sender> = BTreeMap::new();
    let mut messages: Vec<MessageRecord> = Vec::new();
    let mut media = Vec::new();

    for mut item in items {
        let seq = messages.len() as u64 + 1;
        let mut record = match item.item_kind.as_str() {
            "date" => {
                if let Some(date) = item
                    .date_text
                    .as_deref()
                    .and_then(|label| parse_dom_date_label(label, today))
                {
                    cursor.date = date;
                }
                continue;
            }
            "system"
                if item
                    .text
                    .as_deref()
                    .is_some_and(|t| !t.is_empty() && !is_ephemeral_unread_banner(t)) =>
            {
                system_record(&mut cursor, item, seq)
            }
            "message" => {
                if let Some(data_url) = item.image_data_url.take() {
                    media.push((messages.len(), data_url));
                }
                let record = message_record(&mut cursor, item, self_name, seq);
                members
                    .entry(record.sender.display_name.clone())
                    .or_insert_with(|| record.sender.clone());
                record
            }
            _ => continue,
        };
        record.chat_id = chat_id.to_string();
        messages.push(record);
    }

    // Guarantee chronological oldest -> newest order even if a virtualized offscreen container
    // lacked bounding-box layout during headless extraction:
    if messages.windows(2).any(|w| w[0].timestamp > w[1].timestamp) {
        let mut tagged: Vec<(usize, MessageRecord)> = messages.into_iter().enumerate().collect();
        let mut i = 0;
        while i + 1 < tagged.len() {
            if tagged[i].1.timestamp > tagged[i + 1].1.timestamp {
                let start = i;
                while i + 1 < tagged.len() && tagged[i].1.timestamp >= tagged[i + 1].1.timestamp {
                    i += 1;
                }
                tagged[start..=i].reverse();
            } else {
                i += 1;
            }
        }
        tagged.sort_by_key(|(_, m)| m.timestamp);
        let mut old_to_new = vec![0usize; tagged.len()];
        messages = Vec::with_capacity(tagged.len());
        for (new_idx, (old_idx, mut rec)) in tagged.into_iter().enumerate() {
            old_to_new[old_idx] = new_idx;
            rec.seq = new_idx as u64 + 1;
            messages.push(rec);
        }
        for (idx, _) in &mut media {
            *idx = old_to_new[*idx];
        }
    }

    RoomRecords {
        chat: ChatInfo {
            more: Default::default(),
            chat_id: chat_id.to_string(),
            title: title.to_string(),
            is_group: members.len() > 2,
            members: members.into_values().collect(),
            line_room_mid: room_mid.filter(|m| !m.trim().is_empty()),
            previous_titles: Vec::new(),
        },
        messages,
        media,
    }
}

fn is_ephemeral_unread_banner(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.eq_ignore_ascii_case("unread messages below")
        || matches!(
            trimmed,
            "以下為未讀訊息" | "未讀訊息如下" | "ここから未読メッセージ"
        )
}

fn non_blank_ref(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn fill_grouped_dom_times(items: &mut [ExtractedItem]) {
    for i in 0..items.len() {
        if items[i].item_kind != "message"
            || items[i].created_time_ms.is_some()
            || non_blank_ref(&items[i].time_text).is_some()
        {
            continue;
        }
        let self_i = items[i].is_self.unwrap_or(false);
        let mut found_time = None;
        for next in &items[i + 1..] {
            if next.item_kind == "date" {
                break;
            }
            if next.item_kind != "message" {
                continue;
            }
            if next.is_self.unwrap_or(false) != self_i {
                break;
            }
            // An explicit sender header on a later non-self row starts a new speaker's group.
            if !self_i && non_blank_ref(&next.sender).is_some() {
                break;
            }
            if let Some(t) = non_blank_ref(&next.time_text) {
                found_time = Some(t.to_string());
                break;
            }
        }
        if let Some(t) = found_time {
            items[i].time_text = Some(t);
        }
    }
}

fn split_leading_system_time(raw: &str) -> Option<(NaiveTime, &str)> {
    let (first, rest) = raw.split_once('\n')?;
    let line = first.trim();
    let body = rest.trim();
    if body.is_empty() {
        return None;
    }
    let only_time_tokens = line.chars().all(|c| {
        c.is_ascii_digit()
            || c.is_whitespace()
            || matches!(
                c,
                ':' | 'A' | 'P' | 'M' | 'a' | 'p' | 'm' | '上' | '下' | '午' | '前' | '後'
            )
    });
    if !only_time_tokens {
        return None;
    }
    Some((parse_dom_time_label(line)?, body))
}

fn system_record(cursor: &mut Cursor, item: ExtractedItem, seq: u64) -> MessageRecord {
    let mut text = item.text;
    if let Some((time, stripped)) = text.as_deref().and_then(split_leading_system_time) {
        cursor.time = time;
        text = Some(stripped.to_string());
    }
    let timestamp = cursor.timestamp();
    MessageRecord {
        more: Default::default(),
        id: format!("msg_dom_{}_{seq}_system", timestamp.timestamp()),
        timestamp,
        sender: Sender {
            id: "system".to_string(),
            display_name: "System".to_string(),
        },
        msg_type: MessageType::System,
        text,
        ..blank_record(seq, timestamp)
    }
}

fn message_record(
    cursor: &mut Cursor,
    item: ExtractedItem,
    self_name: &str,
    seq: u64,
) -> MessageRecord {
    let non_blank = |s: Option<String>| s.filter(|s| !s.trim().is_empty());

    let display_name = if item.is_self.unwrap_or(false) {
        self_name.to_string()
    } else {
        if let Some(name) = non_blank(item.sender) {
            cursor.peer = name;
        }
        cursor.peer.clone()
    };
    let sender = Sender {
        id: non_blank(item.sender_mid).unwrap_or_else(|| derive_txt_sender_id(&display_name)),
        display_name,
    };

    if let Some(time) = item.time_text.as_deref().and_then(parse_dom_time_label) {
        cursor.time = time;
    }
    let exact = item
        .created_time_ms
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
        .map(|utc| utc.with_timezone(&Local));
    let (timestamp, timestamp_precision) = match exact {
        Some(local) => {
            cursor.date = local.date_naive();
            cursor.time = local.time();
            (local.fixed_offset(), TimestampPrecision::Millisecond)
        }
        None => (cursor.timestamp(), TimestampPrecision::Minute),
    };

    let quote = non_blank(item.reply_quote);
    let reply_to = match non_blank(item.related_message_id) {
        Some(rid) => Some(format!("line_{rid}")),
        None => quote.clone(),
    };
    let raw = if reply_to.as_deref().is_some_and(|r| r.starts_with("line_")) {
        quote.map(|q| serde_json::json!({ "reply_quote": q }))
    } else {
        None
    };

    MessageRecord {
        more: Default::default(),
        id: match non_blank(item.server_id) {
            Some(id) => format!("line_{id}"),
            None => format!("msg_dom_{}_{seq}_{}", timestamp.timestamp(), sender.id),
        },
        timestamp_precision,
        sender,
        msg_type: MessageType::from_db_str(item.msg_type.as_deref().unwrap_or("text")),
        text: item.text,
        reply_to,
        raw,
        deleted_at: None,
        readings: Vec::new(),
        ..blank_record(seq, timestamp)
    }
}

fn blank_record(seq: u64, timestamp: DateTime<FixedOffset>) -> MessageRecord {
    MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: String::new(),
        chat_id: String::new(),
        seq,
        timestamp,
        timestamp_precision: TimestampPrecision::Minute,
        sender: Sender {
            id: String::new(),
            display_name: String::new(),
        },
        msg_type: MessageType::Unknown,
        text: None,
        media: None,
        reply_to: None,
        unsent: false,
        edited: false,
        reactions: Vec::new(),
        source: MessageSource::ChromeExt,
        raw: None,
        deleted_at: None,
        readings: Vec::new(),
    }
}

/// Labels without a year refer to the past, so `Dec 31` seen in January is last year's.
fn most_recent_date(today: NaiveDate, month: u32, day: u32) -> Option<NaiveDate> {
    // Four years back always include a leap day.
    (0..=4)
        .filter_map(|back| NaiveDate::from_ymd_opt(today.year() - back, month, day))
        .find(|date| *date <= today)
}

fn parse_dom_date_label(raw: &str, today: NaiveDate) -> Option<NaiveDate> {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    if lower == "today" || s == "今天" || s == "今日" {
        return Some(today);
    }
    if lower == "yesterday" || s == "昨天" || s == "昨日" {
        return today.pred_opt();
    }

    // Extract digits sequence: either [YYYY, M, D] or [M, D]
    let nums: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| tok.parse::<u32>().ok())
        .collect();

    if nums.len() >= 3 && nums[0] >= 2000 {
        return NaiveDate::from_ymd_opt(nums[0] as i32, nums[1], nums[2]);
    }

    // English month names ("Dec 15" or "Tue, Dec 15" or "Dec 15, 2026")
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    for (idx, m_abbr) in MONTHS.iter().enumerate() {
        if lower.contains(m_abbr) && !nums.is_empty() {
            let day = nums[0];
            let month = (idx as u32) + 1;
            return match nums.get(1) {
                Some(&year) if year >= 2000 => NaiveDate::from_ymd_opt(year as i32, month, day),
                _ => most_recent_date(today, month, day),
            };
        }
    }

    if nums.len() == 2 {
        return most_recent_date(today, nums[0], nums[1]);
    }

    None
}

fn parse_dom_time_label(raw: &str) -> Option<NaiveTime> {
    let s = raw.trim();
    let upper = s.to_uppercase();
    let is_pm = s.contains("下午") || upper.contains("PM");
    let is_am = s.contains("上午") || upper.contains("AM");

    let nums: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| tok.parse::<u32>().ok())
        .collect();

    if nums.len() < 2 {
        return None;
    }
    let mut h = nums[0];
    let min = nums[1];
    if is_pm && h < 12 {
        h += 12;
    } else if is_am && h == 12 {
        h = 0;
    }
    NaiveTime::from_hms_opt(h, min, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dom_dates_and_times() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        assert_eq!(parse_dom_date_label("Today", today), Some(today));
        assert_eq!(
            parse_dom_date_label("Yesterday", today),
            NaiveDate::from_ymd_opt(2026, 12, 15)
        );
        assert_eq!(
            parse_dom_date_label("2026.10.13 星期二", today),
            NaiveDate::from_ymd_opt(2026, 10, 13)
        );
        assert_eq!(
            parse_dom_date_label("Tue, Dec 15", today),
            NaiveDate::from_ymd_opt(2026, 12, 15)
        );
        assert_eq!(
            parse_dom_date_label("12月15日（二）", today),
            NaiveDate::from_ymd_opt(2026, 12, 15)
        );

        assert_eq!(
            parse_dom_time_label("5:34 PM"),
            NaiveTime::from_hms_opt(17, 34, 0)
        );
        assert_eq!(
            parse_dom_time_label("上午09:05"),
            NaiveTime::from_hms_opt(9, 5, 0)
        );
    }

    #[test]
    fn dates_without_year_never_lie_in_the_future() {
        let new_year = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        for label in ["Thu, Dec 31", "12月31日（四）", "12/31"] {
            assert_eq!(
                parse_dom_date_label(label, new_year),
                NaiveDate::from_ymd_opt(2026, 12, 31),
                "{label}"
            );
        }
        assert_eq!(
            parse_dom_date_label("Feb 29", new_year),
            NaiveDate::from_ymd_opt(2024, 2, 29)
        );
    }

    #[test]
    fn grouped_messages_inherit_sender_date_and_time() {
        let item = |kind: &str| ExtractedItem {
            item_kind: kind.into(),
            ..Default::default()
        };
        let items = vec![
            ExtractedItem {
                date_text: Some("2026.10.13 星期二".into()),
                ..item("date")
            },
            ExtractedItem {
                sender: Some("Alice".into()),
                time_text: Some("下午5:34".into()),
                text: Some("hi".into()),
                ..item("message")
            },
            ExtractedItem {
                msg_type: Some("image".into()),
                image_data_url: Some("data:image/png;base64,AA==".into()),
                ..item("message")
            },
            ExtractedItem {
                is_self: Some(true),
                server_id: Some("98765".into()),
                text: Some("yo".into()),
                ..item("message")
            },
        ];
        let room = build_records("c", "T", "Me", items);
        let got: Vec<_> = room
            .messages
            .iter()
            .map(|m| {
                let time = m.timestamp.format("%m-%d %H:%M").to_string();
                (m.sender.display_name.as_str(), time)
            })
            .collect();
        let time = "10-13 17:34".to_string();
        assert_eq!(
            got,
            [
                ("Alice", time.clone()),
                ("Alice", time.clone()),
                ("Me", time)
            ]
        );
        assert_eq!(room.media[0].0, 1);
        assert_eq!(room.messages[2].id, "line_98765");
        assert_eq!(room.chat.members.len(), 2);
    }

    #[test]
    fn backfills_trailing_group_time_and_skips_unread_divider_and_names_1on1_peer() {
        let item = |kind: &str| ExtractedItem {
            item_kind: kind.into(),
            ..Default::default()
        };
        let items = vec![
            ExtractedItem {
                date_text: Some("2026.12.24".into()),
                ..item("date")
            },
            ExtractedItem {
                text: Some("Unread messages below".into()),
                ..item("system")
            },
            // First bubble in 1:1/OA group omits both sender and trailing time label:
            ExtractedItem {
                text: Some("first in group".into()),
                ..item("message")
            },
            ExtractedItem {
                time_text: Some("17:18".into()),
                text: Some("second in group".into()),
                ..item("message")
            },
        ];
        let room = build_records("c", "外交部領事事務局", "陳小華", items);
        assert_eq!(room.messages.len(), 2);
        assert_eq!(room.messages[0].sender.display_name, "外交部領事事務局");
        assert_eq!(
            room.messages[0].timestamp.format("%H:%M").to_string(),
            "17:18"
        );
        assert_eq!(
            room.messages[1].timestamp.format("%H:%M").to_string(),
            "17:18"
        );
    }

    #[test]
    fn extracts_leading_timestamp_from_multiline_system_notice() {
        let items = vec![
            ExtractedItem {
                item_kind: "date".into(),
                date_text: Some("2026.12.23".into()),
                ..Default::default()
            },
            ExtractedItem {
                item_kind: "system".into(),
                text: Some("4:19 PM\n浩凵 Chi.Ü left the group.".into()),
                ..Default::default()
            },
        ];
        let room = build_records("c", "CSIE", "Me", items);
        assert_eq!(room.messages.len(), 1);
        assert_eq!(
            room.messages[0].timestamp.format("%H:%M").to_string(),
            "16:19"
        );
        assert_eq!(
            room.messages[0].text.as_deref(),
            Some("浩凵 Chi.Ü left the group.")
        );
    }
}
