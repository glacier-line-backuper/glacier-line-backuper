//! Multi-platform LINE `.txt` chat history parser (`glb-collector-txt`).
//!
//! Supports:
//! - macOS LINE Desktop export (`2026.10.13 星期二` + `13:01 王小明 您好`)
//! - iOS / Android LINE export (`[LINE] 與...的聊天記錄`, `2026/10/13（二）`, tab-separated, AM/PM)
//! - Windows LINE Desktop export
//! - Multi-line message continuations, blank lines within messages, member-name disambiguation,
//!   and media/file placeholder classification.

use anyhow::{Result, bail};
use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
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
    /// The day LINE wrote the file, where it says so.
    pub saved_on: Option<NaiveDate>,
    /// A line in the head says that the chat was not read whole: the file is not LINE's own but
    /// of a program that reads the window and writes the same format.
    pub incomplete: bool,
    /// Only LINE for a computer puts blanks between time, name and text; that of a phone puts
    /// tabs there.
    pub from_a_computer: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    /// UTC offset of the timestamps in the file; `None` uses this computer's time zone.
    pub tz_offset: Option<FixedOffset>,
    /// Optional explicit chat ID; if omitted, derived deterministically from chat title.
    pub chat_id: Option<String>,
    /// Optional explicit chat title; if omitted, extracted from `[LINE]` header or filename.
    pub chat_title: Option<String>,
    /// Optional known member display names to disambiguate space-containing names in Mac format.
    /// The list is taken as complete: any other name makes the line a continuation.
    pub known_members: Vec<String>,
    /// Possibly incomplete list of names, only used to recognise names containing spaces.
    pub member_hints: Vec<String>,
}

/// A full date, optionally followed by a weekday and nothing else, so that a message line such as
/// `2026/12/15 開會` is not mistaken for a date divider.
static RE_DATE_YMD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)^(?P<y>20\d{2})[./\-年]\s?(?P<m>\d{1,2})[./\-月]\s?(?P<d>\d{1,2})日?
          \s*[(（\[]?\s*
          (?:(?:星期|週|周|礼拝)?[一二三四五六日天月火水木金土](?:曜日?)?
            |(?:mon|tue|wed|thu|fri|sat|sun)[a-z]*\.?
            |[\u{0E00}-\u{0E7F}.\s]+
          )?
          \s*[)）\]]?$",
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
        r"^(?:(?P<ampm_pre>上午|下午|午前|午後|AM|PM)\s*)?(?P<h>\d{1,2}):(?P<min>\d{2})(?:\s*(?P<ampm_post>AM|PM|am|pm))?(?P<sep>\t| )(?P<rest>.*)$",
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

pub fn parse_line_txt(
    raw_content: &str,
    filename_hint: Option<&str>,
    opts: &ParseOptions,
) -> Result<ParsedTxtChat> {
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

    // Longest names first, so that "John Wang" matches before "John"
    let mut hints = opts.member_hints.clone();
    for names in [&mut known_senders, &mut hints] {
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    }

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

    let head = lines.iter().take(5).map(|line| line.trim());
    let saved_on = head
        .clone()
        .filter(|line| is_save_date_line(line))
        .find_map(save_date);
    let incomplete = head.clone().any(is_incomplete_line);

    let mut with_blanks = false;
    let mut with_tabs = false;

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
            if idx < 5
                && (parse_header_title(trimmed).is_some()
                    || is_save_date_line(trimmed)
                    || is_incomplete_line(trimmed))
            {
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
                    with_tabs = true;
                    let dt = NaiveDateTime::new(date, time);
                    if let Some((sender, body)) = rest
                        .split_once('\t')
                        .filter(|(sender, _)| !sender.trim().is_empty())
                    {
                        draft_messages.push((
                            dt,
                            sender.trim().to_string(),
                            body.to_string(),
                            false,
                        ));
                    } else {
                        // System message (e.g., "13:05\t王小明已收回訊息"; some exports leave the
                        // place of the name empty: "13:05\t\t王小明已收回訊息")
                        draft_messages.push((
                            dt,
                            "System".to_string(),
                            rest.trim().to_string(),
                            true,
                        ));
                    }
                    continue;
                } else if let Some((sender, body)) =
                    split_space_sender(rest, &known_senders, &hints)
                {
                    with_blanks = true;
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

    // Some versions of LINE put every message of several lines in quotation marks, which are not
    // part of it. In a file where one stands without them, they are the writer's own.
    let unquoted = |body: &str| {
        body.strip_prefix('"')
            .and_then(|bare| bare.strip_suffix('"'))
            .map(str::to_string)
    };
    let quotes = draft_messages.iter().all(|(_, _, body, is_system)| {
        let body = body.trim_end_matches('\n');
        *is_system || !body.contains('\n') || unquoted(body).is_some()
    });

    for (i, (ndt, sender_name, mut body, is_system)) in draft_messages.into_iter().enumerate() {
        // Trim trailing blank line that LINE often places before the next date header
        while body.ends_with('\n') {
            body.pop();
        }
        if quotes
            && body.contains('\n')
            && let Some(bare) = unquoted(&body)
        {
            body = bare;
        }

        let seq = (i as u64) + 1;
        let ts = resolve_timestamp(ndt, opts.tz_offset);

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
            members_map.entry(sender_name).or_insert_with(|| s.clone());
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
            more: Default::default(),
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
            deleted_at: None,
            readings: Vec::new(),
        });
    }

    let members: Vec<Sender> = members_map.into_values().collect();
    let is_group = members.len() > 2;

    Ok(ParsedTxtChat {
        chat: ChatInfo {
            more: Default::default(),
            chat_id,
            title: resolved_title,
            is_group,
            members,
            line_room_mid: None,
            previous_titles: Vec::new(),
        },
        messages,
        saved_on,
        incomplete,
        from_a_computer: with_blanks && !with_tabs,
    })
}

fn resolve_timestamp(ndt: NaiveDateTime, offset: Option<FixedOffset>) -> DateTime<FixedOffset> {
    match offset {
        Some(offset) => offset.from_local_datetime(&ndt).single(),
        // `earliest` picks one of the two candidates when clocks are set back.
        None => Local
            .from_local_datetime(&ndt)
            .earliest()
            .map(|dt| dt.fixed_offset()),
    }
    .unwrap_or_else(|| ndt.and_utc().fixed_offset())
}

fn parse_header_title(line: &str) -> Option<String> {
    let Some(rest) = line.strip_prefix("[LINE]") else {
        // LINE for Android in English heads a chat between two people without the mark.
        let title = strip_title_decoration(line);
        return (title != line).then(|| title.to_string());
    };
    let rest = rest.trim();
    (!rest.is_empty()).then(|| strip_title_decoration(rest).to_string())
}

fn clean_filename_title(stem: &str) -> String {
    let s = stem
        .strip_prefix("[LINE]")
        .or_else(|| stem.strip_prefix("LINE_"))
        .unwrap_or(stem)
        .trim();
    if s.is_empty() {
        stem.to_string()
    } else {
        strip_title_decoration(s).to_string()
    }
}

/// Reduce `與王小明的聊天記錄`, `Chat history with Alice`, ... to the chat title, so the import
/// lands in the same chat as automatically collected messages.
fn strip_title_decoration(s: &str) -> &str {
    const SUFFIXES: [&str; 4] = ["的聊天記錄", "的聊天紀錄", "的聊天", "のトーク履歴"];
    const PREFIXES: [&str; 4] = [
        "Chat history with ",
        "Chat history in ",
        "Chat with ",
        "Chat in ",
    ];
    let title = SUFFIXES
        .iter()
        .find_map(|suffix| s.strip_suffix(suffix))
        .map(|t| t.strip_prefix('與').unwrap_or(t))
        .or_else(|| PREFIXES.iter().find_map(|prefix| s.strip_prefix(prefix)))
        .unwrap_or(s)
        .trim();
    if title.is_empty() { s } else { title }
}

fn is_save_date_line(line: &str) -> bool {
    line.starts_with("儲存日期：")
        || line.starts_with("儲存日期:")
        || line.starts_with("Saved on:")
        || line.starts_with("保存日時：")
}

fn is_incomplete_line(line: &str) -> bool {
    line.starts_with("不完整：") || line.starts_with("Incomplete:")
}

static RE_SAVE_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?P<a>\d{1,4})[/.](?P<b>\d{1,2})[/.](?P<c>\d{1,4})").unwrap());

/// `儲存日期：2026/12/26 23:59` or `Saved on: 12/26/2026, 11:59 PM`.
fn save_date(line: &str) -> Option<NaiveDate> {
    let caps = RE_SAVE_DATE.captures(line)?;
    let number = |name: &str| caps[name].parse::<u32>().ok();
    let (a, b, c) = (number("a")?, number("b")?, number("c")?);
    if a > 31 {
        NaiveDate::from_ymd_opt(a as i32, b, c)
    } else {
        NaiveDate::from_ymd_opt(c as i32, a, b)
    }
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
        let is_pm = matches!(ap.as_str(), "下午" | "午後" | "PM");
        let is_am = matches!(ap.as_str(), "上午" | "午前" | "AM");
        if is_pm && h < 12 {
            h += 12;
        } else if is_am && h == 12 {
            h = 0;
        }
    } else if h == 24 {
        h = 0;
    }

    let time = NaiveTime::from_hms_opt(h, min, 0)?;
    let sep = caps.name("sep")?.as_str();
    let rest = caps.name("rest")?.as_str();
    Some((time, sep, rest))
}

fn split_space_sender(rest: &str, known: &[String], hints: &[String]) -> Option<(String, String)> {
    let split_known = |names: &[String]| {
        names.iter().find_map(|name| {
            let body = rest.strip_prefix(name.as_str())?.strip_prefix(' ')?;
            Some((name.clone(), body.to_string()))
        })
    };
    if !known.is_empty() {
        // The list is complete: anything else that looks like `HH:MM name ...` is message text.
        return split_known(known);
    }
    split_known(hints).or_else(|| {
        let (sender, body) = rest.split_once(' ')?;
        let sender = sender.trim();
        (!sender.is_empty()).then(|| (sender.to_string(), body.to_string()))
    })
}

/// What kind of message a line of LINE's text export is.
pub fn classify_txt_body(body: &str) -> MessageType {
    const FILE_EXTS: &[&str] = &[
        ".pdf", ".zip", ".rar", ".7z", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".csv",
        ".dmg", ".pkg", ".apk", ".ipa", ".json", ".pages", ".numbers", ".key",
    ];
    let t = body.trim();
    if let Some(kind) = MessageType::from_placeholder(t) {
        return kind;
    }
    // Single-line file name from Mac TXT exports (e.g. `17:35 王小明 Resume.pdf`)
    let lower = t.to_ascii_lowercase();
    let is_file_name = !t.contains('\n')
        && !lower.starts_with("http://")
        && !lower.starts_with("https://")
        && FILE_EXTS.iter().any(|ext| lower.ends_with(ext));
    if is_file_name {
        MessageType::File
    } else {
        MessageType::Text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_english_headers_of_the_android_app_name_the_chat() {
        let two = "\u{feff}Chat history with Alice\nSaved on: 12/26/2026, 11:59\u{202f}PM\n\nSat, 12/26/2026\n21:41\tAlice\thi\n21:42\tMe\t[Sticker]\n";
        let parsed = parse_line_txt(two, None, &ParseOptions::default()).unwrap();
        assert_eq!(parsed.chat.title, "Alice");
        assert_eq!(parsed.messages.len(), 2);
        let group = "[LINE] Chat in Book club\nSaved on: 12/26/2026, 11:59\u{202f}PM\n\nSat, 12/26/2026\n21:41\tAlice\thi\n";
        assert_eq!(
            parse_line_txt(group, None, &ParseOptions::default())
                .unwrap()
                .chat
                .title,
            "Book club"
        );
    }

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
        assert_eq!(
            parsed.messages[0].timestamp.format("%H:%M").to_string(),
            "09:05"
        );
        assert_eq!(parsed.messages[1].msg_type, MessageType::Image);
        assert_eq!(
            parsed.messages[1].timestamp.format("%H:%M").to_string(),
            "17:34"
        );
        assert_eq!(parsed.messages[2].msg_type, MessageType::System);
    }

    #[test]
    fn a_line_with_an_empty_name_is_a_notice() {
        // This is how exports of the phone and of the Mac write some of them.
        let sample = "[LINE] 與小安的聊天記錄\n儲存日期：2026/12/15 17:30\n\n2026/12/15（二）\n09:05\t小安\t早安\n09:06\t\t小安已收回訊息\n09:07\t小安\t好\n";
        let parsed = parse_line_txt(sample, None, &ParseOptions::default()).unwrap();
        let notice = &parsed.messages[1];
        assert_eq!(notice.msg_type, MessageType::System);
        assert_eq!(notice.sender.display_name, "System");
        assert_eq!(notice.text.as_deref(), Some("小安已收回訊息"));
        assert_eq!(parsed.chat.members.len(), 1);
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

    #[test]
    fn dates_inside_messages_are_not_dividers() {
        for divider in [
            "2026.10.13 星期二",
            "2026/12/15（二）",
            "2026/12/15(Tue)",
            "2026-12-15",
            "2026/12/15(火)",
            "2026年12月15日火曜日",
            "2026.12.15 Tuesday",
        ] {
            assert!(parse_date_line(divider).is_some(), "{divider}");
        }
        for text in [
            "2026/12/15 開會討論",
            "2026.12.15 deadline",
            "2026/12/15 交報告",
        ] {
            assert!(parse_date_line(text).is_none(), "{text}");
        }
    }

    #[test]
    fn titles_lose_export_decoration() {
        for name in [
            "[LINE] 與王小明的聊天",
            "[LINE] 與王小明的聊天紀錄",
            "[LINE] 王小明的聊天記錄",
            "[LINE] Chat with 王小明",
            "LINE_王小明",
        ] {
            assert_eq!(clean_filename_title(name), "王小明", "{name}");
        }
        assert_eq!(clean_filename_title("與神對話"), "與神對話");
    }

    #[test]
    fn hints_recognise_names_with_spaces_without_hiding_new_members() {
        let sample = "2026.12.15 星期二\n10:00 John Wang Hello\n10:05 Newcomer Hi all\n";
        let opts = ParseOptions {
            member_hints: vec!["John Wang".into()],
            ..Default::default()
        };
        let parsed = parse_line_txt(sample, None, &opts).unwrap();
        let got: Vec<_> = parsed
            .messages
            .iter()
            .map(|m| (m.sender.display_name.as_str(), m.text.as_deref().unwrap()))
            .collect();
        assert_eq!(got, [("John Wang", "Hello"), ("Newcomer", "Hi all")]);
    }

    #[test]
    fn parses_24_hour_midnight_notation() {
        let sample = "2026/12/15（二）\n24:05\tAlice\tMidnight message\n";
        let parsed = parse_line_txt(sample, None, &ParseOptions::default()).unwrap();
        assert_eq!(parsed.messages.len(), 1);
        assert_eq!(
            parsed.messages[0].timestamp.format("%H:%M").to_string(),
            "00:05"
        );
    }

    #[test]
    fn quotation_marks_are_taken_off_only_where_the_file_has_them_everywhere() {
        let texts = |lines: &str| -> Vec<String> {
            let file = format!("[LINE] A的聊天記錄\n\n2026/12/20\n{lines}");
            parse_line_txt(&file, None, &ParseOptions::default())
                .unwrap()
                .messages
                .into_iter()
                .map(|m| m.text.unwrap())
                .collect()
        };
        assert_eq!(
            texts("10:00\t小安\t\"集合：\n捷運站\"\n10:01\t小安\t\"好\"\n"),
            ["集合：\n捷運站", "\"好\""]
        );
        // This LINE writes none, so these are the writer's own.
        assert_eq!(
            texts("10:00\t小安\t集合：\n捷運站\n10:01\t小安\t\"他說：\n不行\"\n"),
            ["集合：\n捷運站", "\"他說：\n不行\""]
        );
    }
}
