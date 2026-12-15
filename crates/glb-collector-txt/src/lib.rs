//! Multi-platform LINE `.txt` chat history parser (`glb-collector-txt`).
//!
//! Supports:
//! - macOS LINE Desktop export (`2026.10.13 星期二` + `13:01 王小明 您好`)
//! - iOS / Android LINE export (`[LINE] 與...的聊天記錄`, `2026/10/13（二）`, tab-separated, AM/PM)
//! - Windows LINE Desktop export
//! - Multi-line message continuations, blank lines within messages, member-name disambiguation,
//!   and media/file placeholder classification.

use anyhow::{Result, bail};
use chrono::{FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use glb_model::{
    ChatInfo, FORMAT_VERSION, MessageRecord, MessageSource, MessageType, Sender, TimestampPrecision,
};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

pub struct ParsedTxtChat {
    pub chat: ChatInfo,
    pub messages: Vec<MessageRecord>,
}

pub struct ParseOptions {
    /// Timezone offset used for local timestamps in `.txt` files (default: UTC+8 Asia/Taipei).
    pub tz_offset: FixedOffset,
    /// Optional explicit chat ID; if omitted, derived deterministically from chat title.
    pub chat_id: Option<String>,
    /// Optional explicit chat title; if omitted, extracted from `[LINE]` header or filename.
    pub chat_title: Option<String>,
    /// Optional known member display names to disambiguate space-containing names in Mac format.
    pub known_members: Vec<String>,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            tz_offset: FixedOffset::east_opt(8 * 3600).unwrap(),
            chat_id: None,
            chat_title: None,
            known_members: Vec::new(),
        }
    }
}

static RE_DATE_YMD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<y>20\d{2})[./\-年](?P<m>\d{1,2})[./\-月](?P<d>\d{1,2})日?\s*(?:\(?[（\[]?(?:星期|週|礼拝)?[^\d\n]{1,12}[）\])]?)?$",
    )
    .unwrap()
});

static RE_DATE_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)[a-z]*,\s*(?P<m>\d{1,2})/(?P<d>\d{1,2})/(?P<y>20\d{2})$",
    )
    .unwrap()
});

static RE_TIME_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:(?P<ampm_pre>上午|下午|AM|PM)\s*)?(?P<h>\d{1,2}):(?P<min>\d{2})(?:\s*(?P<ampm_post>AM|PM|am|pm))?(?P<sep>\t| )(?P<rest>.*)$",
    )
    .unwrap()
});

/// Derive a stable deterministic chat ID from a chat title for TXT imports.
pub fn derive_txt_chat_id(title: &str) -> String {
    let digest = Sha256::digest(title.trim().as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("chat_txt_{hex}")
}

/// Derive a stable sender ID for TXT imports where LINE MID is unavailable.
pub fn derive_txt_sender_id(display_name: &str) -> String {
    let digest = Sha256::digest(display_name.trim().as_bytes());
    let hex: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("u_txt_{hex}")
}

pub fn parse_line_txt(raw_content: &str, filename_hint: Option<&str>, opts: &ParseOptions) -> Result<ParsedTxtChat> {
    let content = raw_content.strip_prefix('\u{feff}').unwrap_or(raw_content);
    let normalized = content.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();

    let mut header_title: Option<String> = None;

    // Pass 1: Discover authoritative tab-separated sender names + header title
    let mut known_senders: Vec<String> = opts.known_members.clone();
    let mut known_set: HashSet<String> = known_senders.iter().cloned().collect();

    for (idx, &line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if idx < 3
            && header_title.is_none()
            && let Some(t) = parse_header_title(trimmed)
        {
            header_title = Some(t);
            continue;
        }
        if parse_date_line(trimmed).is_some() {
            continue;
        }
        if let Some((_, sep, rest)) = parse_time_prefix(line)
            && sep == "\t"
            && let Some((sender, _)) = rest.split_once('\t')
        {
            let s = sender.trim();
            if !s.is_empty() && known_set.insert(s.to_string()) {
                known_senders.push(s.to_string());
            }
        }
    }

    // Sort known senders longest-first so multi-word names ("John Wang") match before "John"
    known_senders.sort_by(|a, b| b.len().cmp(&a.len()));

    let resolved_title = opts
        .chat_title
        .clone()
        .or(header_title)
        .or_else(|| {
            filename_hint.map(|f| {
                let stem = f.strip_suffix(".txt").unwrap_or(f);
                clean_filename_title(stem)
            })
        })
        .unwrap_or_else(|| "匯入的聊天室".to_string());

    let chat_id = opts
        .chat_id
        .clone()
        .unwrap_or_else(|| derive_txt_chat_id(&resolved_title));

    // Pass 2: Build messages sequentially
    let mut current_date: Option<NaiveDate> = None;
    let mut draft_messages: Vec<(NaiveDateTime, String, String, bool)> = Vec::new(); // (dt, sender, body, is_system)

    for (idx, &line) in lines.iter().enumerate() {
        let trimmed = line.trim();

        // Skip top metadata lines before the first date divider
        if current_date.is_none() {
            if trimmed.is_empty() {
                continue;
            }
            if idx < 5 && (parse_header_title(trimmed).is_some() || is_save_date_line(trimmed)) {
                continue;
            }
        }

        if let Some(d) = parse_date_line(trimmed) {
            current_date = Some(d);
            continue;
        }

        if let Some(date) = current_date {
            if let Some((time, sep, rest)) = parse_time_prefix(line) {
                if sep == "\t" {
                    let dt = NaiveDateTime::new(date, time);
                    if let Some((sender, body)) = rest.split_once('\t') {
                        draft_messages.push((
                            dt,
                            sender.trim().to_string(),
                            body.to_string(),
                            false,
                        ));
                    } else {
                        // System message (e.g., "13:05\t王小明已收回訊息")
                        draft_messages.push((
                            dt,
                            "System".to_string(),
                            rest.trim().to_string(),
                            true,
                        ));
                    }
                    continue;
                } else if let Some((sender, body)) = split_space_sender(rest, &known_senders) {
                    let dt = NaiveDateTime::new(date, time);
                    draft_messages.push((dt, sender, body, false));
                    continue;
                }
            }

            // Continuation line of previous message
            if let Some(last) = draft_messages.last_mut() {
                last.2.push('\n');
                last.2.push_str(line);
            }
        }
    }

    if draft_messages.is_empty() {
        bail!("找不到可解析的 LINE 聊天訊息（請確認檔案為 LINE 匯出的 .txt 記錄）");
    }

    let mut members_map: BTreeMap<String, Sender> = BTreeMap::new();
    let mut messages = Vec::with_capacity(draft_messages.len());

    for (i, (ndt, sender_name, mut body, is_system)) in draft_messages.into_iter().enumerate() {
        // Trim trailing blank line that LINE often places before the next date header
        while body.ends_with('\n') {
            body.pop();
        }

        let seq = (i as u64) + 1;
        let ts = opts
            .tz_offset
            .from_local_datetime(&ndt)
            .single()
            .unwrap_or_else(|| opts.tz_offset.from_utc_datetime(&ndt));

        let sender = if is_system {
            Sender {
                id: "system".to_string(),
                display_name: "System".to_string(),
            }
        } else {
            let s = Sender {
                id: derive_txt_sender_id(&sender_name),
                display_name: sender_name.clone(),
            };
            members_map
                .entry(sender_name)
                .or_insert_with(|| s.clone());
            s
        };

        let msg_type = if is_system {
            MessageType::System
        } else {
            classify_txt_body(&body)
        };

        // Deterministic ID from chat + seq + minute + sender + body hash
        let mut id_hasher = Sha256::new();
        id_hasher.update(chat_id.as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(ts.to_rfc3339().as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(sender.display_name.as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(body.as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(seq.to_le_bytes());
        let id_digest = id_hasher.finalize();
        let id_hex: String = id_digest[..10].iter().map(|b| format!("{b:02x}")).collect();

        messages.push(MessageRecord {
            format_version: FORMAT_VERSION,
            id: format!("msg_txt_{id_hex}"),
            chat_id: chat_id.clone(),
            seq,
            timestamp: ts,
            timestamp_precision: TimestampPrecision::Minute,
            sender,
            msg_type,
            text: Some(body),
            media: None,
            reply_to: None,
            unsent: false,
            edited: false,
            reactions: Vec::new(),
            source: MessageSource::TxtImport,
            raw: None,
        });
    }

    let members: Vec<Sender> = members_map.into_values().collect();
    let is_group = members.len() > 2;

    Ok(ParsedTxtChat {
        chat: ChatInfo {
            chat_id,
            title: resolved_title,
            is_group,
            members,
        },
        messages,
    })
}

fn parse_header_title(line: &str) -> Option<String> {
    let rest = line.strip_prefix("[LINE]")?.trim();
    if rest.is_empty() {
        return None;
    }
    // "[LINE] 與王小明的聊天記錄" / "[LINE] 王小明的聊天記錄" / "[LINE] Chat history with Alice"
    let t = rest
        .strip_prefix('與')
        .unwrap_or(rest)
        .strip_suffix("的聊天記錄")
        .or_else(|| rest.strip_suffix("的聊天紀錄"))
        .or_else(|| rest.strip_prefix("Chat history with "))
        .or_else(|| rest.strip_suffix("のトーク履歴"))
        .unwrap_or(rest)
        .trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn clean_filename_title(stem: &str) -> String {
    let s = stem
        .strip_prefix("[LINE]")
        .or_else(|| stem.strip_prefix("LINE_"))
        .unwrap_or(stem)
        .trim();
    let s = s
        .strip_prefix('與')
        .unwrap_or(s)
        .strip_suffix("的聊天記錄")
        .or_else(|| s.strip_suffix("的聊天紀錄"))
        .unwrap_or(s)
        .trim();
    if s.is_empty() {
        stem.to_string()
    } else {
        s.to_string()
    }
}

fn is_save_date_line(line: &str) -> bool {
    line.starts_with("儲存日期：")
        || line.starts_with("儲存日期:")
        || line.starts_with("Saved on:")
        || line.starts_with("保存日時：")
}

fn parse_date_line(line: &str) -> Option<NaiveDate> {
    if line.is_empty() || line.contains('\t') {
        return None;
    }
    if let Some(caps) = RE_DATE_YMD.captures(line) {
        let y: i32 = caps["y"].parse().ok()?;
        let m: u32 = caps["m"].parse().ok()?;
        let d: u32 = caps["d"].parse().ok()?;
        return NaiveDate::from_ymd_opt(y, m, d);
    }
    if let Some(caps) = RE_DATE_EN.captures(line) {
        let y: i32 = caps["y"].parse().ok()?;
        let m: u32 = caps["m"].parse().ok()?;
        let d: u32 = caps["d"].parse().ok()?;
        return NaiveDate::from_ymd_opt(y, m, d);
    }
    None
}

fn parse_time_prefix(line: &str) -> Option<(NaiveTime, &str, &str)> {
    let caps = RE_TIME_PREFIX.captures(line)?;
    let mut h: u32 = caps.name("h")?.as_str().parse().ok()?;
    let min: u32 = caps.name("min")?.as_str().parse().ok()?;

    let ampm = caps
        .name("ampm_pre")
        .or_else(|| caps.name("ampm_post"))
        .map(|m| m.as_str().to_uppercase());

    if let Some(ap) = ampm {
        let is_pm = ap == "下午" || ap == "PM";
        let is_am = ap == "上午" || ap == "AM";
        if is_pm && h < 12 {
            h += 12;
        } else if is_am && h == 12 {
            h = 0;
        }
    }

    let time = NaiveTime::from_hms_opt(h, min, 0)?;
    let sep = caps.name("sep")?.as_str();
    let rest = caps.name("rest")?.as_str();
    Some((time, sep, rest))
}

fn split_space_sender(rest: &str, known_senders: &[String]) -> Option<(String, String)> {
    // 1. If we have a known member list, try longest matching member prefix followed by a space
    if !known_senders.is_empty() {
        for member in known_senders {
            if let Some(after) = rest.strip_prefix(member.as_str())
                && let Some(body) = after.strip_prefix(' ')
            {
                return Some((member.clone(), body.to_string()));
            }
        }
        // Per §12: when an explicit member list is provided, a continuation line starting with
        // `HH:MM something` where `something` is NOT in the member list is treated as continuation!
        return None;
    }

    // 2. Without an explicit member list, split on first space
    let (sender, body) = rest.split_once(' ')?;
    let s = sender.trim();
    if s.is_empty() {
        return None;
    }
    Some((s.to_string(), body.to_string()))
}

fn classify_txt_body(body: &str) -> MessageType {
    let t = body.trim();
    match t {
        "圖片" | "照片" | "[照片]" | "[圖片]" | "[Photo]" | "Photo" | "Photos" => {
            MessageType::Image
        }
        "影片" | "[影片]" | "[Video]" | "Video" | "Videos" => MessageType::Video,
        "貼圖" | "[貼圖]" | "[Sticker]" | "Sticker" => MessageType::Sticker,
        "語音訊息" | "[語音訊息]" | "[Voice message]" | "Voice message" => {
            MessageType::Audio
        }
        "檔案" | "[檔案]" | "[File]" => MessageType::File,
        _ => {
            // Single-line filename heuristic from Mac TXT exports (e.g. `17:35 王小明 Resume.pdf`)
            if !t.contains('\n') && !t.starts_with("http://") && !t.starts_with("https://") {
                let lower = t.to_ascii_lowercase();
                const FILE_EXTS: &[&str] = &[
                    ".pdf", ".zip", ".rar", ".7z", ".doc", ".docx", ".xls", ".xlsx", ".ppt",
                    ".pptx", ".csv", ".dmg", ".pkg", ".apk", ".ipa", ".json", ".pages", ".numbers",
                    ".key",
                ];
                if FILE_EXTS.iter().any(|ext| lower.ends_with(ext)) {
                    return MessageType::File;
                }
            }
            MessageType::Text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac_desktop_txt_sample() {
        let sample = "\
2026.10.13 星期二
13:01 王小明 您好，請問還缺人嗎
我是第二行（續行）
13:34 陳大華 我確認一下
2026.12.14 星期一
17:34 王小明 圖片
17:35 王小明 Resume.pdf
";
        let parsed = parse_line_txt(
            sample,
            Some("[LINE] 求職討論.txt"),
            &ParseOptions::default(),
        )
        .unwrap();

        assert_eq!(parsed.chat.title, "求職討論");
        assert_eq!(parsed.chat.members.len(), 2);
        assert_eq!(parsed.messages.len(), 4);

        assert_eq!(parsed.messages[0].sender.display_name, "王小明");
        assert_eq!(
            parsed.messages[0].text.as_deref(),
            Some("您好，請問還缺人嗎\n我是第二行（續行）")
        );
        assert_eq!(parsed.messages[0].msg_type, MessageType::Text);

        assert_eq!(parsed.messages[2].msg_type, MessageType::Image);
        assert_eq!(parsed.messages[3].msg_type, MessageType::File);
        assert_eq!(parsed.messages[3].text.as_deref(), Some("Resume.pdf"));
    }

    #[test]
    fn parses_mobile_tab_separated_with_ampm_and_header() {
        let sample = "\u{feff}[LINE] 與身分證 學生證的聊天記錄\r\n儲存日期：2026/12/15 17:30\r\n\r\n2026/12/15（二）\r\n上午09:05\t王 小明\t第一則文字\r\n下午05:34\t王 小明\t[照片]\r\n下午05:35\t王 小明已收回訊息\r\n";

        let parsed = parse_line_txt(sample, None, &ParseOptions::default()).unwrap();
        assert_eq!(parsed.chat.title, "身分證 學生證");
        assert_eq!(parsed.messages.len(), 3);
        assert_eq!(parsed.messages[0].sender.display_name, "王 小明");
        assert_eq!(parsed.messages[0].timestamp.format("%H:%M").to_string(), "09:05");
        assert_eq!(parsed.messages[1].msg_type, MessageType::Image);
        assert_eq!(parsed.messages[1].timestamp.format("%H:%M").to_string(), "17:34");
        assert_eq!(parsed.messages[2].msg_type, MessageType::System);
    }

    #[test]
    fn disambiguates_names_with_spaces_using_known_members() {
        let sample = "\
2026.12.15 星期二
10:00 John Wang Hello there!
10:05 fake continuation line that is not a member
";
        let opts = ParseOptions {
            known_members: vec!["John Wang".to_string()],
            ..Default::default()
        };
        let parsed = parse_line_txt(sample, Some("Test.txt"), &opts).unwrap();
        assert_eq!(parsed.messages.len(), 1);
        assert_eq!(parsed.messages[0].sender.display_name, "John Wang");
        assert_eq!(
            parsed.messages[0].text.as_deref(),
            Some("Hello there!\n10:05 fake continuation line that is not a member")
        );
    }
}
