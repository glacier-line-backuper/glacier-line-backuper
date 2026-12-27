//! What one row of LINE's message list says.
//!
//! LINE describes each row to screen readers in one sentence, in the language of its interface:
//! `Alice, see you at eight, 下午 7:41`. This module takes those sentences apart. It knows the
//! Traditional Chinese, Japanese and English forms of the time and of a reply; a row it cannot
//! take apart is kept as a notice, so nothing is lost silently.

use chrono::{NaiveDate, NaiveTime};
use regex::Regex;
use std::sync::LazyLock;

/// One row of the message list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// The divider that starts a day.
    Date(NaiveDate),
    /// The divider that starts a day, where the app leaves out the year.
    DayWithoutYear { month: u32, day: u32 },
    Message {
        sender: Sender,
        text: String,
        time: NaiveTime,
    },
    /// A line without sender and time: somebody joined, a message was unsent, ...
    Notice(String),
}

/// Who wrote a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    /// The signed-in user, whose messages LINE shows without a name.
    Me,
    Named(String),
    /// Somebody else, whose name this row does not show: the other person of a chat between
    /// two, or the sender of the message before in a group.
    Unnamed,
}

impl Sender {
    fn of(name: &str) -> Self {
        if name.is_empty() {
            Self::Me
        } else {
            Self::Named(name.to_string())
        }
    }
}

/// What stands in for a photo, sticker or file: LINE describes those rows without any text.
pub const MEDIA_PLACEHOLDER: &str = "[照片、貼圖或檔案]";

static RE_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<y>20\d{2})\s?[年/.\-]\s?(?P<m>\d{1,2})\s?[月/.\-]\s?(?P<d>\d{1,2})日?(?:\s*[(（]?.{1,4}[)）]?)?$")
        .unwrap()
});

static RE_DATE_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[A-Za-z]{3,9},?\s+)?(?P<mon>[A-Za-z]{3,9})\.?\s+(?P<d>\d{1,2}),?\s+(?P<y>20\d{2})$",
    )
    .unwrap()
});

/// `..., 下午 7:41` at the end of a row, in the forms LINE uses. After the time of a message of
/// the user's own LINE says whether it was read (`, 已讀`, in a group `, 已讀 3`).
static RE_TIME_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)^(?P<body>.*), (?:(?P<pre>上午|下午|午前|午後|AM|PM|am|pm) ?)?(?P<h>\d{1,2}):(?P<min>\d{2})(?: ?(?P<post>AM|PM|am|pm))?(?P<read>, (?:已讀|已读|Read|既読|อ่านแล้ว|읽음)(?: ?\d+)?)?$",
    )
    .unwrap()
});

pub fn parse_date(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    if let Some(c) = RE_DATE.captures(text) {
        return NaiveDate::from_ymd_opt(
            c["y"].parse().ok()?,
            c["m"].parse().ok()?,
            c["d"].parse().ok()?,
        );
    }
    let c = RE_DATE_EN.captures(text)?;
    NaiveDate::from_ymd_opt(
        c["y"].parse().ok()?,
        month_by_name(&c["mon"])?,
        c["d"].parse().ok()?,
    )
}

/// A time standing alone, as a phone shows it next to a message: `9:41 PM`, `下午 9:41`, `21:41`.
static RE_CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:(?P<pre>上午|下午|午前|午後|AM|PM|am|pm) ?)?(?P<h>\d{1,2}):(?P<min>\d{2})(?: ?(?P<post>AM|PM|am|pm))?$",
    )
    .unwrap()
});

/// Spaces of every kind become plain ones: phones put narrow and non-breaking ones into times.
fn plain_spaces(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == '\u{202f}' || c == '\u{a0}' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

pub fn parse_clock(text: &str) -> Option<NaiveTime> {
    let text = plain_spaces(text);
    parse_time(&RE_CLOCK.captures(&text)?)
}

static RE_MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<m>\d{1,2})\s?[月/.]\s?(?P<d>\d{1,2})日?(?:\s*[(（]?[^\d\s]{1,4}[)）]?)?$")
        .unwrap()
});

static RE_MONTH_DAY_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[A-Za-z]{3,9},?\s+)?(?P<mon>[A-Za-z]{3,9})\.?\s+(?P<d>\d{1,2})$").unwrap()
});

fn month_by_name(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let name = name.to_ascii_lowercase();
    MONTHS
        .iter()
        .position(|m| name.starts_with(m))
        .map(|at| at as u32 + 1)
}

/// A day as a phone words it: in full, as `Today` or `Yesterday`, as a bare time (which means
/// today), or without its year.
pub fn parse_day(text: &str, today: NaiveDate) -> Option<Item> {
    let text = plain_spaces(text);
    if let Some(date) = parse_date(&text) {
        return Some(Item::Date(date));
    }
    match text.to_lowercase().as_str() {
        "today" | "今天" | "今日" | "วันนี้" => return Some(Item::Date(today)),
        "yesterday" | "昨天" | "昨日" | "เมื่อวาน" => {
            return today.pred_opt().map(Item::Date);
        }
        _ => {}
    }
    if parse_clock(&text).is_some() {
        return Some(Item::Date(today));
    }
    if let Some(c) = RE_MONTH_DAY.captures(&text) {
        let (month, day) = (c["m"].parse().ok()?, c["d"].parse().ok()?);
        return NaiveDate::from_ymd_opt(2024, month, day)
            .map(|_| Item::DayWithoutYear { month, day });
    }
    let c = RE_MONTH_DAY_EN.captures(&text)?;
    let (month, day) = (month_by_name(&c["mon"])?, c["d"].parse().ok()?);
    NaiveDate::from_ymd_opt(2024, month, day).map(|_| Item::DayWithoutYear { month, day })
}

/// The latest day with this month and day that is not after `limit`.
pub fn latest_not_after(month: u32, day: u32, limit: NaiveDate) -> Option<NaiveDate> {
    use chrono::Datelike;
    (0..8)
        .filter_map(|back| NaiveDate::from_ymd_opt(limit.year() - back, month, day))
        .find(|date| *date <= limit)
}

fn parse_time(c: &regex::Captures) -> Option<NaiveTime> {
    let mut hour: u32 = c["h"].parse().ok()?;
    let minute: u32 = c["min"].parse().ok()?;
    let half = c.name("pre").or_else(|| c.name("post")).map(|m| m.as_str());
    match half {
        Some("上午" | "午前" | "AM" | "am") => hour %= 12,
        Some("下午" | "午後" | "PM" | "pm") => hour = hour % 12 + 12,
        _ => {}
    }
    NaiveTime::from_hms_opt(hour, minute, 0)
}

/// `A回覆B的訊息。B的原始訊息：...。回覆內容：...。` → (A, the reply).
fn parse_reply(body: &str) -> Option<(String, String)> {
    const FORMS: [(&str, &str, &str, &str); 1] =
        [("回覆", "的訊息。", "的原始訊息：", "。回覆內容：")];
    for (replied, to_message, original, answer) in FORMS {
        let head_end = body.find(to_message)?;
        let head = &body[..head_end];
        // The quoted sender's name is repeated right after, which tells where the first one ends
        // even when a name contains the word for "replied".
        let rest = &body[head_end + to_message.len()..];
        for (at, _) in head.match_indices(replied) {
            let sender = &head[..at];
            let quoted = &head[at + replied.len()..];
            if sender.is_empty() || quoted.is_empty() {
                continue;
            }
            let Some(after_name) = rest
                .strip_prefix(quoted)
                .and_then(|r| r.strip_prefix(original))
            else {
                continue;
            };
            let reply_at = after_name.rfind(answer)?;
            let reply = &after_name[reply_at + answer.len()..];
            let reply = reply.strip_suffix('。').unwrap_or(reply);
            return Some((sender.to_string(), reply.to_string()));
        }
    }
    None
}

/// Take one row apart. `known_senders` are names already seen in this chat: they settle where
/// the name ends when a name or a message of the user's own contains a comma.
pub fn parse_row(value: &str, known_senders: &[String]) -> Item {
    let value = value.trim_end_matches(['\n', '\r']);
    if let Some(date) = parse_date(value) {
        return Item::Date(date);
    }
    let Some(c) = RE_TIME_TAIL.captures(value) else {
        return Item::Notice(value.trim().to_string());
    };
    let Some(time) = parse_time(&c) else {
        return Item::Notice(value.trim().to_string());
    };
    let body = c.name("body").map_or("", |m| m.as_str());
    if c.name("read").is_some() {
        // Only the user's own messages say whether they were read, and those have no name
        // in front: all of it is the text.
        let text = if body.is_empty() {
            MEDIA_PLACEHOLDER
        } else {
            body
        };
        return Item::Message {
            sender: Sender::Me,
            text: text.to_string(),
            time,
        };
    }
    if let Some((sender, text)) = parse_reply(body) {
        return Item::Message {
            sender: Sender::of(&sender),
            text,
            time,
        };
    }
    // The longest known name that starts the row wins.
    let known = known_senders
        .iter()
        .filter(|name| {
            body.strip_prefix(name.as_str())
                .is_some_and(|rest| rest.starts_with(", "))
        })
        .max_by_key(|name| name.len());
    let (sender, text) = match known {
        Some(name) => (name.clone(), body[name.len() + 2..].to_string()),
        None => match body.split_once(", ") {
            Some((sender, text)) => (sender.to_string(), text.to_string()),
            None => (String::new(), body.to_string()),
        },
    };
    let text = if text.is_empty() {
        MEDIA_PLACEHOLDER.to_string()
    } else {
        text
    };
    Item::Message {
        sender: Sender::of(&sender),
        text,
        time,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    fn message(sender: &str, text: &str, h: u32, m: u32) -> Item {
        Item::Message {
            sender: Sender::of(sender),
            text: text.to_string(),
            time: time(h, m),
        }
    }

    #[test]
    fn a_row_is_sender_text_and_time() {
        assert_eq!(
            parse_row("Alice, 晚上八點見, 下午 7:41", &[]),
            message("Alice", "晚上八點見", 19, 41)
        );
        assert_eq!(
            parse_row("Alice, ok, 上午 12:05", &[]),
            message("Alice", "ok", 0, 5)
        );
        assert_eq!(
            parse_row("Alice, ok, 下午 12:05", &[]),
            message("Alice", "ok", 12, 5)
        );
        assert_eq!(
            parse_row("Alice, ok, 21:30", &[]),
            message("Alice", "ok", 21, 30)
        );
        assert_eq!(
            parse_row("Alice, ok, 9:30 PM", &[]),
            message("Alice", "ok", 21, 30)
        );
    }

    #[test]
    fn a_message_of_the_users_own_says_whether_it_was_read() {
        assert_eq!(
            parse_row("好, 我到了, 下午 9:41, 已讀", &[]),
            message("", "好, 我到了", 21, 41)
        );
        assert_eq!(
            parse_row("ok, 上午 9:05, 已讀 3", &[]),
            message("", "ok", 9, 5)
        );
        assert_eq!(
            parse_row("on my way, 9:05 PM, Read", &[]),
            message("", "on my way", 21, 5)
        );
        // Not read yet: nothing tells it from a row of somebody else but the missing name.
        assert_eq!(parse_row("ok, 上午 9:05", &[]), message("", "ok", 9, 5));
    }

    #[test]
    fn commas_in_the_text_stay_in_the_text() {
        assert_eq!(
            parse_row("Alice, one, two, three, 下午 1:00", &[]),
            message("Alice", "one, two, three", 13, 0)
        );
    }

    #[test]
    fn a_known_name_with_a_comma_is_kept_whole() {
        let known = vec!["Wang, Alice".to_string(), "Wang".to_string()];
        assert_eq!(
            parse_row("Wang, Alice, hi, 下午 1:00", &known),
            message("Wang, Alice", "hi", 13, 0)
        );
    }

    #[test]
    fn a_row_without_text_is_a_photo_sticker_or_file() {
        assert_eq!(
            parse_row("Alice, , 上午 2:25", &[]),
            message("Alice", MEDIA_PLACEHOLDER, 2, 25)
        );
    }

    #[test]
    fn a_reply_keeps_only_what_was_answered() {
        let row = "Bob回覆Alice的訊息。Alice的原始訊息：還在嗎。回覆內容：在。, 下午 11:35";
        assert_eq!(parse_row(row, &[]), message("Bob", "在", 23, 35));
        // "回覆" inside a name and inside the quoted text
        let row =
            "回覆王回覆Al的訊息。Al的原始訊息：請回覆。回覆內容：好。回覆內容：收到。, 上午 9:00";
        assert_eq!(parse_row(row, &[]), message("回覆王", "收到", 9, 0));
    }

    #[test]
    fn day_dividers_and_notices() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        assert_eq!(parse_row("2026年12月27日", &[]), Item::Date(day));
        assert_eq!(parse_row("2026/12/27（日）", &[]), Item::Date(day));
        assert_eq!(parse_row("Sun, Dec 27, 2026", &[]), Item::Date(day));
        assert_eq!(
            parse_row("Alice已收回訊息", &[]),
            Item::Notice("Alice已收回訊息".to_string())
        );
    }

    #[test]
    fn a_phone_words_times_and_days_its_own_way() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        assert_eq!(parse_clock("9:41\u{202f}PM"), Some(time(21, 41)));
        assert_eq!(parse_clock("下午 9:41"), Some(time(21, 41)));
        assert_eq!(parse_clock("21:41"), Some(time(21, 41)));
        assert_eq!(parse_clock("12/24"), None);
        assert_eq!(parse_day("Today", today), Some(Item::Date(today)));
        assert_eq!(parse_day("昨天", today), today.pred_opt().map(Item::Date));
        assert_eq!(parse_day("10:44\u{202f}PM", today), Some(Item::Date(today)));
        let without_year = Some(Item::DayWithoutYear { month: 12, day: 24 });
        assert_eq!(parse_day("12/24", today), without_year);
        assert_eq!(parse_day("Thu, Dec 24", today), without_year);
        assert_eq!(parse_day("12月24日(四)", today), without_year);
        assert_eq!(
            parse_day("Thu, Dec 24, 2025", today),
            NaiveDate::from_ymd_opt(2025, 12, 24).map(Item::Date)
        );
        assert_eq!(parse_day("see you", today), None);
        assert_eq!(parse_day("13/40", today), None);
        assert_eq!(
            latest_not_after(12, 24, today),
            NaiveDate::from_ymd_opt(2026, 12, 24)
        );
        assert_eq!(
            latest_not_after(12, 30, today),
            NaiveDate::from_ymd_opt(2025, 12, 30)
        );
        assert_eq!(
            latest_not_after(2, 29, today),
            NaiveDate::from_ymd_opt(2024, 2, 29)
        );
    }

    #[test]
    fn text_over_several_lines() {
        assert_eq!(
            parse_row("Alice, first\nsecond, 下午 1:00", &[]),
            message("Alice", "first\nsecond", 13, 0)
        );
    }
}
