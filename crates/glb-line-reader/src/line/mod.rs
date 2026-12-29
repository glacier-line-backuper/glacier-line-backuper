//! LINE's screens, and how the chats are read off them.

pub mod parse;
pub mod phone;

use crate::control::Control;
use crate::known::Known;
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result};
use chrono::NaiveDate;
use parse::{Item, Sender};
use regex::Regex;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// What LINE for computers calls the menu item that saves a chat as a text file, in its
/// languages.
pub const SAVE_CHAT_LABELS: [&str; 8] = [
    "儲存聊天",
    "保存聊天",
    "Save chat",
    "Save Chat",
    "トーク履歴を保存",
    "トークを保存",
    "บันทึกแชท",
    "대화 저장",
];

/// A chat as the chat list shows it.
#[derive(Debug, Clone)]
pub struct ChatRow {
    pub handle: usize,
    /// What tells the row from the others. On a computer LINE's one-sentence description of
    /// the row: title, member count, unread count, the latest message, its date.
    pub label: String,
    fields: Vec<String>,
    /// The title, where the app tells it apart from the rest.
    pub(crate) title: Option<String>,
    /// Whether the row shows unread messages, where the app tells.
    pub(crate) unread: Option<bool>,
    pub(crate) last: Option<NaiveDate>,
}

impl ChatRow {
    /// A row that is known by one sentence only.
    fn described(node: &Node) -> Self {
        Self::of_label(node.handle, node.text())
    }

    pub(crate) fn of_label(handle: usize, label: &str) -> Self {
        let fields: Vec<String> = label.split(", ").map(str::to_string).collect();
        Self {
            handle,
            last: fields.iter().rev().find_map(|f| parse::parse_date(f)),
            fields,
            label: label.to_string(),
            title: None,
            unread: None,
        }
    }

    /// The parts of a one-sentence description; none where the app tells the parts itself.
    pub(crate) fn fields(&self) -> &[String] {
        &self.fields
    }

    /// The title, as far as the row lets it be told from the rest.
    pub fn title_hint(&self) -> &str {
        match &self.title {
            Some(title) => title,
            None => self.fields.first().map_or("", String::as_str),
        }
    }

    /// Whether this is the chat with that title.
    pub fn is_titled(&self, title: &str) -> bool {
        match &self.title {
            Some(own) => own == title,
            None => self.label == title || self.label.starts_with(&format!("{title}, ")),
        }
    }

    /// The day of the latest message, when the row tells it.
    pub fn last_date(&self) -> Option<NaiveDate> {
        self.last
    }

    /// Whether the row may carry unread messages; opening the chat would mark them as read.
    /// In a one-sentence description a bare number is either that or the size of an open chat.
    pub fn may_have_unread(&self) -> bool {
        if let Some(unread) = self.unread {
            return unread;
        }
        let inner = &self.fields[1..self.fields.len().saturating_sub(1).max(1)];
        inner.iter().any(|f| {
            !f.is_empty()
                && f.chars()
                    .all(|c| c.is_ascii_digit() || c == ',' || c == '+')
        })
    }
}

/// The parts of LINE's main window.
pub struct Window<'a> {
    pub chat_list: Option<&'a Node>,
    pub message_list: Option<&'a Node>,
    /// The title of the open chat.
    pub title: Option<String>,
    /// What to press to get to the chat list, where it is on a screen of its own.
    pub chats_tab: Option<usize>,
}

static RE_TITLE_COUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?s)(.+?), [\d,]+ ?(?:人|名|members?)?$").unwrap());

fn strip_member_count(label: &str) -> String {
    match RE_TITLE_COUNT.captures(label) {
        Some(c) => c[1].to_string(),
        None => label.to_string(),
    }
}

impl<'a> Window<'a> {
    /// Tell the parts of the window: on a phone by the names of the elements, on a computer by
    /// where they are (the chat list is the left list, the messages the right one, the title
    /// the first named button above the messages).
    pub fn of(root: &'a Node) -> Self {
        if let Some(window) = phone::window(root) {
            return window;
        }
        let all = root.walk();
        let mut lists: Vec<&Node> = all
            .iter()
            .copied()
            .filter(|n| n.role == Role::List && n.frame.width > 50.0 && n.frame.height > 50.0)
            .collect();
        lists.sort_by(|a, b| a.frame.x.total_cmp(&b.frame.x));
        let chat_list = lists.first().copied();
        // Right of the chat list a chat may have more lists than its messages (the strip with
        // an announcement at its top is one): the messages are the highest of them.
        let message_list = lists[lists.len().min(1)..]
            .iter()
            .copied()
            .max_by(|a, b| a.frame.height.total_cmp(&b.frame.height));
        let title = message_list.and_then(|messages| {
            all.iter()
                .filter(|n| {
                    n.role == Role::Button
                        && !n.text().is_empty()
                        && n.frame.bottom() <= messages.frame.y + 1.0
                        && n.frame.x >= messages.frame.x
                })
                .min_by(|a, b| a.frame.x.total_cmp(&b.frame.x))
                .map(|n| strip_member_count(n.text()))
        });
        Self {
            chat_list,
            message_list,
            title,
            chats_tab: None,
        }
    }
}

impl Window<'_> {
    /// The field that searches the chats: the one right above the chat list.
    pub fn search_field(&self, root: &Node) -> Option<usize> {
        let chats = self.chat_list?;
        root.walk()
            .into_iter()
            .filter(|n| {
                n.role == Role::Edit
                    && n.frame.y < chats.frame.y
                    && n.frame.x >= chats.frame.x - 1.0
                    && n.frame.x < chats.frame.x + chats.frame.width
            })
            .max_by(|a, b| a.frame.y.total_cmp(&b.frame.y))
            .map(|n| n.handle)
    }

    /// The button that opens the menu of the open chat: the last one in the row of buttons
    /// right above the messages. (Further up there may be the buttons of the window itself.)
    pub fn menu_button(&self, root: &Node) -> Option<usize> {
        let messages = self.message_list?;
        let above: Vec<&Node> = root
            .walk()
            .into_iter()
            .filter(|n| {
                n.role == Role::Button
                    && n.frame.bottom() <= messages.frame.y + 1.0
                    && n.frame.x >= messages.frame.x
                    && n.frame.x < messages.frame.x + messages.frame.width
            })
            .collect();
        let lowest = above
            .iter()
            .map(|n| n.frame.bottom())
            .max_by(f64::total_cmp)?;
        above
            .into_iter()
            .filter(|n| n.frame.bottom() > lowest - 24.0)
            .max_by(|a, b| a.frame.x.total_cmp(&b.frame.x))
            .map(|n| n.handle)
    }
}

/// The chat a row of the chat list stands for.
fn chat_row(row: &Node, today: NaiveDate) -> Option<ChatRow> {
    phone::chat_row(row, today).or_else(|| {
        row.walk()
            .into_iter()
            .find(|n| n.role == Role::Button && !n.text().is_empty())
            .map(ChatRow::described)
    })
}

/// What a row of the message list says.
fn row_text(row: &Node) -> Option<&str> {
    row.walk()
        .into_iter()
        .find(|n| n.role == Role::Text && !n.text().is_empty())
        .map(|n| n.text())
}

/// What one row of a chat holds.
#[derive(Debug, Clone, PartialEq)]
enum Entry {
    /// LINE's one-sentence description of the row, still to be taken apart.
    Sentence(String),
    Item(Item),
    /// A part of a message whose row was cut off by the edge of the list: the upper part
    /// (`upper`), with the sender, or the lower one, with the time. See [`Strip::oldest_first`].
    Piece {
        upper: bool,
        piece: phone::Piece,
    },
}

/// A row as it was seen in one look at a list.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    /// What the row reads as: rows are told apart and found again by it.
    text: String,
    top: f64,
    height: f64,
    entry: Entry,
}

impl Seen {
    /// Whether the whole row was in view. Of a row cut off by the edge of the list only one
    /// end is where it seems to be: the upper end of an upper part, the lower end of a lower
    /// one.
    fn whole(&self) -> bool {
        !matches!(self.entry, Entry::Piece { .. })
    }

    /// The end of the row that is where it seems to be.
    fn anchor(&self) -> f64 {
        match self.entry {
            Entry::Piece { upper: false, .. } => self.top + self.height,
            _ => self.top,
        }
    }

    /// The day this row starts, if it is a day divider.
    fn day(&self, today: NaiveDate) -> Option<NaiveDate> {
        match &self.entry {
            Entry::Sentence(text) => parse::parse_date(text),
            Entry::Item(Item::Date(date)) => Some(*date),
            Entry::Item(Item::DayWithoutYear { month, day }) => {
                parse::latest_not_after(*month, *day, today)
            }
            Entry::Item(_) | Entry::Piece { .. } => None,
        }
    }
}

/// Which rows at the edges of a list to take.
#[derive(Clone, Copy)]
struct Edges {
    top: bool,
    bottom: bool,
}

/// What is known of the place where the rows are read.
#[derive(Clone, Copy)]
struct View {
    list: Frame,
    screen_width: f64,
    today: NaiveDate,
}

fn seen(rows: &[Node], view: View, edges: Edges) -> Vec<Seen> {
    let mut all = Vec::new();
    for row in rows {
        let found = phone::entries(row, view.today, view.screen_width);
        if found.is_empty() {
            // Of a phone's row too little may be in view to tell what it is (the count of
            // its reactions alone): that is no sentence about a row.
            if phone::is_row(row) {
                continue;
            }
            if let Some(text) = row_text(row) {
                all.push(Seen {
                    text: text.to_string(),
                    top: row.frame.y,
                    height: row.frame.height,
                    entry: Entry::Sentence(text.to_string()),
                });
            }
            continue;
        }
        for one in found {
            // A phone tells only the part of a row that is in view: a row cut off by the edge
            // of the list may lack its sender or its time, and its place is not its real one.
            let cut_at_top = one.frame.y <= view.list.y + 1.0;
            let cut_at_bottom = one.frame.bottom() >= view.list.bottom() - 1.0;
            if (cut_at_top && !edges.top) || (cut_at_bottom && !edges.bottom) {
                // Of a message what is in view is kept: one higher than the list is never
                // in view as a whole, and is put together from its parts in the end.
                if let Some(piece) = one.piece.filter(|_| cut_at_top != cut_at_bottom) {
                    all.push(Seen {
                        text: format!("part of {:?}", piece.said.as_ref().unwrap_or(&piece.text)),
                        top: one.frame.y,
                        height: one.frame.height,
                        entry: Entry::Piece {
                            upper: cut_at_bottom,
                            piece,
                        },
                    });
                }
                continue;
            }
            // A message whose time is not on screen (yet) is no line between messages.
            if one.piece.is_some() && matches!(one.item, Item::Notice(_)) {
                continue;
            }
            all.push(Seen {
                text: format!("{:?}", one.item),
                top: one.frame.y,
                height: one.frame.height,
                entry: Entry::Item(one.item),
            });
        }
    }
    all
}

/// A row with its place in the whole chat.
#[derive(Debug, Clone)]
struct Placed {
    /// Where the row's top is, counted in the units of the screen from where the first look
    /// had it.
    at: f64,
    height: f64,
    entry: Entry,
}

impl Placed {
    fn whole(&self) -> bool {
        !matches!(self.entry, Entry::Piece { .. })
    }
}

/// Lay what a list tells now over what it told before, both in the order of the chat: the
/// rows the two have in common are found by what they read as. Whether they had any in common;
/// if not, `now` is taken to be older, since the list is only ever moved towards its beginning.
fn laid_over(known: Vec<Seen>, now: Vec<Seen>) -> (Vec<Seen>, bool) {
    if known.is_empty() || now.is_empty() {
        return (if now.is_empty() { known } else { now }, true);
    }
    // Every pair of rows that read the same says by how many rows `now` begins before
    // `known`. What most pairs say holds: single rows may read differently from one time to
    // the next (how many have read a message), and rows that read the same (photos) say
    // several things.
    let mut votes: std::collections::HashMap<isize, usize> = std::collections::HashMap::new();
    let mut places: std::collections::HashMap<&str, Vec<usize>> = std::collections::HashMap::new();
    for (at, row) in now.iter().enumerate() {
        places.entry(row.text.as_str()).or_default().push(at);
    }
    for (at, row) in known.iter().enumerate() {
        for other in places.get(row.text.as_str()).into_iter().flatten() {
            *votes.entry(*other as isize - at as isize).or_default() += 1;
        }
    }
    let best = votes
        .iter()
        .max_by_key(|(ahead, count)| (**count, -ahead.abs()))
        .map(|(ahead, count)| (*ahead, *count));
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        let mut top: Vec<_> = votes.iter().map(|(a, c)| (*c, *a)).collect();
        top.sort_by(|a, b| b.cmp(a));
        top.truncate(4);
        eprintln!(
            "laid over: known {} now {} votes {top:?}",
            known.len(),
            now.len()
        );
    }
    if let Some((ahead, count)) = best
        && (count >= 3 || count == known.len().min(now.len()))
    {
        return if ahead >= 0 {
            // `now` begins `ahead` rows before `known`: it is taken as it is, and what
            // `known` holds beyond its end is kept.
            let have = now.len() - (ahead as usize).min(now.len());
            let mut all = now;
            all.extend(known.into_iter().skip(have));
            (all, true)
        } else {
            // `now` begins later: what `known` holds before it is kept.
            let before = ((-ahead) as usize).min(known.len());
            let end = before + now.len();
            let mut all: Vec<Seen> = known.iter().take(before).cloned().collect();
            all.extend(now);
            all.extend(known.into_iter().skip(end));
            (all, true)
        };
    }
    let mut all = now;
    all.extend(known);
    (all, false)
}

/// The rows of one chat, gathered from many looks at a list that is moved in between.
///
/// A list shows only the rows in view, and the same words may stand in several rows (three
/// photos in a row read the same). So the looks are joined by place, not by words: rows seen in
/// two looks tell how far the list has moved, and that puts every row of the new look in its
/// place.
#[derive(Default)]
struct Strip {
    rows: Vec<Placed>,
    /// Added to a row's place on screen to get its place in the chat.
    offset: f64,
    last: Vec<Seen>,
    /// Whether a look was taken in yet.
    begun: bool,
    /// Whether how far the list moved before the look to come is known from the device.
    sure: bool,
    /// How often a look shared no row with the one before, so that rows may be missing.
    gaps: usize,
}

const SAME_PLACE: f64 = 3.0;

impl Strip {
    /// How far the rows moved down the screen between the last look and this one.
    ///
    /// Every pair of rows that read the same proposes a distance. A distance is possible if it
    /// lays the two looks over each other without a contradiction: wherever both looks cover the
    /// same place, they show the same row. Among the possible ones the one nearest to `expected`
    /// wins, since rows that read the same (photos in a row) allow several.
    fn movement(&self, now: &[Seen], expected: f64) -> Option<f64> {
        let same = |a: &Seen, b: &Seen| match (&a.entry, &b.entry) {
            // Parts of a row are the same if they are the same end of it; how much of the
            // row is in view differs from look to look.
            (Entry::Piece { upper: a_upper, .. }, Entry::Piece { upper: b_upper, .. }) => {
                a.text == b.text && a_upper == b_upper
            }
            (Entry::Piece { .. }, _) | (_, Entry::Piece { .. }) => false,
            _ => a.text == b.text && (a.height - b.height).abs() < 1.0,
        };
        let span = |rows: &[Seen]| {
            let mut whole = rows.iter().filter(|r| r.whole());
            let first = whole.next().map_or(f64::INFINITY, |r| r.top);
            (first, whole.next_back().map_or(first, |r| r.top))
        };
        let (now_first, now_last) = span(now);
        let possible = |moved: f64| {
            self.last.iter().filter(|old| old.whole()).all(|old| {
                let at = old.top + moved;
                // A row that would lie outside the new look says nothing.
                at < now_first - SAME_PLACE
                    || at > now_last + SAME_PLACE
                    || now
                        .iter()
                        .any(|new| same(old, new) && (new.top - at).abs() < SAME_PLACE)
            })
        };
        let mut best: Option<f64> = None;
        for old in &self.last {
            for new in now.iter().filter(|new| same(old, new)) {
                let moved = new.anchor() - old.anchor();
                if possible(moved)
                    && best.is_none_or(|other| (moved - expected).abs() < (other - expected).abs())
                {
                    best = Some(moved);
                }
            }
        }
        best
    }

    /// By how much the place of this look is off, told by rows of it that are known already:
    /// the amount most of them agree on. Nothing if none is near where it should be.
    fn correction(&self, now: &[Seen]) -> f64 {
        const NEAR: f64 = 160.0;
        let mut votes: Vec<(f64, usize)> = Vec::new();
        for row in now.iter().filter(|row| row.whole()) {
            let at = row.top + self.offset;
            for known in self.rows.iter().filter(|known| {
                known.entry == row.entry
                    && (known.height - row.height).abs() < 1.0
                    && (known.at - at).abs() < NEAR
            }) {
                let off = known.at - at;
                match votes
                    .iter_mut()
                    .find(|(other, _)| (*other - off).abs() < SAME_PLACE)
                {
                    Some((_, count)) => *count += 1,
                    None => votes.push((off, 1)),
                }
            }
        }
        votes
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.abs().total_cmp(&a.0.abs())))
            .map_or(0.0, |(off, _)| off)
    }

    /// How far the rows moved since the last look, if this look can be joined to it.
    fn joins(&self, now: &[Seen], expected: f64) -> Option<f64> {
        if !self.begun {
            return Some(0.0);
        }
        let whole = |rows: &[Seen]| rows.iter().any(Seen::whole);
        self.movement(now, expected).or_else(|| {
            // In the middle of a message higher than the list no row is in view as a whole,
            // and nothing can be found again: the list then went as far as the finger did.
            // And where the device itself tells how far the list went, its word holds
            // whether rows are found again or not: rows read from a picture may read
            // differently each time.
            (self.sure || !whole(now) || !whole(&self.last)).then_some(expected)
        })
    }

    /// Take in one look. `expected` is how far the list was asked to move since the last one.
    /// Returns how far it did move (if that could be told) and how many rows are new.
    fn add(&mut self, now: Vec<Seen>, expected: f64) -> (Option<f64>, usize) {
        let found = self.begun.then(|| self.movement(&now, expected)).flatten();
        let moved = self.joins(&now, expected);
        self.begun = true;
        // Where the way the list went was only taken from the finger, the place may be off by
        // a little, and rows known already would be taken for new ones. They are looked for
        // near where they should be, and the place is set right by them.
        let guessed = moved.is_some() && found.is_none();
        match moved {
            Some(moved) => {
                self.offset -= moved;
                if guessed {
                    self.offset += self.correction(&now);
                }
            }
            None => {
                // Nothing in common with the last look: put this one clear of everything known,
                // on the side the list was moved to, and remember that rows may be missing.
                self.gaps += 1;
                if now.is_empty() {
                    self.last = now;
                    return (None, 0);
                }
                let span = now.last().map_or(0.0, |r| r.top + r.height) - now[0].top;
                self.offset = if expected >= 0.0 {
                    let first = self.rows.iter().map(|r| r.at).fold(f64::INFINITY, f64::min);
                    first - span - 10_000.0 - now[0].top
                } else {
                    let end = self
                        .rows
                        .iter()
                        .map(|r| r.at + r.height)
                        .fold(f64::NEG_INFINITY, f64::max);
                    end + 10_000.0 - now[0].top
                };
            }
        }
        let mut gained = 0;
        for row in &now {
            // A lower part is put just above its lower end: after everything above the row
            // and before everything below it, wherever the row begins. Not so near the end
            // that it would be taken for the row that follows.
            let at = match row.entry {
                Entry::Piece { upper: false, .. } => row.top + row.height - 2.0 * SAME_PLACE,
                _ => row.top,
            } + self.offset;
            let known = self
                .rows
                .iter()
                .position(|known| (known.at - at).abs() < SAME_PLACE);
            let placed = Placed {
                at,
                height: row.height,
                entry: row.entry.clone(),
            };
            match known {
                None => {
                    self.rows.push(placed);
                    gained += 1;
                }
                // The whole row is worth more than a part of it seen before.
                Some(known) if row.whole() && !self.rows[known].whole() => {
                    self.rows[known] = placed;
                }
                Some(_) => {}
            }
        }
        self.last = now;
        (moved, gained)
    }

    /// The rows in the order of the chat. Messages that were only seen in parts are put
    /// together here: the upper part of a row tells who sent it, the lower part when.
    fn oldest_first(mut self) -> Vec<Entry> {
        self.rows.sort_by(|a, b| a.at.total_cmp(&b.at));
        // Where rows were seen as a whole: a part that lies in one of them is that row again.
        // A part that begins where a whole row ends is the row after it.
        let whole: Vec<(f64, f64)> = self
            .rows
            .iter()
            .filter(|row| row.whole())
            .map(|row| (row.at, row.at + row.height))
            .collect();
        let inside = |at: f64| {
            whole
                .iter()
                .any(|(top, bottom)| at > top - SAME_PLACE && at < bottom - SAME_PLACE)
        };
        let mut entries = Vec::new();
        let mut upper: Option<phone::Piece> = None;
        // Which of the entries were put together from parts.
        let mut pieced: Vec<usize> = Vec::new();
        for row in self.rows {
            match row.entry {
                Entry::Piece { .. } if inside(row.at) => {}
                Entry::Piece { upper: true, piece } => upper = Some(piece),
                Entry::Piece {
                    upper: false,
                    piece,
                } => {
                    // The part right above is the other end of the same message, unless the
                    // two show different words: then they are parts of two messages.
                    let above = upper
                        .take()
                        .filter(|above| match (&above.said, &piece.said) {
                            (Some(above), Some(below)) => above == below,
                            _ => true,
                        });
                    // Without its time a message cannot be kept; the lower part has it.
                    let Some(time) = piece.time else {
                        continue;
                    };
                    let (sender, text) = match above {
                        Some(above) => (
                            above.sender,
                            above.said.or(piece.said).unwrap_or(above.text),
                        ),
                        None => (piece.sender, piece.said.unwrap_or(piece.text)),
                    };
                    pieced.push(entries.len());
                    entries.push(Entry::Item(Item::Message { sender, text, time }));
                }
                entry => {
                    upper = None;
                    entries.push(entry);
                }
            }
        }
        // A part put a little off its place may be of a row that was seen whole as well:
        // that message is there already, right next to it, and with the right time.
        let words = |entry: &Entry| match entry {
            Entry::Item(Item::Message { text, .. }) => Some(text.clone()),
            _ => None,
        };
        let twice: Vec<usize> = pieced
            .iter()
            .copied()
            .filter(|&at| {
                let from = at.saturating_sub(3);
                let to = (at + 4).min(entries.len());
                (from..to).any(|other| {
                    other != at
                        && !pieced.contains(&other)
                        && words(&entries[other]) == words(&entries[at])
                })
            })
            .collect();
        let mut at = 0;
        entries.retain(|_| {
            at += 1;
            !twice.contains(&(at - 1))
        });
        entries
    }
}

/// One line of a chat, as it is handed to the backup.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Line {
    pub date: NaiveDate,
    /// `HH:MM`; a notice takes the time of the message before it.
    pub time: String,
    /// Absent for a notice, empty for a message of the signed-in user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    pub text: String,
    /// The name LINE's servers know the message by, where the reader can tell it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// When the message was sent, in milliseconds since 1970, where the reader can tell it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// The photo, video, voice message or file the message is, where the reader got hold of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
}

/// A file that belongs to a message, handed over next to the transcript.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Media {
    /// The name of the file in the folder the transcripts go to.
    pub file: String,
    /// `image`, `video`, `audio` or `file`.
    pub kind: &'static str,
    /// The name the sender gave the file, where there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether this is only the small picture the app shows in the chat, because the device
    /// does not hold the original.
    pub preview: bool,
}

/// One chat, as it is handed to the backup.
#[derive(Debug, Serialize)]
pub struct Transcript {
    pub format: &'static str,
    /// Which reader made this, e.g. `line-mac`.
    pub source: String,
    pub title: String,
    /// The name of the signed-in user, where the reader can tell it. Their own messages have
    /// an empty sender.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_name: Option<String>,
    /// False if reading stopped before the beginning of what the app holds.
    pub reached_start: bool,
    /// How often the list jumped while it was read, so that messages may be missing there.
    pub gaps: usize,
    pub lines: Vec<Line>,
}

pub const FORMAT: &str = "glb-line-transcript/1";

/// One chat, read.
#[derive(Debug)]
pub enum Chat {
    /// LINE saved it as a text file itself. With it may come pictures of its photos: a
    /// transcript of nothing but the messages that are photos.
    Saved {
        title: String,
        file: PathBuf,
        pictures: Option<Transcript>,
    },
    /// It was read off the screen.
    Read(Transcript),
}

/// Turn the gathered rows into lines. Rows before the first day divider have no date and are
/// left out; with `since`, so are earlier days. `title` names the sender where a chat between
/// two people does not.
fn to_lines(
    entries: Vec<Entry>,
    since: Option<NaiveDate>,
    today: NaiveDate,
    title: &str,
) -> Vec<Line> {
    let mut senders: Vec<String> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    for entry in entries {
        let item = match entry {
            Entry::Sentence(row) => parse::parse_row(&row, &senders),
            Entry::Item(item) => item,
            // Put together or left out before: see `Strip::oldest_first`.
            Entry::Piece { .. } => continue,
        };
        if let Item::Message {
            sender: Sender::Named(name),
            ..
        } = &item
            && !senders.contains(name)
        {
            senders.push(name.clone());
        }
        items.push(item);
    }
    // A divider without a year is the latest such day that is not after the divider below it.
    let mut limit = today;
    for item in items.iter_mut().rev() {
        match item {
            Item::Date(date) => limit = *date,
            Item::DayWithoutYear { month, day } => {
                if let Some(date) = parse::latest_not_after(*month, *day, limit) {
                    limit = date;
                    *item = Item::Date(date);
                }
            }
            _ => {}
        }
    }
    let mut lines = Vec::new();
    let mut day: Option<NaiveDate> = None;
    let mut last_time = "00:00".to_string();
    // Who wrote the message before, if it was not the user.
    let mut before: Option<String> = None;
    for item in items {
        match item {
            Item::Date(date) => {
                day = Some(date);
                last_time = "00:00".to_string();
            }
            Item::DayWithoutYear { .. } => {}
            Item::Message { sender, text, time } => {
                let sender = match sender {
                    Sender::Me => String::new(),
                    Sender::Named(name) => name,
                    Sender::Unnamed => before.clone().unwrap_or_else(|| title.to_string()),
                };
                before = (!sender.is_empty()).then(|| sender.clone());
                let Some(date) = day else { continue };
                last_time = time.format("%H:%M").to_string();
                lines.push(Line {
                    date,
                    time: last_time.clone(),
                    sender: Some(sender),
                    text,
                    id: None,
                    at: None,
                    media: None,
                });
            }
            Item::Notice(text) => {
                let Some(date) = day else { continue };
                if text.is_empty() {
                    continue;
                }
                lines.push(Line {
                    date,
                    time: last_time.clone(),
                    sender: None,
                    text,
                    id: None,
                    at: None,
                    media: None,
                });
            }
        }
    }
    if let Some(since) = since {
        lines.retain(|line| line.date >= since);
    }
    lines
}

/// What to read.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Leave out days before this one, and chats whose latest message is older.
    pub since: Option<NaiveDate>,
    /// Only chats with one of these titles; empty for all.
    pub only: Vec<String>,
    /// Leave out chats with one of these titles.
    pub except: Vec<String>,
    /// Leave out chats that may have unread messages, so that reading marks nothing as read.
    pub skip_unread: bool,
    /// Stop after this many chats.
    pub max_chats: Option<usize>,
    /// Give up on one chat after this long, keeping what was read.
    pub per_chat: Option<Duration>,
    /// Where LINE is to save chats, where it can do that itself.
    pub folder: PathBuf,
    /// Where the photos, videos and files LINE saves itself are to stay, where that is not
    /// `folder`. LINE for Windows saves each of them once only and from then on shows where
    /// it went: a folder that is cleared after the run would leave that pointing at nothing.
    pub kept: Option<PathBuf>,
    /// Whether to have LINE save a chat as a text file itself (`Wanted`: where it can, `Only`:
    /// or not at all) or to read the chat off the screen.
    pub saving: Saving,
    /// The file that keeps what the chat list said about each chat when it was read, so that
    /// a chat nothing was written in since is left out. `None`: every chat is read.
    pub known: Option<PathBuf>,
    /// Whether to take pictures of the photos of a chat LINE saved as text, where the device
    /// can show them.
    pub photos: bool,
}

/// How many photos of one chat are pictured in one run: each takes a few seconds.
const PHOTOS_PER_CHAT: usize = 40;

/// What a line of a chat LINE saved as text stands for, where that is a file: LINE writes a
/// word in place of the photo, video, sticker or file.
fn stands_for(text: &str) -> Option<&'static str> {
    let text = text.trim();
    let word = text
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(text);
    Some(match word {
        "照片" | "圖片" | "图片" | "写真" | "Photo" | "Photos" | "รูป" | "사진" => {
            "image"
        }
        "影片" | "视频" | "動画" | "Video" | "Videos" | "วิดีโอ" | "동영상" => {
            "video"
        }
        "貼圖" | "贴图" | "スタンプ" | "Sticker" | "Stickers" | "สติกเกอร์" | "스티커" => {
            "sticker"
        }
        "檔案" | "文件" | "ファイル" | "File" | "ไฟล์" | "파일" => "file",
        "語音訊息" | "语音信息" | "ボイスメッセージ" | "Voice message" | "Audio" => {
            "audio"
        }
        _ => return None,
    })
}

static RE_SAVED_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<time>(?:(?:上午|下午|午前|午後|AM|PM|am|pm) ?)?\d{1,2}:\d{2}(?: ?(?:AM|PM|am|pm))?)[\t ](?P<rest>.*)$",
    )
    .unwrap()
});

/// The messages of a chat LINE saved as text that stand for files, in the order they were
/// written: the day, the minute and what kind of file.
pub fn saved_files(text: &str) -> Vec<(NaiveDate, String, &'static str)> {
    let mut day = None;
    let mut found = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim_end_matches('\r');
        if let Some(date) = line
            .split(['\t', ' ', '('])
            .next()
            .and_then(parse::parse_date)
        {
            day = Some(date);
            continue;
        }
        let (Some(day), Some(c)) = (day, RE_SAVED_LINE.captures(line)) else {
            continue;
        };
        let Some(time) = parse::parse_clock(&c["time"]) else {
            continue;
        };
        // Tabs part the time, the sender and the message; where LINE parts them with spaces,
        // the message is what comes last.
        let rest = &c["rest"];
        let said = match rest.rsplit_once('\t') {
            Some((_, said)) => said,
            None => rest.rsplit_once(' ').map_or(rest, |(_, said)| said),
        };
        if let Some(kind) = stands_for(said) {
            found.push((day, time.format("%H:%M").to_string(), kind));
        }
    }
    found
}

/// Which rows of a chat on screen are which photos of the chat as LINE saved it. `rows` are
/// the rows the app calls a photo, each with its day and minute. Where a minute has as many of
/// them as the saved chat has photos in that minute, they are the same ones in the same order;
/// where not (an album, a row not told yet), that minute is left out, so that no picture lands
/// on the wrong message.
pub fn photo_rows(
    rows: &[(NaiveDate, String, usize)],
    saved: &[(NaiveDate, String, &'static str)],
) -> Vec<(NaiveDate, String, Option<usize>)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < rows.len() {
        let (day, minute) = (rows[at].0, rows[at].1.clone());
        let on_screen: Vec<usize> = rows[at..]
            .iter()
            .take_while(|row| row.0 == day && row.1 == minute)
            .map(|row| row.2)
            .collect();
        at += on_screen.len();
        let written = saved
            .iter()
            .filter(|message| message.0 == day && message.1 == minute && message.2 == "image")
            .count();
        if written == on_screen.len() {
            found.extend(
                on_screen
                    .into_iter()
                    .map(|row| (day, minute.clone(), Some(row))),
            );
        }
    }
    found
}

/// Whether LINE is asked to write a chat into a text file itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Saving {
    /// Where the app can; the screen is read where it cannot.
    #[default]
    Wanted,
    /// Never: the screen is read.
    Never,
    /// Or the chat is not read at all.
    Only,
}

const SETTLE: Duration = Duration::from_millis(450);

/// Reads the chats of one LINE app.
pub struct Reader<'a> {
    screen: &'a mut dyn Screen,
    source: String,
    options: Options,
    /// Lets the run be paused and tells how far it is.
    control: Arc<Control>,
    known: Known,
    today: NaiveDate,
    screen_width: f64,
    /// How many chats of this run could not be read and were left for the next run.
    left_out: usize,
    /// How many of them one after the other, the last ones.
    failed_in_a_row: usize,
}

/// After so many chats in a row that could not be read, something is wrong with more than
/// a chat, and the run ends.
const FAILED_CHATS_IN_A_ROW: usize = 3;

impl<'a> Reader<'a> {
    pub fn new(
        screen: &'a mut dyn Screen,
        source: &str,
        options: Options,
        control: Arc<Control>,
    ) -> Self {
        Self {
            screen,
            source: source.to_string(),
            known: Known::load(options.known.clone()),
            options,
            control,
            today: chrono::Local::now().date_naive(),
            screen_width: 0.0,
            left_out: 0,
            failed_in_a_row: 0,
        }
    }

    fn wanted(&self, row: &ChatRow) -> bool {
        let titled = |title: &String| row.is_titled(title);
        if !self.options.only.is_empty() && !self.options.only.iter().any(titled) {
            return false;
        }
        if self.options.except.iter().any(titled) {
            return false;
        }
        if self.options.skip_unread && row.may_have_unread() {
            return false;
        }
        if self.known.unchanged(row, self.today) {
            return false;
        }
        match (self.options.since, row.last_date()) {
            (Some(since), Some(last)) => last >= since,
            _ => true,
        }
    }

    /// Read every wanted chat and hand each to `sink` as soon as it is read.
    pub fn read_all(&mut self, mut sink: impl FnMut(Chat) -> Result<()>) -> Result<usize> {
        self.screen.attach(Arc::clone(&self.control));
        self.screen.begin()?;
        self.today = self.screen.today();
        let outcome = self.read_chats(&mut sink);
        self.screen.end();
        outcome.map(|chats| chats.saturating_sub(self.left_out))
    }

    /// How many chats of the run could not be read. They are not marked as read, so the next
    /// run tries them again.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// Open one chat and read it; `None` where this chat could not be read. One chat LINE
    /// shows in a way this program does not know must not keep all the others from being
    /// backed up, so it is left out and told of. After several in a row the run ends with
    /// what the last one failed of: then it is not the chats.
    fn try_chat(&mut self, row: &ChatRow, number: usize) -> Result<Option<Chat>> {
        match self.read_chat(row, number) {
            Ok(chat) => {
                self.failed_in_a_row = 0;
                Ok(Some(chat))
            }
            Err(error) => {
                self.left_out += 1;
                self.failed_in_a_row += 1;
                if self.failed_in_a_row >= FAILED_CHATS_IN_A_ROW || self.control.stopping() {
                    return Err(error.context(format!(
                        "{FAILED_CHATS_IN_A_ROW} chats in a row could not be read"
                    )));
                }
                eprintln!("a chat was left out, to be tried again next time: {error:#}");
                // Whatever the chat left open (a menu, a panel, a window) is put away.
                self.screen.begin()?;
                Ok(None)
            }
        }
    }

    /// Between two chats: stand still while a pause is wanted. `true` if the run is to end.
    fn pause_point(&mut self) -> Result<bool> {
        let passed = self.control.between_chats();
        if passed.waited && !passed.stop {
            // The user had LINE meanwhile: it may show anything now.
            self.screen.begin()?;
        }
        Ok(passed.stop)
    }

    /// Hand a chat that was read on, and note how far its row says it is read.
    fn hand_over(
        &mut self,
        row: &ChatRow,
        chat: Chat,
        done: usize,
        total: usize,
        sink: &mut dyn FnMut(Chat) -> Result<()>,
    ) -> Result<()> {
        sink(chat)?;
        self.known.note(row, self.today)?;
        self.control.set_progress(done, total.max(done));
        Ok(())
    }

    /// Where the parts of the window are, and the title of the open chat.
    fn look(&mut self) -> Result<(Option<Frame>, Option<Frame>, Option<String>)> {
        let mut root = self.screen.read()?;
        // A notice over the screen hides everything else: close it and look again.
        for _ in 0..3 {
            let window = Window::of(&root);
            if window.chat_list.is_some() || window.message_list.is_some() {
                break;
            }
            let Some(button) = phone::notice_button(&root) else {
                break;
            };
            self.screen.press(button)?;
            sleep(SETTLE * 2);
            root = self.screen.read()?;
        }
        self.screen_width = root.frame.width;
        let window = Window::of(&root);
        Ok((
            window.chat_list.map(|n| n.frame),
            window.message_list.map(|n| n.frame),
            window.title,
        ))
    }

    /// Type into the field that searches the chats; an empty text shows all chats again.
    fn search(&mut self, text: &str) -> Result<bool> {
        // After a menu or a panel closes, the window takes a moment to be readable again.
        let mut field = None;
        for _ in 0..12 {
            let root = self.screen.read()?;
            field = Window::of(&root).search_field(&root);
            if field.is_some() {
                break;
            }
            sleep(SETTLE);
        }
        let Some(field) = field else {
            return Ok(false);
        };
        self.screen.set_text(field, text)?;
        sleep(SETTLE * 3);
        Ok(true)
    }

    /// Read the chats that were asked for by title, finding each through LINE's search: the
    /// chat list cannot be moved from outside, so a chat further down is out of reach otherwise.
    fn read_named_chats(
        &mut self,
        sink: &mut dyn FnMut(Chat) -> Result<()>,
    ) -> Result<Option<usize>> {
        let titles = self.options.only.clone();
        let mut done = 0;
        for (index, title) in titles.iter().enumerate() {
            if self.pause_point()? {
                break;
            }
            if !self.search(title)? {
                if index == 0 {
                    return Ok(None);
                }
                continue;
            }
            let (chat_list, ..) = self.look()?;
            let Some(list) = chat_list else { continue };
            let rows: Vec<ChatRow> = self.chat_rows(list)?;
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!("search for {:?}:", crate::mask(title));
                for row in &rows {
                    eprintln!(
                        "   {:?} wanted={}",
                        crate::mask(&row.label),
                        self.wanted(row)
                    );
                }
            }
            let found = rows
                .iter()
                .find(|row| row.is_titled(title) && self.wanted(row));
            if let Some(row) = found.cloned() {
                done += 1;
                if let Some(chat) = self.try_chat(&row, done)? {
                    self.hand_over(&row, chat, done, titles.len(), sink)?;
                }
            }
        }
        self.search("")?;
        Ok(Some(done))
    }

    fn read_chats(&mut self, sink: &mut dyn FnMut(Chat) -> Result<()>) -> Result<usize> {
        if !self.options.only.is_empty() {
            let outcome = self.read_named_chats(sink);
            if outcome.is_err() {
                // Leave LINE showing all chats again.
                let _ = self.search("");
            }
            if let Some(done) = outcome? {
                return Ok(done);
            }
        }
        let mut done: Vec<String> = Vec::new();
        let mut unchanged = 0;
        let mut before: Vec<String> = Vec::new();
        // How many chats there are to read, where the app tells all of them at once.
        let mut total = 0;
        loop {
            if self.pause_point()? {
                break;
            }
            let list = self.show_chat_list()?;
            let rows = self.chat_rows(list)?;
            if self.screen.tells_all_rows() {
                let left = rows
                    .iter()
                    .filter(|row| !done.contains(&row.label) && self.wanted(row))
                    .count();
                total = (done.len() + left).min(self.options.max_chats.unwrap_or(usize::MAX));
                self.control.set_progress(done.len(), total);
            }
            let next = rows
                .iter()
                .find(|row| !done.contains(&row.label) && self.wanted(row))
                .cloned();
            if let Some(row) = next {
                done.push(row.label.clone());
                if let Some(chat) = self.try_chat(&row, done.len())? {
                    self.hand_over(&row, chat, done.len(), total, sink)?;
                }
                let all_named =
                    !self.options.only.is_empty() && done.len() >= self.options.only.len();
                if all_named || self.options.max_chats.is_some_and(|max| done.len() >= max) {
                    break;
                }
                continue;
            }
            // The list is in the order of the latest message: below a chat that is too old
            // there are only older ones.
            if let (Some(since), Some(last)) =
                (self.options.since, rows.last().and_then(ChatRow::last_date))
                && last < since
            {
                break;
            }
            // Nothing left among the chats in view: move the list on, until it moves no more.
            let labels: Vec<String> = rows.into_iter().map(|row| row.label).collect();
            unchanged = if labels == before { unchanged + 1 } else { 0 };
            if unchanged >= 2 {
                break;
            }
            before = labels;
            if !self.screen.scroll(list, -(list.height * 0.7))? {
                break;
            }
            self.settle();
        }
        // Leave the app where it was found: at its chat list.
        let _ = self.show_chat_list();
        Ok(done.len())
    }

    fn chat_rows(&mut self, list: Frame) -> Result<Vec<ChatRow>> {
        let today = self.today;
        Ok(self
            .screen
            .rows_in_view(list)?
            .iter()
            .filter_map(|row| chat_row(row, today))
            .collect())
    }

    /// Get to the chat list and tell where it is. Where a chat fills the whole screen, that
    /// means leaving the chat.
    fn show_chat_list(&mut self) -> Result<Frame> {
        // No chat is being read while the list of chats is looked at.
        self.screen.reading_chat("");
        // After a menu or a panel closes, the window takes a moment to be readable again.
        for attempt in 0..14 {
            let root = self.screen.read()?;
            self.screen_width = root.frame.width;
            let window = Window::of(&root);
            if let Some(list) = window.chat_list {
                return Ok(list.frame);
            }
            let (in_a_chat, tab) = (window.message_list.is_some(), window.chats_tab);
            let notice = phone::notice_button(&root);
            if let (false, Some(button)) = (in_a_chat, notice) {
                self.screen.press(button)?;
            } else if in_a_chat {
                self.screen.back()?;
            } else if let Some(tab) = tab {
                self.screen.press(tab)?;
            } else if attempt % 4 == 3 {
                // Something else is in front: bring LINE's own screen back.
                self.screen.begin()?;
            }
            sleep(SETTLE * 2);
        }
        anyhow::bail!("LINE's chat list is not on screen. Open the Chats tab of LINE")
    }

    /// Pictures of the photos of the chat on screen, which LINE has just saved as text into
    /// `file`: only those among the rows the app tells right now, the latest ones.
    fn pictures(
        &mut self,
        title: &str,
        file: &std::path::Path,
        list: Frame,
        number: usize,
    ) -> Result<Option<Transcript>> {
        let saved = saved_files(&String::from_utf8_lossy(&std::fs::read(file)?));
        if !saved.iter().any(|message| message.2 == "image") {
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!("photos: none in the saved chat ({} files)", saved.len());
            }
            return Ok(None);
        }
        // The rows without text, each with its day and minute.
        let rows = self.screen.rows_in_view(list)?;
        let mut day = None;
        let mut bare: Vec<(NaiveDate, String, usize)> = Vec::new();
        let mut own = Vec::new();
        for row in &rows {
            match parse::parse_row(row.text(), &[]) {
                parse::Item::Date(date) => day = Some(date),
                parse::Item::DayWithoutYear {
                    month,
                    day: of_month,
                } => {
                    day = parse::latest_not_after(month, of_month, self.today);
                }
                parse::Item::Message { sender, text, time }
                    if stands_for(&text) == Some("image") =>
                {
                    if let Some(day) = day {
                        bare.push((day, time.format("%H:%M").to_string(), row.handle));
                        own.push((row.handle, sender == parse::Sender::Me));
                    }
                }
                _ => {}
            }
        }
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!(
                "photos: the saved chat has {} files ({} photos), the screen {} rows that are photos of {}",
                saved.len(),
                saved.iter().filter(|m| m.2 == "image").count(),
                bare.len(),
                rows.len()
            );
        }
        let mut photos = photo_rows(&bare, &saved);
        if let Some(since) = self.options.since {
            photos.retain(|photo| photo.0 >= since);
        }
        if photos.is_empty() {
            return Ok(None);
        }
        // The latest ones, where there are more than can be taken in one run.
        let most = std::env::var("GLB_READER_PHOTOS")
            .ok()
            .and_then(|most| most.trim().parse().ok())
            .unwrap_or(PHOTOS_PER_CHAT);
        let skip = photos.len().saturating_sub(most);
        let folder = self.options.folder.clone();
        let mut lines = Vec::new();
        let mut taken = 0;
        for (at, (day, minute, row)) in photos.into_iter().enumerate() {
            let mut media = None;
            if let (Some(row), true) = (row, at >= skip) {
                if self.control.stopping() {
                    break;
                }
                let mine = own.iter().any(|(handle, mine)| *handle == row && *mine);
                let name = format!("media-{number:04}-{at:03}");
                match self.screen.photo_of_row(
                    row,
                    mine,
                    self.options.kept.as_deref().unwrap_or(&folder),
                    &name,
                ) {
                    Ok(Some(file)) => {
                        taken += 1;
                        media = Some(Media {
                            file: file
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default(),
                            kind: "image",
                            name: None,
                            preview: !self.screen.keeps_photos_whole(),
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if std::env::var_os("GLB_READER_TRACE").is_some() {
                            eprintln!("photo: {error:#}");
                        }
                    }
                }
            }
            lines.push(Line {
                date: day,
                time: minute,
                sender: Some(String::new()),
                text: "[照片]".to_string(),
                id: None,
                at: None,
                media,
            });
        }
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!("photos: {taken} pictured of {} on screen", lines.len());
        }
        if taken == 0 {
            return Ok(None);
        }
        Ok(Some(Transcript {
            format: FORMAT,
            source: self.source.to_string(),
            title: title.to_string(),
            own_name: None,
            reached_start: false,
            gaps: 0,
            lines,
        }))
    }

    /// The photos of the chat on screen, which LINE has just saved as text into `file`, each
    /// saved by the app as the file it is: from the newest back through the chat, as many as
    /// one run takes. The photo rows met on the way are the photos of the saved chat in the
    /// same order, counted from the end; each must be of the minute the saved chat tells, and
    /// the walk ends where one is not (several photos sent as one, a row not told) rather
    /// than guess which photo is which.
    fn photos_back(
        &mut self,
        title: &str,
        file: &std::path::Path,
        list: Frame,
        number: usize,
    ) -> Result<Option<Transcript>> {
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let chat = String::from_utf8_lossy(&std::fs::read(file)?).to_string();
        let saved = saved_files(&chat);
        // What of the saved chat stands for a file or a sticker, the newest first. Which row
        // on screen is which of them is told by going through both in step.
        let images: Vec<(NaiveDate, String, &'static str)> = saved.into_iter().rev().collect();
        // (A file sent is written into the saved chat by its name, so whether there are any
        // cannot be told from it: the walk is made whenever the chat is not empty.)
        if chat.lines().count() < 3 {
            return Ok(None);
        }
        // How far into them the walk is.
        let mut at = 0;
        let most = std::env::var("GLB_READER_PHOTOS")
            .ok()
            .and_then(|most| most.trim().parse().ok())
            .unwrap_or(PHOTOS_PER_CHAT);
        let folder = self.options.folder.clone();
        let step = (list.height * 0.5).round();
        // The newest first, as they are met.
        let mut lines: Vec<Line> = Vec::new();
        let mut taken = 0;
        let mut last: Vec<Glimpse> = Vec::new();
        let mut moved_by = None;
        let mut nothing_new = 0;
        let began = Instant::now();
        // The panel LINE saved the chat through may have left another window in front, and
        // the list stands where it was left the last time the chat was open: the walk begins
        // at the newest message.
        self.screen.begin()?;
        let look = |reader: &mut Self| -> Result<Vec<Glimpse>> {
            Ok(reader
                .screen
                .rows_in_view(list)?
                .iter()
                .map(Glimpse::of)
                .collect())
        };
        // For a few seconds after the panel has gone LINE takes no wheel and no click: wait
        // until the list answers the wheel (a chat that fits into the list never does).
        let at_first = look(self)?;
        for _ in 0..16 {
            self.screen.scroll(list, 120.0)?;
            self.settle();
            if look(self)? != at_first {
                break;
            }
        }
        let mut before: Option<Vec<Glimpse>> = None;
        let mut still = 0;
        for _ in 0..60 {
            let now = look(self)?;
            still = if before.as_ref() == Some(&now) {
                still + 1
            } else {
                0
            };
            if still >= 2 {
                break;
            }
            before = Some(now);
            self.screen.scroll(list, -list.height * 3.0)?;
            self.settle();
        }
        let mut tried_again = false;
        let mut not_had = 0;
        'walk: loop {
            let rows = self.screen.rows_in_view(list)?;
            // Only a row with enough of it inside the list can be clicked: one that is coming
            // in at the top waits for the next look. Every other row counts, in view as a
            // whole or not, since it is by its rows that a look is joined to the one before.
            let can_be_clicked = |row: &Node| {
                let inside = row.frame.bottom().min(list.bottom()) - row.frame.y.max(list.y);
                inside >= row.frame.height.min(160.0)
            };
            let first = rows.iter().position(can_be_clicked).unwrap_or(rows.len());
            let seen: Vec<&Node> = rows[first..].iter().collect();
            let now: Vec<Glimpse> = seen.iter().map(|row| Glimpse::of(row)).collect();
            if trace {
                let places: Vec<String> = now
                    .iter()
                    .map(|row| {
                        format!(
                            "{:.0}+{:.0}:{}",
                            row.top,
                            row.height,
                            row.text.chars().count()
                        )
                    })
                    .collect();
                eprintln!("photos: rows at {}", places.join(" "));
            }
            let fresh = if last.is_empty() {
                now.len()
            } else {
                match known_rows(&last, &now, moved_by) {
                    Some((known, moved)) => {
                        if known < now.len() && moved > 1.0 {
                            moved_by = Some(moved);
                        }
                        now.len() - known
                    }
                    // LINE may be putting older messages in, which moves everything: one
                    // more look once it has come to rest.
                    None if !tried_again => {
                        tried_again = true;
                        sleep(SETTLE * 3);
                        continue 'walk;
                    }
                    None => {
                        if trace {
                            eprintln!("photos: this look could not be joined to the last one");
                        }
                        break 'walk;
                    }
                }
            };
            if trace {
                eprintln!("photos: a look of {} rows, {fresh} of them new", now.len());
            }
            tried_again = false;
            nothing_new = if fresh == 0 { nothing_new + 1 } else { 0 };
            // LINE takes its time to fetch older messages: a few tries before the beginning
            // of the chat is believed.
            if nothing_new >= 4 {
                break;
            }
            for row in seen[..fresh].iter().rev() {
                let parse::Item::Message { sender, text, time } = parse::parse_row(row.text(), &[])
                else {
                    continue;
                };
                // A photo sent as a file says its name too: "photo, name.jpg".
                let word = text
                    .split_once(", ")
                    .map_or(text.as_str(), |(word, _)| word);
                // Of a video LINE for Mac tells how long it is ("影片長度，9秒"), after a word
                // of its own.
                let of_a_video = text.split(", ").any(|part| {
                    ["影片", "视频", "動画", "Video"]
                        .iter()
                        .any(|word| part.starts_with(word))
                });
                if stands_for(word) == Some("file") && !of_a_video {
                    // "file, name.pdf, 49.7 KB": the saved chat has the name as the message.
                    // Around the name LINE may say more (whether it has the file, how large
                    // it is), and a name may hold a comma itself: of what the row may mean
                    // by its name, the longest that the saved chat has at this minute.
                    let rest = text.split_once(", ").map_or("", |(_, rest)| rest);
                    let after = rest.split_once(", ").map_or(rest, |(_, after)| after);
                    let minute = time.format("%H:%M").to_string();
                    // The walk goes back in time: the day is the latest one not after the
                    // message met last.
                    let not_after = lines.last().map_or(self.today, |line: &Line| line.date);
                    let found = [
                        rest,
                        after,
                        rest.rsplit_once(", ").map_or(rest, |(before, _)| before),
                        after.rsplit_once(", ").map_or(after, |(before, _)| before),
                    ]
                    .into_iter()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .find_map(|name| {
                        days_of_named(&chat, &minute, name)
                            .into_iter()
                            .find(|day| *day <= not_after)
                            .map(|day| (day, name))
                    });
                    let name = found.map_or(rest, |found| found.1);
                    let day = found.map(|found| found.0);
                    let Some(day) = day.filter(|_| !name.is_empty()) else {
                        if trace {
                            eprintln!(
                                "photos: a file at {minute} is not in the saved chat: {:?} of {:?}",
                                crate::mask(name),
                                crate::mask(&text)
                            );
                        }
                        continue;
                    };
                    if self.options.since.is_some_and(|since| day < since)
                        || self.control.stopping()
                        || taken >= most
                    {
                        break 'walk;
                    }
                    let kept = format!("media-{number:04}-{:03}", lines.len());
                    let mut media = None;
                    match self.screen.file_of_row(
                        row.handle,
                        sender == parse::Sender::Me,
                        self.options.kept.as_deref().unwrap_or(&folder),
                        &kept,
                        name,
                        day,
                    ) {
                        Ok(Some(file)) => {
                            taken += 1;
                            media = Some(Media {
                                file: file
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default(),
                                kind: "file",
                                name: Some(name.to_string()),
                                preview: false,
                            });
                        }
                        Ok(None) => {}
                        Err(error) => {
                            if trace {
                                eprintln!("file: {error:#}");
                            }
                        }
                    }
                    if trace {
                        eprintln!("photos: a file at {minute}, saved: {}", media.is_some());
                    }
                    lines.push(Line {
                        date: day,
                        time: minute,
                        sender: Some(String::new()),
                        text: format!("[檔案] {name}"),
                        id: None,
                        at: None,
                        media,
                    });
                    continue;
                }
                let told = match stands_for(word) {
                    _ if of_a_video => Told::Picture,
                    Some("image" | "video") => Told::Picture,
                    Some("sticker") => Told::Nothing,
                    None if text == parse::MEDIA_PLACEHOLDER => Told::Nothing,
                    _ => {
                        // A high row that says little may be of a kind not known yet.
                        if trace && row.frame.height > 150.0 && text.chars().count() < 40 {
                            eprintln!(
                                "photos: a row {:.0} high at {} passed over, its parts {:?}",
                                row.frame.height,
                                time.format("%H:%M"),
                                text.split(", ").map(crate::mask).collect::<Vec<_>>()
                            );
                        }
                        continue;
                    }
                };
                if trace {
                    eprintln!(
                        "photos: {told:?} at {}, {:.0} high",
                        time.format("%H:%M"),
                        row.frame.height
                    );
                }
                let minute_seen = time.format("%H:%M").to_string();
                let Some(found) = next_saved(&images, at, told, &minute_seen) else {
                    if trace {
                        let next = images.get(at).map(|next| (next.0, next.1.as_str(), next.2));
                        eprintln!(
                            "photos: a row on screen ({told:?} at {minute_seen}) is not the next \
                             of the saved chat ({next:?})"
                        );
                    }
                    break 'walk;
                };
                at = found + 1;
                let (day, minute, kind) = &images[found];
                // A sticker is no file to keep.
                if *kind == "sticker" {
                    continue;
                }
                if self.options.since.is_some_and(|since| *day < since) || self.control.stopping() {
                    break 'walk;
                }
                // Not in the middle of a minute: the backup lays photos against messages by
                // how many a minute has.
                let same_minute = lines
                    .last()
                    .is_some_and(|line| line.date == *day && line.time == *minute);
                if taken >= most && !same_minute {
                    break 'walk;
                }
                let name = format!("media-{number:04}-{:03}", lines.len());
                let mut media = None;
                let mut saved_before = false;
                match self.screen.photo_of_row(
                    row.handle,
                    sender == parse::Sender::Me,
                    self.options.kept.as_deref().unwrap_or(&folder),
                    &name,
                ) {
                    Ok(Some(file)) => {
                        taken += 1;
                        media = Some(Media {
                            file: file
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default(),
                            kind,
                            name: None,
                            preview: false,
                        });
                    }
                    Ok(None) if self.screen.saved_before() => saved_before = true,
                    // Where the app offers no saving, a picture of how it shows the photo.
                    Ok(None) if *kind == "image" => {
                        if let Ok(Some(file)) = self.screen.photo_pictured_of_row(
                            row.handle,
                            sender == parse::Sender::Me,
                            &folder,
                            &name,
                        ) {
                            taken += 1;
                            media = Some(Media {
                                file: file
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default(),
                                kind,
                                name: None,
                                preview: true,
                            });
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if trace {
                            eprintln!("photo: {error:#}");
                        }
                    }
                }
                // LINE keeps photos for a time only. Where several in a row are not to be
                // had, the older ones are not either, and each would cost its seconds.
                not_had = if media.is_some() || saved_before {
                    0
                } else {
                    not_had + 1
                };
                let give_up = not_had >= PHOTOS_NOT_HAD;
                lines.push(Line {
                    date: *day,
                    time: minute.clone(),
                    sender: Some(String::new()),
                    text: if *kind == "video" {
                        "[影片]"
                    } else {
                        "[照片]"
                    }
                    .to_string(),
                    id: None,
                    at: None,
                    media,
                });
                if give_up {
                    if trace {
                        eprintln!("photos: {PHOTOS_NOT_HAD} in a row were not to be had");
                    }
                    break 'walk;
                }
            }
            last = now;
            let out_of_time = self
                .options
                .per_chat
                .is_some_and(|limit| began.elapsed() > limit);
            if out_of_time || !self.screen.scroll(list, step)? {
                break;
            }
            self.settle();
            if nothing_new > 0 {
                sleep(SETTLE * 2);
            }
        }
        if trace {
            eprintln!("photos: {taken} saved of {} met", lines.len());
        }
        if taken == 0 {
            return Ok(None);
        }
        lines.reverse();
        Ok(Some(Transcript {
            format: FORMAT,
            source: self.source.to_string(),
            title: title.to_string(),
            own_name: None,
            reached_start: false,
            gaps: 0,
            lines,
        }))
    }

    /// Open one chat and read it from the newest message back.
    fn read_chat(&mut self, row: &ChatRow, number: usize) -> Result<Chat> {
        self.screen.press(row.handle)?;
        let (title, list) = self.wait_for_chat(row)?;
        self.screen.reading_chat(&title);
        let folder = self.options.folder.clone();
        if self.options.saving != Saving::Never {
            if let Some(file) = self
                .screen
                .save_chat(&folder, &format!("chat-{number:04}"))?
            {
                let pictures = if self.options.photos && self.screen.shows_photos() {
                    // Where the app saves a photo as the file it is, the photos are worth going
                    // back through the chat for; a picture of the app's window is only taken of
                    // the latest ones.
                    let pictures = if self.screen.keeps_photos_whole() {
                        self.photos_back(&title, &file, list, number)
                    } else {
                        self.pictures(&title, &file, list, number)
                    };
                    match pictures {
                        Ok(pictures) => pictures,
                        Err(error) => {
                            if std::env::var_os("GLB_READER_TRACE").is_some() {
                                eprintln!("photos: {error:#}");
                            }
                            None
                        }
                    }
                } else {
                    None
                };
                return Ok(Chat::Saved {
                    title,
                    file,
                    pictures,
                });
            }
            if self.options.saving == Saving::Only {
                anyhow::bail!("This LINE app cannot export a chat as a text file here");
            }
        }
        let started = Instant::now();
        let out_of_time = |options: &Options| {
            options
                .per_chat
                .is_some_and(|limit| started.elapsed() > limit)
        };
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();

        let view = View {
            list,
            screen_width: self.screen_width,
            today: self.today,
        };
        let both = Edges {
            top: true,
            bottom: true,
        };
        let inner = Edges {
            top: false,
            bottom: false,
        };

        // To the newest message first: LINE may open a chat further up.
        let mut before = Vec::new();
        for _ in 0..200 {
            let now = seen(&self.screen.rows_in_view(list)?, view, both);
            if now == before || out_of_time(&self.options) {
                break;
            }
            before = now;
            self.screen.scroll(list, -list.height * 3.0)?;
            self.settle();
        }

        // A list that tells all its rows, in view or not, is not gone through screen by
        // screen. It is only moved towards its beginning so that LINE fetches what is older,
        // and what it tells then is laid over what it told before, by the order of the rows.
        if self.screen.tells_all_rows() {
            let mut all: Vec<Seen> = Vec::new();
            let mut gaps = 0;
            let mut still = 0;
            let mut away = 0;
            let mut reached_start = false;
            loop {
                let now = seen(&self.screen.rows_in_view(list)?, view, both);
                let before = all.len();
                let oldest_day = now.iter().find_map(|row| row.day(self.today));
                // Whether the list stands at its beginning: LINE fetches older messages only
                // once it does, and high rows (photos) take many turns of the wheel.
                let first_top = now.first().map(|row| row.top);
                let at_top = first_top.is_none_or(|top| top >= list.y - 2.0);
                let joined;
                (all, joined) = laid_over(all, now);
                if !joined {
                    gaps += 1;
                }
                if trace {
                    eprintln!(
                        "told {} rows, {} more; first at {first_top:?}, list from {}",
                        all.len(),
                        all.len() - before.min(all.len()),
                        list.y
                    );
                }
                if let (Some(since), Some(day)) = (self.options.since, oldest_day)
                    && day < since
                {
                    break;
                }
                if all.len() != before {
                    still = 0;
                    away = 0;
                } else if at_top {
                    still += 1;
                } else {
                    away += 1;
                }
                // LINE takes its time to fetch older messages: a few tries before it is
                // believed to have none.
                if still >= 4 {
                    reached_start = true;
                    break;
                }
                // A list that will not go to its beginning: what is there is kept.
                if away >= 60 {
                    break;
                }
                if out_of_time(&self.options) || !self.screen.scroll(list, list.height * 4.0)? {
                    break;
                }
                sleep(if still > 0 { SETTLE * 2 } else { SETTLE });
            }
            let entries = all.into_iter().map(|row| row.entry).collect();
            let lines = to_lines(entries, self.options.since, self.today, &title);
            return Ok(Chat::Read(Transcript {
                format: FORMAT,
                source: self.source.clone(),
                title,
                own_name: None,
                reached_start,
                gaps,
                lines,
            }));
        }

        // Then back in time, a part of a screen at a time, until the app has nothing older.
        let full_step = (list.height * 0.5).round();
        let mut step = full_step;
        let mut strip = Strip::default();
        let mut asked = 0.0;
        // How far the device says the list has moved since the last look that was taken in.
        let mut told = Some(0.0);
        let mut reached_start = false;
        let mut still = 0;
        let mut still_since = Instant::now();
        // How often in a row a look could not be joined to the one before.
        let mut lost = 0;
        // The list stands at its end now, so the row at its lower edge is whole.
        let mut edges = Edges {
            top: false,
            bottom: true,
        };
        loop {
            let now = seen(&self.screen.rows_in_view(list)?, view, edges);
            edges = inner;
            told = told
                .zip(self.screen.scrolled())
                .map(|(before, now)| before + now);
            if trace {
                eprintln!("asked {asked} told {told:?}");
            }
            // What the device tells is more exact than what the finger was asked to do.
            let expected = told.unwrap_or(asked);
            strip.sure = told.is_some() && strip.begun;
            // The list went further than this look can be joined to the last one (LINE put
            // older messages in, or pictures took their room): go back towards the last look
            // until one joins, then on in smaller steps, rather than lose what lies between.
            if strip.joins(&now, expected).is_none() && lost < 6 {
                lost += 1;
                step = (step / 2.0).round().max((list.height * 0.15).round());
                if trace {
                    eprintln!("no row in common: back");
                }
                self.screen.scroll(list, -(list.height * 0.3).round())?;
                self.settle();
                asked = 0.0;
                continue;
            }
            lost = 0;
            let oldest_day_in_view = now.iter().find_map(|row| row.day(self.today));
            let (moved, gained) = strip.add(now, expected);
            told = Some(0.0);
            if trace {
                eprintln!(
                    "moved {moved:?} of {expected} gained {gained} rows {}",
                    strip.rows.len()
                );
            }
            if let (Some(since), Some(day)) = (self.options.since, oldest_day_in_view)
                && day < since
            {
                break;
            }
            // At the beginning LINE may still be fetching older messages: give it a few tries.
            still = if gained == 0 && moved.is_some_and(|m| m.abs() < 1.0) {
                still + 1
            } else {
                0
            };
            if still <= 1 {
                still_since = Instant::now();
            }
            // Five looks where looking is quick, three where each takes seconds.
            if still >= 5 || (still >= 3 && still_since.elapsed() > Duration::from_secs(4)) {
                reached_start = true;
                // The list stands at its beginning, so the row at its upper edge is whole.
                let top = Edges {
                    top: true,
                    bottom: false,
                };
                strip.add(seen(&self.screen.rows_in_view(list)?, view, top), 0.0);
                break;
            }
            if out_of_time(&self.options) {
                break;
            }
            if moved.is_some() {
                step = (step * 1.5).round().min(full_step);
            }
            asked = step;
            self.screen.scroll(list, step)?;
            if still > 0 {
                // LINE may be fetching older messages: that takes its time on any screen.
                sleep(SETTLE * 2);
            } else {
                self.settle();
            }
        }

        let gaps = strip.gaps;
        let lines = to_lines(strip.oldest_first(), self.options.since, self.today, &title);
        Ok(Chat::Read(Transcript {
            format: FORMAT,
            source: self.source.clone(),
            title,
            own_name: None,
            reached_start,
            gaps,
            lines,
        }))
    }

    /// Give a list that was moved the time to come to rest, unless the screen waits for that
    /// itself before it is looked at.
    fn settle(&self) {
        if !self.screen.waits_for_rest() {
            sleep(SETTLE);
        }
    }

    /// Wait until the chat that was asked for is the one on screen; its title and where its
    /// messages are.
    fn wait_for_chat(&mut self, row: &ChatRow) -> Result<(String, Frame)> {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut last = None;
        loop {
            sleep(SETTLE);
            if let (_, Some(list), Some(title)) = self.look()? {
                if row.is_titled(&title) {
                    return Ok((title, list));
                }
                last = Some((title, list));
            }
            if Instant::now() > deadline {
                // A title LINE words differently in the two places: trust the click.
                return last.context("LINE did not open the chat that was asked for");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look at rows of 50 units each, the first at `top`.
    fn look(top: f64, texts: &[&str]) -> Vec<Seen> {
        texts
            .iter()
            .enumerate()
            .map(|(i, text)| Seen {
                text: text.to_string(),
                top: top + 50.0 * i as f64,
                height: 50.0,
                entry: Entry::Sentence(text.to_string()),
            })
            .collect()
    }

    /// A message of which only one end is in view.
    fn part(top: f64, height: f64, upper: bool, text: &str) -> Seen {
        let time = chrono::NaiveTime::from_hms_opt(9, 5, 0);
        Seen {
            text: format!("part of {text:?}"),
            top,
            height,
            entry: Entry::Piece {
                upper,
                piece: phone::Piece {
                    said: upper.then(|| text.to_string()),
                    sender: if upper {
                        Sender::Named("甲".to_string())
                    } else {
                        Sender::Unnamed
                    },
                    // The lower part shows the preview of a link, not the text.
                    text: if upper { text } else { "preview" }.to_string(),
                    time: (!upper).then_some(time).flatten(),
                },
            },
        }
    }

    #[test]
    fn a_message_higher_than_the_list_is_put_together_from_its_parts() {
        // A list 300 high that starts at 100. The message is 700 high; below it stands "end".
        let mut strip = Strip::default();
        let mut newest = vec![part(100.0, 250.0, false, "long")];
        newest.extend(look(350.0, &["end"]));
        strip.add(newest, 0.0);
        // 200 further up: nothing but the middle of the message, which tells nothing.
        assert_eq!(strip.add(Vec::new(), 200.0), (Some(200.0), 0));
        // And again: the same.
        assert_eq!(strip.add(Vec::new(), 200.0), (Some(200.0), 0));
        // Its upper end comes into view, below an older row.
        let mut oldest = look(100.0, &["start"]);
        oldest.push(part(150.0, 250.0, true, "long"));
        let (moved, gained) = strip.add(oldest, 200.0);
        assert_eq!((moved, gained), (Some(200.0), 2));
        assert_eq!(strip.gaps, 0);
        let entries = strip.oldest_first();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0], Entry::Sentence("start".to_string()));
        assert_eq!(
            entries[1],
            Entry::Item(Item::Message {
                sender: Sender::Named("甲".to_string()),
                text: "long".to_string(),
                time: chrono::NaiveTime::from_hms_opt(9, 5, 0).unwrap(),
            })
        );
        assert_eq!(entries[2], Entry::Sentence("end".to_string()));
    }

    #[test]
    fn a_part_of_a_row_that_was_seen_whole_is_not_a_second_message() {
        let mut strip = Strip::default();
        // "b" is cut off at the lower edge first, then in view as a whole.
        let mut first = look(100.0, &["a"]);
        first.push(part(150.0, 20.0, true, "b"));
        strip.add(first, 0.0);
        strip.add(look(80.0, &["a", "b"]), -20.0);
        assert_eq!(texts(strip), ["a", "b"]);
    }

    #[test]
    fn what_a_list_tells_is_laid_over_what_it_told_before() {
        let read = |rows: &[Seen]| rows.iter().map(|r| r.text.clone()).collect::<Vec<_>>();
        let look = |texts: &[&str]| look(0.0, texts);
        // Older rows were put in before the known ones.
        let (all, joined) = laid_over(look(&["c", "d", "e"]), look(&["a", "b", "c", "d", "e"]));
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c", "d", "e"]);
        // The list dropped its newest rows as it took in older ones.
        let (all, joined) = laid_over(
            look(&["c", "d", "e", "f"]),
            look(&["a", "b", "c", "d", "e"]),
        );
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c", "d", "e", "f"]);
        // Nothing new.
        let (all, joined) = laid_over(look(&["a", "b", "c"]), look(&["a", "b", "c"]));
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c"]);
        // A newer row came in at the end.
        let (all, joined) = laid_over(look(&["a", "b", "c", "d"]), look(&["b", "c", "d", "e"]));
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c", "d", "e"]);
        // Nothing in common: what is told now is older.
        let (all, joined) = laid_over(look(&["x", "y", "z"]), look(&["a", "b", "c"]));
        assert!(!joined);
        assert_eq!(read(&all), ["a", "b", "c", "x", "y", "z"]);
    }

    fn texts(strip: Strip) -> Vec<String> {
        strip
            .oldest_first()
            .into_iter()
            .map(|entry| match entry {
                Entry::Sentence(text) => text,
                Entry::Item(item) => format!("{item:?}"),
                Entry::Piece { piece, .. } => format!("part of {}", piece.text),
            })
            .collect()
    }

    #[test]
    fn looks_at_a_moving_list_join_into_one_chat() {
        let mut strip = Strip::default();
        assert_eq!(
            strip.add(look(100.0, &["c", "d", "e"]), 0.0),
            (Some(0.0), 3)
        );
        // Moved down by 100: two older rows came into view.
        assert_eq!(
            strip.add(look(100.0, &["a", "b", "c"]), 90.0),
            (Some(100.0), 2)
        );
        // Did not move: the beginning of the chat.
        assert_eq!(
            strip.add(look(100.0, &["a", "b", "c"]), 90.0),
            (Some(0.0), 0)
        );
        assert_eq!(strip.gaps, 0);
        assert_eq!(texts(strip), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn rows_that_read_the_same_are_told_apart_by_place() {
        // Five photos in a row, three in view at a time; the list was asked to move by 100.
        let mut strip = Strip::default();
        strip.add(look(100.0, &["photo", "photo", "end"]), 0.0);
        assert_eq!(
            strip
                .add(look(100.0, &["photo", "photo", "photo"]), 100.0)
                .1,
            2
        );
        assert_eq!(
            strip
                .add(look(100.0, &["start", "photo", "photo"]), 100.0)
                .1,
            2
        );
        assert_eq!(
            texts(strip),
            ["start", "photo", "photo", "photo", "photo", "photo", "end"]
        );
    }

    #[test]
    fn a_jump_without_a_common_row_is_counted() {
        let mut strip = Strip::default();
        strip.add(look(100.0, &["x", "y"]), 0.0);
        assert_eq!(strip.add(look(100.0, &["a", "b"]), 100.0), (None, 2));
        assert_eq!(strip.gaps, 1);
        assert_eq!(texts(strip), ["a", "b", "x", "y"]);
    }

    #[test]
    fn rows_become_dated_lines() {
        let rows = [
            "Alice, before any divider, 下午 1:00",
            "2026年12月26日",
            "Alice, old, 下午 1:00",
            "2026年12月27日",
            "Alice, hi, 上午 9:05",
            "Alice已收回訊息",
            ", mine, 上午 9:06",
        ];
        let day = NaiveDate::from_ymd_opt(2026, 12, 27);
        let entries = rows
            .into_iter()
            .map(|row| Entry::Sentence(row.to_string()))
            .collect();
        let lines = to_lines(entries, day, day.unwrap(), "Alice");
        assert_eq!(lines.len(), 3);
        assert_eq!(
            (lines[0].time.as_str(), lines[0].sender.as_deref()),
            ("09:05", Some("Alice"))
        );
        assert_eq!(
            (lines[1].time.as_str(), lines[1].sender.as_deref()),
            ("09:05", None)
        );
        assert_eq!(lines[2].sender.as_deref(), Some(""));
    }

    #[test]
    fn a_phone_leaves_out_years_and_names() {
        let at = |h| chrono::NaiveTime::from_hms_opt(h, 0, 0).unwrap();
        let said = |sender, text: &str, h| {
            Entry::Item(Item::Message {
                sender,
                text: text.to_string(),
                time: at(h),
            })
        };
        let entries = vec![
            Entry::Item(Item::DayWithoutYear { month: 12, day: 30 }),
            said(Sender::Named("Bob".into()), "one", 9),
            said(Sender::Unnamed, "two", 10),
            Entry::Item(Item::DayWithoutYear { month: 1, day: 2 }),
            said(Sender::Me, "three", 11),
            said(Sender::Unnamed, "four", 12),
        ];
        let today = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let lines = to_lines(entries, None, today, "Carol");
        let got: Vec<(String, &str)> = lines
            .iter()
            .map(|l| (l.date.to_string(), l.sender.as_deref().unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                ("2025-12-30".to_string(), "Bob"),
                ("2025-12-30".to_string(), "Bob"),
                ("2026-01-02".to_string(), ""),
                ("2026-01-02".to_string(), "Carol"),
            ]
        );
    }

    #[test]
    fn the_member_count_is_not_part_of_the_title() {
        assert_eq!(strip_member_count("讀書會, 12人"), "讀書會");
        assert_eq!(strip_member_count("Open chat, 7,819"), "Open chat");
        assert_eq!(strip_member_count("Alice"), "Alice");
    }

    #[test]
    fn a_bare_number_in_a_chat_row_may_be_unread_messages() {
        let row = |label: &str| ChatRow::of_label(0, label);
        assert!(row("Alice, 3, see you, 2026年12月26日").may_have_unread());
        assert!(!row("Alice, see you, 2026年12月26日").may_have_unread());
        assert!(!row("讀書會, 12人, ok, 2026年12月26日").may_have_unread());
        assert_eq!(
            row("A, b, 2026年12月26日").last_date(),
            NaiveDate::from_ymd_opt(2026, 12, 26)
        );
    }
}

/// The days on which a chat LINE saved as text has a message at `minute` that is `name`, the
/// name of a file: the latest first.
fn days_of_named(chat: &str, minute: &str, name: &str) -> Vec<NaiveDate> {
    let mut day = None;
    let mut found = Vec::new();
    for line in chat.trim_start_matches('\u{feff}').lines() {
        let line = line.trim_end_matches('\r');
        if let Some(date) = line
            .split(['\t', ' ', '('])
            .next()
            .and_then(parse::parse_date)
        {
            day = Some(date);
            continue;
        }
        let (Some(day), Some(c)) = (day, RE_SAVED_LINE.captures(line)) else {
            continue;
        };
        let at = parse::parse_clock(&c["time"]).map(|time| time.format("%H:%M").to_string());
        let rest = c["rest"].trim_end();
        let named = rest
            .strip_suffix(name)
            .is_some_and(|before| before.is_empty() || before.ends_with(['\t', ' ']));
        if at.as_deref() == Some(minute) && named {
            found.push(day);
        }
    }
    found.reverse();
    found.dedup();
    found
}

/// What LINE says a row of a chat is, as far as it matters for telling which message of the
/// saved chat it is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Told {
    /// "Photo": LINE for Mac says so of a video as well.
    Picture,
    /// Nothing but who and when: a sticker, and some videos.
    Nothing,
}

/// Which of the saved chat's files and stickers (the newest first, from `at` on) a row seen
/// at `minute` is. Files and voice messages have rows that are not asked about here and are
/// passed over. The row must be of the minute of the next one left and may be what that one
/// is; `None` where it is not, and then nothing after it can be told either.
fn next_saved(
    saved: &[(NaiveDate, String, &'static str)],
    at: usize,
    told: Told,
    minute: &str,
) -> Option<usize> {
    let (found, next) = saved
        .iter()
        .enumerate()
        .skip(at)
        .find(|(_, next)| !matches!(next.2, "file" | "audio"))?;
    let may_be = match told {
        Told::Picture => matches!(next.2, "image" | "video"),
        Told::Nothing => matches!(next.2, "sticker" | "video" | "image"),
    };
    (may_be && next.1 == minute).then_some(found)
}

/// After so many photos in a row that LINE could not save, the walk back for photos ends.
const PHOTOS_NOT_HAD: usize = 4;

/// What of a row tells it from others when the list is looked at again after it has moved.
#[derive(Debug, Clone, PartialEq)]
struct Glimpse {
    text: String,
    top: f64,
    height: f64,
}

impl Glimpse {
    fn of(row: &Node) -> Self {
        Self {
            text: row.text().to_string(),
            top: row.frame.y,
            height: row.frame.height,
        }
    }
}

/// How many of the lowest rows of a look were in the look before, after the list was moved
/// towards older messages, and how far down they went. Rows that say the same in both looks
/// each tell how far their lower edge may have gone, and an amount holds where the rows of
/// the last look that should still be in view are found again by it; a row may have grown
/// or shrunk meanwhile (a picture in it arrived), which moves its upper edge only. Where rows repeat (photos of one minute) several amounts fit as well: the one
/// nearest to `usual`, how far the list went before, else the smallest. `None` where the two
/// looks have no row in common.
fn known_rows(last: &[Glimpse], now: &[Glimpse], usual: Option<f64>) -> Option<(usize, f64)> {
    by_what_rows_say(last, now, usual).or_else(|| {
        // The rows both looks hold may all say something else now (a video LINE found it has
        // no more, the day above it). Then the uppermost row of the last look is looked for
        // where the list, moved as far as it does each time, would have put its upper edge;
        // or twice as far, since a turn of the wheel LINE was too busy for arrives with the
        // next one.
        let usual = usual?;
        let first = last.first()?;
        [1.0, 2.0].iter().find_map(|turns| {
            let top = first.top + usual * turns;
            let found = now.iter().position(|row| (row.top - top).abs() < 12.0)?;
            Some((now.len() - found, now[found].top - first.top))
        })
    })
}

fn by_what_rows_say(last: &[Glimpse], now: &[Glimpse], usual: Option<f64>) -> Option<(usize, f64)> {
    let low = |row: &Glimpse| row.top + row.height;
    let mut votes: Vec<(f64, usize)> = Vec::new();
    for before in last {
        for after in now.iter().filter(|after| after.text == before.text) {
            let moved = low(after) - low(before);
            if moved < -2.0 {
                continue;
            }
            match votes.iter_mut().find(|vote| (vote.0 - moved).abs() < 2.0) {
                Some(vote) => vote.1 += 1,
                None => votes.push((moved, 1)),
            }
        }
    }
    // An amount fits where the rows of the last look that should still be in view are there,
    // all but a few of them: a row may say something else meanwhile (a video LINE found it
    // has no more). How many are missing by an amount, `None` where too many.
    let missing = |moved: f64| -> Option<usize> {
        let (first, end) = (low(now.first()?), low(now.last()?));
        let due: Vec<&Glimpse> = last
            .iter()
            .filter(|row| low(row) + moved > first - 1.0 && low(row) + moved < end + 1.0)
            .collect();
        let found = due
            .iter()
            .filter(|before| {
                now.iter().any(|after| {
                    after.text == before.text && (low(after) - low(before) - moved).abs() < 2.0
                })
            })
            .count();
        let missing = due.len() - found;
        (found > 0 && (missing <= 1 || missing * 3 <= found)).then_some(missing)
    };
    // The amount by which the fewest are missing; of several, the nearest to the usual one.
    let far = |moved: f64| usual.map_or(moved, |usual| (moved - usual).abs());
    let moved = votes
        .into_iter()
        .filter_map(|vote| Some((missing(vote.0)?, vote.0)))
        .min_by(|a, b| a.0.cmp(&b.0).then(far(a.1).total_cmp(&far(b.1))))?
        .1;
    // Everything above where the uppermost row of the last look is now, is new.
    let edge = low(last.first()?) + moved;
    let fresh = now
        .iter()
        .position(|row| (low(row) - edge).abs() < 3.0)
        .unwrap_or_else(|| now.iter().filter(|row| low(row) < edge - 3.0).count());
    Some((now.len() - fresh, moved))
}

#[cfg(test)]
mod walk_tests {
    use super::*;

    fn node(role: Role, label: &str, frame: (f64, f64, f64, f64), children: Vec<Node>) -> Node {
        Node {
            role,
            native_role: String::new(),
            label: label.to_string(),
            value: String::new(),
            frame: Frame {
                x: frame.0,
                y: frame.1,
                width: frame.2,
                height: frame.3,
            },
            handle: 0,
            children,
        }
    }

    #[test]
    fn the_messages_are_not_the_strip_with_an_announcement() {
        let root = node(
            Role::Other,
            "",
            (118.0, 38.0, 1029.0, 852.0),
            vec![
                node(Role::List, "", (180.0, 150.0, 302.0, 739.0), vec![]),
                node(
                    Role::Button,
                    "a chat, 3",
                    (495.0, 112.0, 209.0, 20.0),
                    vec![],
                ),
                node(Role::List, "", (483.0, 205.0, 664.0, 564.0), vec![]),
                node(Role::List, "", (483.0, 149.0, 664.0, 64.0), vec![]),
            ],
        );
        let window = Window::of(&root);
        assert_eq!(window.chat_list.map(|list| list.frame.x), Some(180.0));
        assert_eq!(
            window.message_list.map(|list| list.frame.height),
            Some(564.0)
        );
        assert!(window.title.is_some());
    }

    fn look(rows: &[(&str, f64, f64)]) -> Vec<Glimpse> {
        rows.iter()
            .map(|(text, top, height)| Glimpse {
                text: text.to_string(),
                top: *top,
                height: *height,
            })
            .collect()
    }

    #[test]
    fn rows_on_screen_are_laid_against_the_saved_chat_in_step() {
        let day = NaiveDate::from_ymd_opt(2026, 7, 30).unwrap();
        let saved: Vec<(NaiveDate, String, &'static str)> = [
            ("23:15", "image"),
            ("20:27", "video"),
            ("20:20", "file"),
            ("20:11", "sticker"),
            ("00:54", "image"),
        ]
        .iter()
        .map(|(minute, kind)| (day, minute.to_string(), *kind))
        .collect();
        assert_eq!(next_saved(&saved, 0, Told::Picture, "23:15"), Some(0));
        // A video LINE says nothing of.
        assert_eq!(next_saved(&saved, 1, Told::Nothing, "20:27"), Some(1));
        // The file is passed over; the sticker is the next.
        assert_eq!(next_saved(&saved, 2, Told::Nothing, "20:11"), Some(3));
        // A sticker is never called a photo, and a wrong minute is never taken.
        assert_eq!(next_saved(&saved, 2, Told::Picture, "20:11"), None);
        assert_eq!(next_saved(&saved, 4, Told::Picture, "00:55"), None);
        assert_eq!(next_saved(&saved, 5, Told::Picture, "00:54"), None);
    }

    #[test]
    fn a_row_that_says_something_else_now_does_not_part_two_looks() {
        // The video grew by 40 and is told of otherwise; the row below it went down as far.
        let last = look(&[
            ("video", 176.0, 231.0),
            ("b", 407.0, 45.0),
            ("c", 452.0, 120.0),
        ]);
        let now = look(&[
            ("z", -45.0, 398.0),
            ("y", 353.0, 82.0),
            ("x", 435.0, 45.0),
            ("gone", 480.0, 271.0),
            ("b", 751.0, 46.0),
        ]);
        assert_eq!(known_rows(&last, &now, Some(150.0)), Some((2, 345.0)));
    }

    #[test]
    fn rows_that_all_say_something_else_are_found_by_where_they_went() {
        let last = look(&[
            ("video", 176.0, 231.0),
            ("day", 407.0, 45.0),
            ("c", 452.0, 120.0),
        ]);
        let now = look(&[
            ("z", -45.0, 398.0),
            ("y", 353.0, 82.0),
            ("x", 435.0, 45.0),
            ("gone", 480.0, 271.0),
            ("day!", 751.0, 46.0),
        ]);
        assert_eq!(known_rows(&last, &now, None), None);
        assert_eq!(known_rows(&last, &now, Some(310.0)), Some((2, 304.0)));
        // The turn before had not arrived yet.
        assert_eq!(known_rows(&last, &now, Some(155.0)), Some((2, 304.0)));
    }

    #[test]
    fn a_file_is_found_in_the_saved_chat_by_its_name_and_minute() {
        let chat = "2026.12.12 星期六\n10:05 Amy a report.pdf\n10:05 Amy another report.pdf\n\
                    2026.12.18 星期五\n10:05 Amy a report.pdf\n10:06 Amy a report.pdf\n";
        let days = days_of_named(chat, "10:05", "a report.pdf");
        assert_eq!(
            days,
            vec![
                NaiveDate::from_ymd_opt(2026, 12, 18).unwrap(),
                NaiveDate::from_ymd_opt(2026, 12, 12).unwrap()
            ]
        );
        assert!(days_of_named(chat, "10:05", "report.pdf").len() == 2);
        assert!(days_of_named(chat, "10:07", "a report.pdf").is_empty());
    }

    #[test]
    fn rows_seen_before_are_found_again_lower_down() {
        let last = look(&[("c", 100.0, 50.0), ("d", 150.0, 80.0), ("e", 230.0, 50.0)]);
        let now = look(&[
            ("a", 100.0, 60.0),
            ("b", 160.0, 40.0),
            ("c", 200.0, 50.0),
            ("d", 250.0, 80.0),
        ]);
        assert_eq!(known_rows(&last, &now, None), Some((2, 100.0)));
    }

    #[test]
    fn a_list_that_did_not_move_has_nothing_new() {
        let last = look(&[("c", 100.0, 50.0), ("d", 150.0, 80.0)]);
        assert_eq!(known_rows(&last, &last.clone(), None), Some((2, 0.0)));
    }

    #[test]
    fn looks_without_a_row_in_common_cannot_be_joined() {
        let last = look(&[("c", 100.0, 50.0)]);
        let now = look(&[("a", 100.0, 60.0), ("b", 160.0, 40.0)]);
        assert_eq!(known_rows(&last, &now, None), None);
    }

    #[test]
    fn rows_that_repeat_are_placed_by_how_far_the_list_usually_goes() {
        // Five photos of one minute, each 100 high; three in view at a time.
        let last = look(&[
            ("p", 100.0, 100.0),
            ("p", 200.0, 100.0),
            ("p", 300.0, 100.0),
        ]);
        let now = last.clone();
        // Nothing else to go by: the list is taken to have stood still.
        assert_eq!(known_rows(&last, &now, None), Some((3, 0.0)));
        // It went 200 the times before: one row is known, two are new.
        assert_eq!(known_rows(&last, &now, Some(200.0)), Some((1, 200.0)));
    }

    #[test]
    fn a_row_that_changed_its_height_is_still_the_same_row() {
        // The uppermost row of the last look lost 22 of its height while the list went 77.
        let last = look(&[("a", 195.0, 151.0), ("b", 346.0, 127.0), ("c", 473.0, 74.0)]);
        let now = look(&[
            ("z", 141.0, 153.0),
            ("a", 294.0, 129.0),
            ("b", 423.0, 127.0),
            ("c", 550.0, 74.0),
        ]);
        assert_eq!(known_rows(&last, &now, None), Some((3, 77.0)));
    }
}

#[cfg(test)]
mod photo_tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    #[test]
    fn a_saved_chat_tells_which_messages_are_files() {
        let text = "\u{feff}[LINE] 與小明的聊天\n儲存日期： 2026/12/27 12:00\n\n2026.12.26 星期六\n\
                    09:05\t小明\t早\n09:06\t小明\t照片\n09:06\t小明\t貼圖\n下午 01:07\t阿華\t[Photo]\n\
                    2026/12/27(日)\n10:00 小明 給我 照片\n10:01 小明 影片\n";
        assert_eq!(
            saved_files(text),
            [
                (day(26), "09:06".to_string(), "image"),
                (day(26), "09:06".to_string(), "sticker"),
                (day(26), "13:07".to_string(), "image"),
                // Parted by spaces, a message that ends in the word cannot be told from a
                // photo; such a minute then has more files than rows, and is left out.
                (day(27), "10:00".to_string(), "image"),
                (day(27), "10:01".to_string(), "video"),
            ]
        );
    }

    #[test]
    fn rows_are_photos_only_where_the_saved_chat_agrees() {
        let saved = [
            (day(26), "09:06".to_string(), "image"),
            (day(26), "09:06".to_string(), "sticker"),
            (day(26), "13:07".to_string(), "image"),
            (day(27), "10:00".to_string(), "image"),
            (day(27), "10:00".to_string(), "image"),
        ];
        let rows = [
            (day(26), "09:06".to_string(), 11),
            (day(26), "13:07".to_string(), 13),
            // One row for two photos: an album, or a row not told yet.
            (day(27), "10:00".to_string(), 14),
            // Nothing saved for this minute.
            (day(27), "10:09".to_string(), 15),
        ];
        assert_eq!(
            photo_rows(&rows, &saved),
            [
                (day(26), "09:06".to_string(), Some(11)),
                (day(26), "13:07".to_string(), Some(13)),
            ]
        );
    }
}
