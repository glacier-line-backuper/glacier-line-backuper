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
    /// A message whose time could not be told, though all of it was in view (read from a
    /// picture, a time may not be found or not be read): it is kept, with the time of the
    /// message after it, rather than left out.
    Untimed { sender: Sender, text: String },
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
    /// Whose it is the row does not tell at all: it is said to be unknown, never taken for
    /// the user's own.
    Unknown,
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
/// What LINE for Windows adds after the time of a message that has answers in a thread of
/// its own: how many there are (with the number set in bold), or that they can be looked at.
static RE_THREAD_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:, 查看討論串內的訊息|, <b><font color=[^>]*>[^<]*</font></b>[^,<]{0,16})$")
        .unwrap()
});

static RE_CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:(?P<pre>上午|下午|午前|午後|凌晨|清晨|早上|中午|晚上|午夜|AM|PM|am|pm) ?)?(?P<h>\d{1,2}):(?P<min>\d{2})(?: ?(?P<post>AM|PM|am|pm))?$",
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
    // Thai has a word for the hour after the time: `13:46 น.`.
    let text = text.strip_suffix("น.").unwrap_or(&text).trim_end();
    parse_time(&RE_CLOCK.captures(text)?)
}

static RE_MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<m>\d{1,2})\s?[月/.]\s?(?P<d>\d{1,2})日?(?:\s*[(（]?[^\d\s]{1,4}[)）]?)?$")
        .unwrap()
});

static RE_MONTH_DAY_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[A-Za-z]{3,9},?\s+)?(?P<mon>[A-Za-z]{3,9})\.?\s+(?P<d>\d{1,2})$").unwrap()
});

/// `24 Dec`, `Thu, 24 December 2025`: English where the day comes first.
static RE_DAY_MONTH_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[A-Za-z]{3,9},?\s+)?(?P<d>\d{1,2})\s+(?P<mon>[A-Za-z]{3,9})\.?(?:,?\s+(?P<y>20\d{2}))?$",
    )
    .unwrap()
});

/// `อา. 27 ธ.ค.`, with or without a year, which may be counted the Thai way (543 more).
static RE_DAY_MONTH_TH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[^\d\s]+\s+)?(?P<d>\d{1,2})\s+(?P<mon>[\u{0e00}-\u{0e7f}.]+)(?:\s+(?P<y>2[05]\d{2}))?$",
    )
    .unwrap()
});

fn thai_month(name: &str) -> Option<u32> {
    const MONTHS: [(&str, &str); 12] = [
        ("ม.ค.", "มกราคม"),
        ("ก.พ.", "กุมภาพันธ์"),
        ("มี.ค.", "มีนาคม"),
        ("เม.ย.", "เมษายน"),
        ("พ.ค.", "พฤษภาคม"),
        ("มิ.ย.", "มิถุนายน"),
        ("ก.ค.", "กรกฎาคม"),
        ("ส.ค.", "สิงหาคม"),
        ("ก.ย.", "กันยายน"),
        ("ต.ค.", "ตุลาคม"),
        ("พ.ย.", "พฤศจิกายน"),
        ("ธ.ค.", "ธันวาคม"),
    ];
    MONTHS
        .iter()
        .position(|(short, long)| name == *short || name == *long)
        .map(|at| at as u32 + 1)
}

/// The day of the forms in which the month comes after it, and the year if it is told.
fn day_then_month(text: &str) -> Option<(Option<i32>, u32, u32)> {
    let (c, month) = match RE_DAY_MONTH_EN.captures(text) {
        Some(c) => {
            let month = month_by_name(&c["mon"])?;
            (c, month)
        }
        None => {
            let c = RE_DAY_MONTH_TH.captures(text)?;
            let month = thai_month(&c["mon"])?;
            (c, month)
        }
    };
    let year = match c.name("y") {
        Some(year) => {
            let year: i32 = year.as_str().parse().ok()?;
            Some(if year > 2400 { year - 543 } else { year })
        }
        None => None,
    };
    Some((year, month, c["d"].parse().ok()?))
}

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
    if let Some((year, month, day)) = day_then_month(&text) {
        return match year {
            Some(year) => NaiveDate::from_ymd_opt(year, month, day).map(Item::Date),
            None => NaiveDate::from_ymd_opt(2024, month, day)
                .map(|_| Item::DayWithoutYear { month, day }),
        };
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
        // (An iPad tells the time of day in the words of its system, of which Chinese has more.)
        Some("上午" | "午前" | "AM" | "am" | "凌晨" | "清晨" | "早上" | "午夜") => {
            hour %= 12
        }
        // 11:30, 12:30 and 1:30 are all told as noon.
        Some("中午") if hour < 11 => hour += 12,
        Some("晚上") => hour = hour % 12 + 12,
        Some("下午" | "午後" | "PM" | "pm") => hour = hour % 12 + 12,
        _ => {}
    }
    NaiveTime::from_hms_opt(hour, minute, 0)
}

/// `A回覆B的訊息。B的原始訊息：...。回覆內容：...。` → (A, the reply). A reply of the user's own
/// has no name in front (`own`): then A is empty.
fn parse_reply(body: &str, own: bool) -> Option<(String, String)> {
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
            // (The name of the quoted sender is left out both times where LINE no longer
            // knows it.)
            if sender.is_empty() != own {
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
            // An answer without words is a sticker or a photo.
            let reply = if reply.is_empty() {
                MEDIA_PLACEHOLDER
            } else {
                reply
            };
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
    // A message with answers in a thread says so after its time: without that it is a
    // message like any other. Only where a time is left at the end is anything taken off.
    let mut without = value;
    while let Some(tail) = RE_THREAD_TAIL.find(without) {
        without = &without[..tail.start()];
    }
    let value = if without.len() < value.len() && RE_TIME_TAIL.is_match(without) {
        without
    } else {
        value
    };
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
        let text = match parse_reply(body, true) {
            Some((_, reply)) => reply,
            None if body.is_empty() => MEDIA_PLACEHOLDER.to_string(),
            None => body.to_string(),
        };
        return Item::Message {
            sender: Sender::Me,
            text: media_label(&text).unwrap_or(text),
            time,
        };
    }
    // A reply of the user's own that nobody has read yet has neither a name nor a mark.
    if let Some((sender, text)) = parse_reply(body, false).or_else(|| parse_reply(body, true)) {
        return Item::Message {
            sender: Sender::of(&sender),
            text,
            time,
        };
    }
    // The card of an album one filled oneself begins with what LINE writes on it.
    static RE_OWN_ALBUM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d+個項目已新增至相簿。(?:, |$)").unwrap());
    if RE_OWN_ALBUM.is_match(body) {
        return Item::Message {
            sender: Sender::Me,
            text: body.to_string(),
            time,
        };
    }
    // The record of a call has no name in front, whoever made it.
    if tells_a_call(body) {
        return Item::Message {
            sender: Sender::Unknown,
            text: body.to_string(),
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
        text: media_label(&text).unwrap_or(text),
        time,
    }
}

/// Whether a row without a name is, or may be, the record of a call: LINE tells how it went or
/// how long it was, and not who made it.
fn tells_a_call(body: &str) -> bool {
    static RE_CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^(?:☎ ?)?(?:(?:(?:語音|視訊)?通話(?:時間)?|通話時間|call time|(?:voice |video )?call)[ ,:：]*)?(?:(?:\d{1,2}:)?\d{1,2}:\d{2}|(?:已)?取消(?:通話)?|未接來電|無應答|無人接聽|忙線中?|不在着信|キャンセル|応答なし|cancel(?:l?ed)?(?: call)?|missed(?: (?:voice |video )?call)?|no answer|busy)$",
        )
        .unwrap()
    });
    RE_CALL.is_match(body)
}

/// A photo, a video or a sticker as LINE for Windows tells it: the word for it, alone or
/// with the name of its file after a comma (`照片, 1.jpeg`). Written as the other readers
/// write it, `[照片]`. Words of a person after the comma are left as they are: a file's
/// name has a digit or a dot and no letter of Chinese or Japanese.
///
/// LINE for Mac says more: that one is no longer kept (`照片, 已過期`), how long a video is
/// (`影片訊息, 影片長度，12秒, 已過期`), and of a picture of the screen its file's name with the
/// hour in words (`照片, 截圖 2026-01-02 凌晨1.02.03.png`).
fn media_label(text: &str) -> Option<String> {
    static RE_MAC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:(?P<photo>照片)|(?P<video>影片)(?:訊息)?)(?:, (?:已過期|影片長度，(?:\d+(?:小時|分鐘|分|秒) ?)+|[^,，]{0,24}\d[^,，]*\.(?i:png|jpe?g|heic|gif|webp|mp4|mov)))+$",
        )
        .unwrap()
    });
    if let Some(told) = RE_MAC.captures(text) {
        let word = if told.name("photo").is_some() {
            "照片"
        } else {
            "影片"
        };
        return Some(format!("[{word}]"));
    }
    const WORDS: [&str; 3] = ["照片", "影片", "貼圖"];
    let word = WORDS.iter().find(|word| text.starts_with(**word))?;
    let rest = &text[word.len()..];
    let of_a_file = |name: &str| {
        !name.is_empty()
            && name.chars().any(|c| c.is_ascii_digit() || c == '.')
            && name.chars().all(|c| c.is_ascii_graphic() || c == ' ')
    };
    (rest.is_empty() || rest.strip_prefix(", ").is_some_and(of_a_file)).then(|| format!("[{word}]"))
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
    fn the_times_of_day_of_an_ipad_are_known() {
        let at = |text: &str| parse_clock(text).map(|t| t.format("%H:%M").to_string());
        for (told, is) in [
            ("凌晨12:05", "00:05"),
            ("凌晨4:59", "04:59"),
            ("清晨5:00", "05:00"),
            ("上午8:22", "08:22"),
            ("中午11:30", "11:30"),
            ("中午12:30", "12:30"),
            ("中午1:10", "13:10"),
            ("下午1:03", "13:03"),
            ("晚上7:00", "19:00"),
            ("晚上11:59", "23:59"),
            ("午夜12:00", "00:00"),
        ] {
            assert_eq!(at(told).as_deref(), Some(is), "{told}");
        }
        assert_eq!(at("已讀8:22"), None);
    }

    #[test]
    fn a_reply_to_somebody_line_no_longer_names_is_not_ones_own() {
        assert_eq!(
            parse_row(
                "Alice回覆的訊息。的原始訊息：。回覆內容：see you。, 下午 7:33",
                &[]
            ),
            message("Alice", "see you", 19, 33)
        );
        assert_eq!(
            parse_row(
                "Alice回覆Bob的訊息。Bob的原始訊息：hi。回覆內容：。, 下午 7:33",
                &[]
            ),
            message("Alice", MEDIA_PLACEHOLDER, 19, 33)
        );
    }

    #[test]
    fn whose_a_call_was_is_not_made_up() {
        let unknown = |text: &str| Item::Message {
            sender: Sender::Unknown,
            text: text.to_string(),
            time: time(20, 50),
        };
        for call in [
            "取消",
            "未接來電",
            "無應答",
            "10:05",
            "1:02:03",
            "通話時間 0:12",
            "Missed call",
        ] {
            assert_eq!(parse_row(&format!("{call}, 下午 8:50"), &[]), unknown(call));
        }
        // With a name, or with the mark that it was read, it is told.
        assert_eq!(
            parse_row("Alice, 取消, 下午 8:50", &[]),
            message("Alice", "取消", 20, 50)
        );
        assert_eq!(
            parse_row("取消, 下午 8:50, 已讀", &[]),
            message("", "取消", 20, 50)
        );
        assert_eq!(
            parse_row("取消那個, 下午 8:50", &[]),
            message("", "取消那個", 20, 50)
        );
    }

    #[test]
    fn the_card_of_an_album_of_ones_own_has_no_name() {
        let card = "2個項目已新增至相簿。, 顯示相簿";
        assert_eq!(
            parse_row(&format!("{card}, 下午 1:43"), &[]),
            message("", card, 13, 43)
        );
        assert_eq!(
            parse_row(&format!("Alice, {card}, 下午 1:43"), &[]),
            message("Alice", card, 13, 43)
        );
    }

    #[test]
    fn a_message_with_answers_in_a_thread_is_a_message() {
        assert_eq!(
            parse_row("阿明, 明天見, 下午 9:05, 查看討論串內的訊息", &[]),
            message("阿明", "明天見", 21, 5)
        );
        assert_eq!(
            parse_row(
                "阿明, 明天見, 下午 9:05, <b><font color='#07b53b'>12</font></b>則訊息",
                &[]
            ),
            message("阿明", "明天見", 21, 5)
        );
        // Both at once, and on a message of one's own.
        assert_eq!(
            parse_row(
                "好, 上午 8:00, 已讀 3, <b><font color='#07b53b'>2</font></b>則訊息, 查看討論串內的訊息",
                &[]
            ),
            Item::Message {
                sender: Sender::Me,
                text: "好".to_string(),
                time: time(8, 0),
            }
        );
        // Words that only look like it, with no time before them, stay what they are.
        assert_eq!(
            parse_row("阿明已將聊天室設為, 查看討論串內的訊息", &[]),
            Item::Notice("阿明已將聊天室設為, 查看討論串內的訊息".to_string())
        );
        // A message that says those words is not cut.
        assert_eq!(
            parse_row("阿明, 請, 查看討論串內的訊息, 下午 9:05", &[]),
            message("阿明", "請, 查看討論串內的訊息", 21, 5)
        );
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
    fn a_reply_of_the_users_own_keeps_only_what_was_answered_too() {
        let body = "回覆Alice的訊息。Alice的原始訊息：還在嗎。\n在嗎。回覆內容：在。";
        for row in [
            format!("{body}, 下午 11:35, 已讀 3"),
            format!("{body}, 下午 11:35"),
        ] {
            let Item::Message { sender, text, .. } = parse_row(&row, &[]) else {
                panic!("no message");
            };
            assert_eq!((sender, text.as_str()), (Sender::Me, "在"));
        }
    }

    #[test]
    fn a_photo_told_with_the_name_of_its_file_is_written_as_a_photo() {
        let text = |row: &str| match parse_row(row, &[]) {
            Item::Message { text, .. } => text,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            text("Alice, 照片, messageImage_1766000000000.jpg, 下午 1:02"),
            "[照片]"
        );
        assert_eq!(text("Alice, 照片, 1.jpeg, 下午 1:02"), "[照片]");
        assert_eq!(text("Alice, 照片, 下午 1:02"), "[照片]");
        assert_eq!(text("Alice, 影片, 17983743821234567, 下午 1:02"), "[影片]");
        // LINE for Mac.
        assert_eq!(text("Alice, 照片, 已過期, 下午 1:02"), "[照片]");
        assert_eq!(
            text("Alice, 影片訊息, 影片長度，12秒, 已過期, 下午 1:02"),
            "[影片]"
        );
        assert_eq!(
            text("Alice, 影片訊息, 影片長度，1分 5秒, 下午 1:02"),
            "[影片]"
        );
        assert_eq!(
            text("Alice, 照片, 截圖 2026-01-02 凌晨1.02.03.png, 下午 1:02"),
            "[照片]"
        );
        // What a person wrote stays.
        assert_eq!(
            text("Alice, 照片, 已過期了嗎, 下午 1:02"),
            "照片, 已過期了嗎"
        );
        assert_eq!(text("Alice, 照片, 我等等傳, 下午 1:02"), "照片, 我等等傳");
        assert_eq!(text("Alice, 照片拍得很好, 下午 1:02"), "照片拍得很好");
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
    fn days_and_times_in_the_forms_of_other_languages() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let day = |text| parse_day(text, today);
        let on = |month, day| Some(Item::DayWithoutYear { month, day });
        let full = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).map(Item::Date);
        assert_eq!(day("อา. 27 ธ.ค."), on(12, 27));
        assert_eq!(day("ส. 7 มี.ค. 2569"), full(2026, 3, 7));
        assert_eq!(day("ส. 7 มี.ค. 2026"), full(2026, 3, 7));
        assert_eq!(day("Thu, 24 Dec"), on(12, 24));
        assert_eq!(day("Thu, 24 December 2025"), full(2025, 12, 24));
        assert_eq!(day("12月28日(月)"), on(12, 28));
        assert_eq!(day("12月27日 週日"), on(12, 27));
        // Not a month, and not a day that is.
        assert_eq!(day("อา. 27 xx"), None);
        assert_eq!(day("Thu, 24 Abc"), None);
        assert_eq!(parse_clock("13:46 น."), Some(time(13, 46)));
        assert_eq!(parse_clock("01:49 น."), Some(time(1, 49)));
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
