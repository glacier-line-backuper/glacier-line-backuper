//! What the chat list said about each chat when it was last read, so that a chat nothing was
//! written in since is not read again.
//!
//! Kept in a file the program that starts the reader names. Titles and messages are not in it:
//! only numbers worked out from them, and the day and time the chat list showed.

use crate::line::ChatRow;
use crate::line::parse::{self, Item};
use anyhow::Result;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// What a row of the chat list said about its chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// A number worked out from the latest message as the row shows it.
    content: String,
    /// When the latest message was written, in the row's own words.
    when: String,
    /// The day that means, where it can be told.
    day: Option<NaiveDate>,
    /// How many chats whose rows say all this were read: some have the same title.
    #[serde(default = "one")]
    times: usize,
}

fn one() -> usize {
    1
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    version: u32,
    /// The ways the chats were read. Another way is another reading: nothing is known then.
    #[serde(default)]
    ways: String,
    chats: BTreeMap<String, Mark>,
}

/// The chats that were read before, and what their rows said then.
#[derive(Default)]
pub struct Known {
    path: Option<PathBuf>,
    ways: String,
    chats: BTreeMap<String, Mark>,
}

/// A number that stays the same for the same text, whichever version of this program works it
/// out (FNV-1a).
fn number_of(text: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn bare_number(field: &str) -> bool {
    !field.is_empty()
        && field
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == '+')
}

/// What tells a row's chat, and what the row says about it. `None` for a row that does not show
/// its latest message: such a chat is read every time.
pub fn mark_of(row: &ChatRow, today: NaiveDate) -> Option<(String, Mark)> {
    let fields = row.fields();
    if fields.len() < 3 {
        return None;
    }
    let when = fields.last()?.trim().to_string();
    // Counts (members, unread messages) change without a new message.
    let said: Vec<&str> = fields[1..fields.len() - 1]
        .iter()
        .map(String::as_str)
        .filter(|field| !bare_number(field))
        .collect();
    let day = match parse::parse_day(&when, today) {
        Some(Item::Date(date)) => Some(date),
        Some(Item::DayWithoutYear { month, day }) => parse::latest_not_after(month, day, today),
        _ => None,
    };
    Some((
        number_of(row.title_hint()),
        Mark {
            content: number_of(&said.join("\u{1f}")),
            when,
            day,
            times: 1,
        },
    ))
}

/// The day of the latest message, as the row tells it: by its time where it is of today.
pub fn day_of(row: &ChatRow, today: NaiveDate) -> Option<NaiveDate> {
    mark_of(row, today)?.1.day
}

impl Mark {
    /// Whether a row that says `now` shows the same latest message as when this was noted.
    fn same_as(&self, now: &Mark, today: NaiveDate) -> bool {
        if self.content != now.content {
            return false;
        }
        match (self.day, now.day) {
            // A message of today shows its time: another one with the same words has another.
            // On later days the row words the day differently, though nothing was written.
            (Some(then), Some(day)) => then == day && (day != today || self.when == now.when),
            _ => self.when == now.when,
        }
    }
}

impl Known {
    /// Read the file; one that is missing or cannot be read means nothing is known, and so
    /// does one of a run that read in other `ways`.
    pub fn load(path: Option<PathBuf>, ways: &str) -> Self {
        let chats = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .filter(|stored| stored.version == 1 && stored.ways == ways)
            .map(|stored| stored.chats)
            .unwrap_or_default();
        Self {
            path,
            ways: ways.to_string(),
            chats,
        }
    }

    /// Whether the chat of this row was read when its row said what it says now. Where more
    /// rows say the same (`alike`) than were read then, nothing tells which of them is new.
    pub fn unchanged(&self, row: &ChatRow, today: NaiveDate, alike: usize) -> bool {
        self.path.is_some()
            && mark_of(row, today).is_some_and(|(key, now)| {
                self.chats
                    .get(&key)
                    .is_some_and(|m| m.same_as(&now, today) && m.times >= alike)
            })
    }

    /// Note that the chat of this row, and so many `times` chats in all that look like it, are
    /// read as far as the row tells, and keep that.
    pub fn note(&mut self, row: &ChatRow, today: NaiveDate, times: usize) -> Result<()> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let Some((key, mut mark)) = mark_of(row, today) else {
            return Ok(());
        };
        mark.times = times;
        self.chats.insert(key, mark);
        let stored = Stored {
            version: 1,
            ways: self.ways.clone(),
            chats: self.chats.clone(),
        };
        // Under another name first: a file cut short would be read as "nothing is known".
        let partial = path.with_extension("part");
        std::fs::write(&partial, serde_json::to_vec(&stored)?)?;
        std::fs::rename(&partial, &path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    #[test]
    fn a_chat_nothing_was_written_in_is_known_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("known.json");
        let mut known = Known::load(Some(path.clone()), "");
        let row = ChatRow::of_label(0, "讀書會, 12, 明天見, 下午 9:41");
        assert!(!known.unchanged(&row, day(27), 1));
        known.note(&row, day(27), 1).unwrap();

        let known = Known::load(Some(path.clone()), "");
        assert!(known.unchanged(&row, day(27), 1));
        // Unread and member counts are not messages.
        let counted = ChatRow::of_label(0, "讀書會, 13, 2, 明天見, 下午 9:41");
        assert!(known.unchanged(&counted, day(27), 1));
        // The same words at another time are another message.
        let again = ChatRow::of_label(0, "讀書會, 12, 明天見, 下午 9:55");
        assert!(!known.unchanged(&again, day(27), 1));
        let other = ChatRow::of_label(0, "讀書會, 12, 好, 下午 9:41");
        assert!(!known.unchanged(&other, day(27), 1));
        // The day after, the row says "yesterday" for the same message.
        let later = ChatRow::of_label(0, "讀書會, 12, 明天見, 昨天");
        assert!(known.unchanged(&later, day(28), 1));
        // ... but a time means a new message of that day.
        assert!(!known.unchanged(&row, day(28), 1));
        // Two chats that look alike: one of them was not read yet.
        assert!(!known.unchanged(&row, day(27), 2));
        // Neither titles nor messages are in the file.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("讀書會") && !text.contains("明天見"));
    }

    #[test]
    fn without_a_file_every_chat_is_read() {
        let mut known = Known::load(None, "");
        let row = ChatRow::of_label(0, "A, hello, 2026/12/20");
        known.note(&row, day(27), 1).unwrap();
        assert!(!known.unchanged(&row, day(27), 1));
        // A row that does not show its latest message is never taken as read.
        assert!(mark_of(&ChatRow::of_label(0, "A"), day(27)).is_none());
    }
}
