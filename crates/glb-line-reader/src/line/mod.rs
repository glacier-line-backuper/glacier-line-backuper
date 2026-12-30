//! LINE's screens, and how one chat is read off them. All the chats of an app, one after the
//! other, are the matter of [`chats`].

pub mod chats;
pub mod parse;
pub mod phone;

pub use chats::*;

use crate::control::Control;
use crate::keep::{Keeper, Shots};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result};
use chrono::{NaiveDate, NaiveTime};
use parse::{Item, Sender};
use regex::Regex;
use serde::Serialize;
use std::sync::{Arc, LazyLock};
use std::thread::sleep;
use std::time::{Duration, Instant};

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

    /// What a message or a notice says, whole or in part.
    fn words(&self) -> Option<&str> {
        match &self.entry {
            Entry::Item(Item::Message { text, .. } | Item::Notice(text)) => Some(text),
            Entry::Piece { piece, .. } => Some(piece.said.as_ref().unwrap_or(&piece.text)),
            _ => None,
        }
    }

    /// The mark of a photo, a video or a sticker and its time, the lower end of its row being
    /// in view.
    fn timed_mark(&self) -> Option<(&str, NaiveTime)> {
        match &self.entry {
            Entry::Item(Item::Message { text, time, .. }) => Some((text.as_str(), *time)),
            Entry::Piece {
                upper: false,
                piece,
            } if piece.said.is_none() => piece.time.map(|time| (piece.text.as_str(), time)),
            _ => None,
        }
        .filter(|(text, _)| text.starts_with('['))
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
    today: NaiveDate,
    /// Whether the rows are read from pictures: then a row in view as a whole shows all
    /// there is to see of it, and a message without a time is one whose time was not found.
    pictures: bool,
}

fn seen(rows: &[Node], view: View, edges: Edges) -> Vec<Seen> {
    let mut all = Vec::new();
    for row in rows {
        let found = phone::entries(row, view.today);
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
            // (Rows read from pictures are given whole or not at all: what the edge cuts is
            // put together before, and may reach past the list.)
            if !view.pictures && ((cut_at_top && !edges.top) || (cut_at_bottom && !edges.bottom)) {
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
            if let Some(piece) = one.piece.filter(|_| matches!(one.item, Item::Notice(_))) {
                // In a picture nothing more of it will come into view: it is kept as it is.
                if view.pictures {
                    let item = Item::Untimed {
                        sender: piece.sender,
                        text: piece.text,
                    };
                    all.push(Seen {
                        text: format!("{item:?}"),
                        top: one.frame.y,
                        height: one.frame.height,
                        entry: Entry::Item(item),
                    });
                }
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
    /// Which stretch of the chat it was seen in: see [`Strip::stretch`].
    stretch: usize,
    /// Tells it from all others, wherever it is put.
    id: usize,
}

impl Placed {
    /// Whether this is the message `other` with the name of who sent it, which `other`
    /// lacks: the same time and words, and `other` lies in the room this one takes (it is
    /// the lower end of it, seen when the rest was hidden).
    fn names(&self, other: &Placed) -> bool {
        let (
            Entry::Item(Item::Message {
                sender: Sender::Named(_),
                text,
                time,
            }),
            Entry::Item(Item::Message {
                sender: Sender::Unnamed,
                text: other_text,
                time: other_time,
            }),
        ) = (&self.entry, &other.entry)
        else {
            return false;
        };
        text == other_text
            && time == other_time
            && self.at < other.at - SAME_PLACE
            && self.at + self.height > other.at + other.height - SAME_PLACE
    }

    /// Whether this is the row that stands at `at` and is `height` high: at the same place,
    /// or, both seen whole, taking the same room.
    fn is_at(&self, at: f64, room: Option<(f64, f64)>) -> bool {
        (self.at - at).abs() < SAME_PLACE
            || (self.whole()
                && room.is_some_and(|room| same_room(room, (self.at, self.at + self.height))))
    }

    /// Whether this can only be a day where `other` is none. In a picture the day that floats
    /// under the top of a list on its way looks like a divider, and lies over a row that is
    /// not seen for it: that row, once it is, is not to be taken for the day.
    fn is_day_over(&self, other: &Entry) -> bool {
        is_day(&self.entry) && !is_day(other)
    }

    fn whole(&self) -> bool {
        !matches!(self.entry, Entry::Piece { .. })
    }
}

/// The first and the last row that `known` and `now` have in common, each as its place in
/// `now` and in `known`, when most rows stand `ahead` places further on in `now`. The rows are
/// paired in their order, as many as can be and rather side by side than with others between.
fn ends_in_common(
    known: &[Seen],
    now: &[Seen],
    ahead: isize,
) -> Option<((usize, usize), (usize, usize))> {
    // So many rows at most have come or gone from one look to the next.
    const APART: isize = 32;
    const WIDE: usize = 2 * APART as usize + 1;
    // For each row of `now` and each row of `known` near where it should be: what the best
    // pairing up to there is worth with the pair it begins and ends with, and the same if the
    // two rows are a pair themselves.
    type Best = (u32, Option<((usize, usize), (usize, usize))>);
    let mut above: Vec<(Best, Best)> = vec![Default::default(); WIDE];
    let mut best: Best = (0, None);
    for (at, row) in now.iter().enumerate() {
        let mut here: Vec<(Best, Best)> = vec![Default::default(); WIDE];
        for place in 0..WIDE {
            let other = at as isize - ahead + place as isize - APART;
            // The same row of `known` stands one place further on in the line above, and the
            // row before it in the same place.
            let mut most = above.get(place + 1).map_or((0, None), |cell| cell.0);
            if place > 0 && here[place - 1].0.0 > most.0 {
                most = here[place - 1].0;
            }
            let mut pair: Best = (0, None);
            if let Some(was) = usize::try_from(other).ok().and_then(|at| known.get(at))
                && (was.text == row.text || was.entry == row.entry)
            {
                let (up_to, beside) = above[place];
                let from = if beside.0 > 0 && beside.0 + 1 >= up_to.0 {
                    (beside.0 + 1, beside.1)
                } else {
                    up_to
                };
                let this = (at, other as usize);
                pair = (from.0 + 2, Some((from.1.map_or(this, |ends| ends.0), this)));
                if pair.0 > most.0 {
                    most = pair;
                }
            }
            here[place] = (most, pair);
            if most.0 > best.0 {
                best = most;
            }
        }
        above = here;
    }
    best.1
}

/// Lay what a list tells now over what it told before, both in the order of the chat: the
/// rows the two have in common are found by what they read as. Whether they had any in common;
/// if not, `now` is taken to be older, since the list is only ever moved towards its beginning.
///
/// And which of all the rows the first of `known` and the first of `now` are.
fn laid_over(known: Vec<Seen>, now: Vec<Seen>) -> (Vec<Seen>, bool, (usize, usize)) {
    if known.is_empty() || now.is_empty() {
        return (if now.is_empty() { known } else { now }, true, (0, 0));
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
        // Rows may have gone or come in between since, so one end of `now` need not stand as
        // many rows from `known`'s as the other: each end is found by the rows that are there.
        if let Some((first, last)) = ends_in_common(&known, &now, ahead) {
            // What `known` holds beyond the end of `now` is kept, for LINE lets go of rows
            // far from what is shown. Where `now` goes on as far itself, what it tells holds.
            let (over, beyond) = (now.len() - 1 - last.0, known.len() - 1 - last.1);
            let tail = known.len() - if beyond > over { beyond } else { 0 };
            // And so is what `known` holds before the beginning of `now`.
            let before = if ahead < 0 { first.1 } else { 0 };
            let firsts = (first.0.saturating_sub(first.1), before);
            let mut all: Vec<Seen> = known[..before].to_vec();
            all.extend(now);
            all.extend(known.into_iter().skip(tail));
            return (all, true, if before > 0 { (0, before) } else { firsts });
        }
    }
    let first = now.len();
    let mut all = now;
    all.extend(known);
    (all, false, (first, 0))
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
    /// For each row of the last look the [`Placed::id`] of the row it is.
    last_ids: Vec<usize>,
    /// How many ids were given out.
    ids: usize,
    /// Whether a look was taken in yet.
    begun: bool,
    /// Whether how far the list moved before the look to come is known from the device.
    sure: bool,
    /// How often a look shared no row with the one before, so that rows may be missing.
    gaps: usize,
    /// Whether how far the list moved is known to the dot (from the pictures of the
    /// screen): then no row is looked for near its place to set the place right.
    exact: bool,
    /// Whether the rows are read from pictures: then rows that read the same are often
    /// not the same row (a photo not yet fetched, a card of one kind).
    read: bool,
    /// Where the last look stood in the chat.
    last_offset: f64,
    /// Which stretch of the chat the looks are in now. Within a stretch every row's place
    /// is known against the others'; a look that could not be joined to anything known
    /// begins a new one, set clear of the others, until a look shows where it lies.
    stretch: usize,
    /// How many stretches were begun.
    stretches: usize,
    /// The stretches begun with a place where rows may be missing before them.
    apart: Vec<usize>,
    /// What the screen itself tells of where the list stands ([`Screen::place`]): for each
    /// of its stretches the one of the strip it is, and what a row's place in the chat is
    /// more than its place on the screen less how far the screen says the list had gone.
    told: Vec<(u32, usize, f64)>,
    /// Whether the list is known to stand at its newest end (it would not go further that
    /// way): a look there that shares nothing with what is known is newer than all of it.
    newest: bool,
    /// Whether the first look was somewhere in the chat, not at its newest message: a row its
    /// lower edge cut is in the part that was read before.
    from_here: bool,
    /// The screens that are kept, by the places of the rows.
    shots: Shots,
}

const SAME_PLACE: f64 = 3.0;

/// How far a row may be from where it should be when one near it went away, came in or
/// changed its height. (On LINE for Android 136 were seen: a sign that went.)
const SHIFT: f64 = 200.0;

/// Whether `part` is an end of the message `whole` shows as a whole, by what the two show.
fn part_of(whole: &Entry, part: &Entry) -> bool {
    let (Entry::Item(Item::Message { sender, text, time }), Entry::Piece { upper, piece }) =
        (whole, part)
    else {
        return false;
    };
    piece.said.as_ref().is_none_or(|said| said == text)
        && if *upper {
            piece.sender == *sender || piece.sender == Sender::Unknown
        } else {
            piece.time.is_none_or(|shown| shown == *time)
        }
}

/// Whether the two are views of the same end of one message, as far as they tell.
fn same_end(a: &Entry, b: &Entry) -> bool {
    matches!((a, b), (Entry::Piece { upper: a, .. }, Entry::Piece { upper: b, .. }) if a == b)
        && !unlike(a, b)
}

/// Whether two rows an app told are certainly not the same one: they are of another kind, or
/// say something else.
fn unlike(a: &Entry, b: &Entry) -> bool {
    match (a, b) {
        (Entry::Piece { upper: a, piece: p }, Entry::Piece { upper: b, piece: q }) => {
            a != b || p.said.is_some() && q.said.is_some() && p.said != q.said
        }
        (Entry::Piece { piece, .. }, whole) | (whole, Entry::Piece { piece, .. }) => match whole {
            Entry::Item(Item::Message { text, .. }) => {
                piece.said.as_ref().is_some_and(|said| said != text)
            }
            _ => true,
        },
        _ => a != b,
    }
}

/// How far a row went between two looks, if `old` and `new` may be the same one.
fn way(old: &Seen, new: &Seen) -> Option<f64> {
    let end = |whole: &Seen, part: &Seen| match part.entry {
        Entry::Piece { upper: true, .. } => whole.top,
        _ => whole.top + whole.height,
    };
    match (&old.entry, &new.entry) {
        (Entry::Piece { upper: a, .. }, Entry::Piece { upper: b, .. }) => {
            (a == b && old.text == new.text).then(|| new.anchor() - old.anchor())
        }
        (_, Entry::Piece { .. }) => {
            part_of(&old.entry, &new.entry).then(|| new.anchor() - end(old, new))
        }
        (Entry::Piece { .. }, _) => {
            part_of(&new.entry, &old.entry).then(|| end(new, old) - old.anchor())
        }
        _ => (old.text == new.text).then_some(new.top - old.top),
    }
}

/// Whether two rows, each from its upper to its lower edge, take the same room: more than
/// half of the lower one of them.
fn same_room(a: (f64, f64), b: (f64, f64)) -> bool {
    let shared = a.1.min(b.1) - a.0.max(b.0);
    shared * 2.0 > (a.1 - a.0).min(b.1 - b.0)
}

/// Whether this is the mark of something known to be no text.
fn media(text: &str) -> bool {
    text.starts_with('[') && text != parse::MEDIA_PLACEHOLDER
}

impl Strip {
    /// How far the rows moved down the screen between the last look and this one.
    ///
    /// Every pair of rows that read the same proposes a distance. A distance is possible if it
    /// lays the two looks over each other without a contradiction: wherever both looks cover the
    /// same place, they show the same row. Among the possible ones the one nearest to `expected`
    /// wins, since rows that read the same (photos in a row) allow several.
    fn movement(&self, now: &[Seen], expected: f64) -> Option<f64> {
        self.movements(now, expected).0
    }

    /// As [`Strip::movement`], and whether the rows allowed another distance as well.
    fn movements(&self, now: &[Seen], expected: f64) -> (Option<f64>, bool) {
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
        let mut all: Vec<f64> = Vec::new();
        for old in &self.last {
            for new in now.iter().filter(|new| same(old, new)) {
                let moved = new.anchor() - old.anchor();
                if !possible(moved) {
                    continue;
                }
                all.push(moved);
                if best.is_none_or(|other| (moved - expected).abs() < (other - expected).abs()) {
                    best = Some(moved);
                }
            }
        }
        // Where the device told how far the list went, a distance far from that is the one of
        // two rows that only read alike.
        if self.sure && !self.read {
            best = best.filter(|best| (best - expected).abs() <= expected.abs() * 0.2 + SHIFT);
        }
        let other = best.is_some_and(|best| all.iter().any(|one| (one - best).abs() > SAME_PLACE));
        (best, other)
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

    /// How far the rows moved since the last look, told by rows of this look that were
    /// taken in at any time before: where the list went back by itself to what is known
    /// already, further than to the last look. Three rows at least must be found again at
    /// their places to one another, not all reading the same (photos in a row are found
    /// everywhere), no row of the look may stand where another one is known, and no other
    /// place may do as well.
    fn among(&self, now: &[Seen]) -> Option<f64> {
        let (offset, _) = self.among_rows(now, |_| true)?;
        Some(self.offset - offset)
    }

    /// As [`Strip::among`], among the rows `of` holds for only: what must be added to a
    /// row's place on the screen for its place in the chat by them, and the stretch of the
    /// first row found again.
    fn among_rows(&self, now: &[Seen], of: impl Fn(&Placed) -> bool) -> Option<(f64, usize)> {
        let known: Vec<&Placed> = self.rows.iter().filter(|row| of(row)).collect();
        let rows: Vec<&Seen> = now.iter().filter(|row| row.whole()).collect();
        let alike = |row: &Seen, known: &Placed| {
            known.entry == row.entry && (known.height - row.height).abs() < 1.0
        };
        let mut offsets: Vec<f64> = Vec::new();
        for row in &rows {
            for known in known.iter().filter(|known| alike(row, known)) {
                let offset = known.at - row.top;
                if !offsets
                    .iter()
                    .any(|other| (other - offset).abs() < SAME_PLACE)
                {
                    offsets.push(offset);
                }
            }
        }
        let fits = |offset: f64| {
            let mut found: Vec<&Entry> = Vec::new();
            for row in &rows {
                let at = row.top + offset;
                if known
                    .iter()
                    .any(|known| alike(row, known) && (known.at - at).abs() < SAME_PLACE)
                {
                    found.push(&row.entry);
                } else if known.iter().any(|known| {
                    known.whole()
                        && same_room((at, at + row.height), (known.at, known.at + known.height))
                }) {
                    return false;
                }
            }
            found.len() >= 3 && found.iter().any(|entry| *entry != found[0])
        };
        let mut fitting = offsets.into_iter().filter(|offset| fits(*offset));
        let offset = fitting.next()?;
        if fitting.next().is_some() {
            return None;
        }
        let stretch = rows.iter().find_map(|row| {
            let at = row.top + offset;
            known
                .iter()
                .find(|known| alike(row, known) && (known.at - at).abs() < SAME_PLACE)
                .map(|known| known.stretch)
        })?;
        Some((offset, stretch))
    }

    /// How far the rows moved since the last look that was taken in, by where the screen
    /// itself says the list stands now, if that is in a stretch the strip has looks of.
    /// `step` is how far the screen says the list went since that look, if it could follow
    /// it all the way: where the list has come into another stretch like that, the one it
    /// came from is known to lie beside it, and its rows are put where they belong.
    fn found(&mut self, place: (u32, f64), step: Option<f64>) -> Option<f64> {
        let (_, stretch, sum) = *self.told.iter().find(|(told, ..)| *told == place.0)?;
        let moved = self.offset - (sum - place.1);
        if stretch != self.stretch {
            let here = self.stretch;
            self.stretch = stretch;
            if let Some(step) = step {
                // With its rows where they belong, the last look is `step` from this one.
                self.laid_to(here, step - moved);
                return Some(step);
            }
        }
        Some(moved)
    }

    /// The stretch `here`, which the looks were in, turned out to lie `shift` from where it
    /// was put, in the stretch they are in now: its rows are put there, and those known there already are not
    /// kept twice. The place between the two is one where the chat is whole after all.
    fn laid_to(&mut self, here: usize, shift: f64) {
        let other = self.stretch;
        let (moved, mut rows): (Vec<Placed>, Vec<Placed>) = std::mem::take(&mut self.rows)
            .into_iter()
            .partition(|row| row.stretch == here);
        for mut row in moved {
            row.at += shift;
            row.stretch = other;
            let room = row.whole().then_some((row.at, row.at + row.height));
            let read = self.read;
            if !rows
                .iter()
                .any(|known| known.is_at(row.at, room) && !(read && known.is_day_over(&row.entry)))
            {
                rows.push(row);
            }
        }
        self.rows = rows;
        for told in self.told.iter_mut().filter(|told| told.1 == here) {
            told.1 = other;
            told.2 += shift;
        }
        self.shots.laid(Some(here), other, shift);
        self.offset += shift;
        self.last_offset += shift;
        if let Some(at) = self.apart.iter().position(|apart| *apart == here) {
            self.apart.remove(at);
            self.gaps = self.gaps.saturating_sub(1);
        }
    }

    /// The look just taken in stands where the screen says: remembered for [`Strip::found`].
    fn stands(&mut self, place: (u32, f64)) {
        let told = (place.0, self.stretch, self.offset + place.1);
        match self.told.iter_mut().find(|(known, ..)| *known == place.0) {
            Some(known) => *known = told,
            None => self.told.push(told),
        }
    }

    /// How far the rows moved since the last look, if this look can be joined to it.
    fn joins(&self, now: &[Seen], expected: f64) -> Option<f64> {
        if !self.begun {
            return Some(0.0);
        }
        // Told by the pictures to the dot, the way the list went is not asked of the rows
        // again: where the same thing stands several times in a row (photos, cards), rows
        // found again say several distances, and the day that floats over a list that has
        // just moved can make the wrong one of them look like the only one possible.
        if self.exact {
            return Some(expected);
        }
        let whole = |rows: &[Seen]| rows.iter().any(Seen::whole);
        // What shares nothing with the last look may still show rows that were taken in
        // before it (the list went back by itself): then it stands where those are.
        let among = || {
            if self.sure { None } else { self.among(now) }
        };
        let agreed = || {
            if self.read {
                None
            } else {
                self.agreed(now, expected)
            }
        };
        let pushed = || self.pushed(now, expected);
        self.movement(now, expected)
            .or_else(agreed)
            .or_else(pushed)
            .or_else(among)
            .or_else(|| {
                // A row says that the told distance cannot be: better to go back a little and
                // look again.
                if self.disagrees(now, expected) {
                    return None;
                }
                // In the middle of a message higher than the list no row is in view as a whole,
                // and nothing can be found again: the list then went as far as the finger did.
                // And where the device itself tells how far the list went, its word holds
                // whether rows are found again or not: rows read from a picture may read
                // differently each time.
                (self.sure || !whole(now) || !whole(&self.last)).then_some(expected)
            })
    }

    /// How far the list went by the rows alone, where no distance fits all of them: a row
    /// went away or came between the looks, or changed its height when its picture came, and
    /// the rows over it and under it went differently far. Rows that read alike are left out.
    /// Two rows at least must say the same, or the device something near it.
    fn agreed(&self, now: &[Seen], expected: f64) -> Option<f64> {
        let once = |rows: &[Seen], row: &Seen| {
            row.whole() && rows.iter().filter(|other| other.text == row.text).count() == 1
        };
        let ways: Vec<f64> = now
            .iter()
            .filter(|new| once(now, new))
            .filter_map(|new| {
                let old = self.last.iter().find(|old| old.text == new.text)?;
                once(&self.last, old).then_some(new.top - old.top)
            })
            .collect();
        let alike = |ways: &[f64], way: f64| {
            let same = ways
                .iter()
                .filter(|other| (*other - way).abs() < SAME_PLACE);
            same.count()
        };
        // Three that went the same way are believed against the device, which may count a
        // sign that went and a picture that grew, both at once.
        let far = ways.iter().copied().find(|way| alike(&ways, *way) >= 3);
        let ways: Vec<f64> = ways
            .into_iter()
            .filter(|way| (way - expected).abs() <= SHIFT)
            .collect();
        ways.iter()
            .copied()
            .find(|way| alike(&ways, *way) >= 2)
            .or(far)
            .or_else(|| ways.first().copied().filter(|_| self.sure))
    }

    /// What the two looks have in common that stands once in each, by its words.
    fn known_again<'s>(&'s self, now: &'s [Seen]) -> impl Iterator<Item = (&'s Seen, &'s Seen)> {
        let once = |rows: &[Seen], words: &str| {
            rows.iter().filter(|row| row.words() == Some(words)).count() == 1
        };
        self.last.iter().filter_map(move |old| {
            let words = old.words()?;
            let new = now.iter().find(|new| new.words() == Some(words))?;
            (once(&self.last, words) && once(now, words)).then_some((old, new))
        })
    }

    /// How far the list went where rows were pushed down besides: LINE lays out an older
    /// message and puts something under it a moment later (the card of a link, some 430 to
    /// 560 points high on a phone), and every row below goes down by that, which Android does
    /// not tell as scrolling. Asked only where no row went as far as the device told. One
    /// message that stands once in both looks is enough if it is text; two must agree if they
    /// are notices or marks such as `[照片]`, for those read alike.
    fn pushed(&self, now: &[Seen], expected: f64) -> Option<f64> {
        if self.read || !self.sure || expected <= 0.0 {
            return None;
        }
        let ways: Vec<(f64, usize)> = self
            .known_again(now)
            .filter_map(|(old, new)| {
                let way = way(old, new).filter(|way| *way > expected + SAME_PLACE)?;
                let mark = old.words().is_some_and(|words| words.starts_with('['))
                    || matches!(old.entry, Entry::Item(Item::Notice(_)));
                Some((way, if mark { 1 } else { 2 }))
            })
            .collect();
        ways.iter().map(|(way, _)| *way).find(|way| {
            let agree = ways
                .iter()
                .filter(|(other, _)| (other - way).abs() < SAME_PLACE);
            agree.map(|(_, says)| says).sum::<usize>() >= 2
        })
    }

    /// Whether a row that stands once in both looks cannot be where the told distance puts it,
    /// and nothing says where it is: or its lower end was seen, and now its upper end below.
    /// Or whether one that ought to be well in view by that distance is nowhere to be seen.
    fn disagrees(&self, now: &[Seen], expected: f64) -> bool {
        if self.read || !self.sure || expected <= 0.0 {
            return false;
        }
        let gone = now.first().zip(now.last()).is_some_and(|(first, last)| {
            let view = first.top + 60.0..last.top + last.height - 60.0;
            self.last.iter().any(|old| {
                // Of an upper end, or a part that does not show its words, too little is known.
                let says = !matches!(
                    &old.entry,
                    Entry::Piece { upper, piece } if *upper || piece.said.is_none()
                );
                // (A mark such as `[照片]` may become another one when the picture comes.)
                let words = old.words().filter(|words| says && !words.starts_with('['));
                // An upper end at the edge that does not show its words yet may be the row.
                let at = old.anchor() + expected;
                let hidden = matches!(
                    &last.entry,
                    Entry::Piece { upper: true, piece }
                        if piece.said.is_none() && !media(&piece.text)
                ) && (last.top - at).abs() < SHIFT;
                words.filter(|_| !hidden).is_some_and(|words| {
                    view.contains(&at) && !now.iter().any(|new| new.words() == Some(words))
                })
            })
        });
        // Photos read alike, but not one that is the only one of its minute in both looks. Those
        // sent in one minute may be mistaken for each other: so it is looked at once more, and
        // nothing is moved by it.
        let only = |rows: &[Seen], mark: (&str, NaiveTime)| {
            let mut found = rows.iter().filter(|row| row.timed_mark() == Some(mark));
            let end = found.next().map(|row| row.top + row.height);
            end.filter(|_| found.next().is_none())
        };
        let below = self.last.iter().filter_map(Seen::timed_mark).any(|mark| {
            only(&self.last, mark)
                .zip(only(now, mark))
                .is_some_and(|(old, new)| new > old + expected + SHIFT)
        });
        gone || below
            || self.known_again(now).any(|(old, new)| {
                way(old, new).is_some_and(|way| way > expected + SHIFT)
                    || matches!(
                        (&old.entry, &new.entry),
                        (
                            Entry::Piece { upper: false, .. },
                            Entry::Piece { upper: true, .. }
                        )
                    ) && old.top + old.height + expected < new.top
            })
    }

    /// Whether a row whose words stand once in each of the two looks went a little less or
    /// more far than `moved`.
    fn parted(&self, now: &[Seen], moved: f64) -> bool {
        let once = |rows: &[Seen], row: &Seen| {
            row.whole() && rows.iter().filter(|other| other.text == row.text).count() == 1
        };
        now.iter().filter(|new| once(now, new)).any(|new| {
            self.last
                .iter()
                .find(|old| old.text == new.text && once(&self.last, old))
                .is_some_and(|old| {
                    let off = (new.top - old.top - moved).abs();
                    (SAME_PLACE..SHIFT).contains(&off)
                })
        })
    }

    /// Where rows of the two looks went differently far: finds the rows of the last look
    /// again in this one, each at most once and in their order, and moves the places of what
    /// is known so that they are true for this look. Gives how far the look as a whole is to
    /// be put, or nothing if no row is found again.
    fn settle(&mut self, now: &[Seen], moved: f64, expected: f64) -> Option<f64> {
        if self.last_ids.len() != self.last.len() {
            return None;
        }
        let told = if self.sure { expected } else { moved };
        // A row whose words stand once in each of the two looks is the same one however far
        // the change moved it, though that be more than its own height; what the rest went is
        // measured by those too.
        let once = |rows: &[Seen], row: &Seen| {
            row.whole() && rows.iter().filter(|other| other.text == row.text).count() == 1
        };
        let last_once: Vec<bool> = self.last.iter().map(|row| once(&self.last, row)).collect();
        let now_once: Vec<bool> = now.iter().map(|row| once(now, row)).collect();
        // What it is worth to take the two for the same row: nothing if they cannot be. Rows
        // over the place that changed went `moved`, those under it as far as the device told.
        // Two rows that read alike stand at least the height of one apart.
        let worth = |i: usize, j: usize| -> f64 {
            let (old, new) = (&self.last[i], &now[j]);
            let Some(way) = way(old, new) else { return 0.0 };
            let off = (way - moved).abs().min((way - told).abs());
            let most = if old.whole() && new.whole() && !(last_once[i] && now_once[j]) {
                SHIFT.min(old.height.min(new.height) * 0.95)
            } else {
                SHIFT
            };
            if off < most {
                1.0 - off / 100_000.0
            } else {
                0.0
            }
        };
        // The most pairs, and of as many those that went most nearly as far as they should.
        let (n, m) = (self.last.len(), now.len());
        let mut best = vec![vec![0.0f64; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                best[i][j] = best[i + 1][j].max(best[i][j + 1]);
                let worth = worth(i, j);
                if worth > 0.0 {
                    best[i][j] = best[i][j].max(worth + best[i + 1][j + 1]);
                }
            }
        }
        // Where each row found again was put, and how far it went.
        let mut pairs: Vec<(f64, f64)> = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            let worth = worth(i, j);
            if worth > 0.0 && best[i][j] == worth + best[i + 1][j + 1] {
                let known = self.rows.iter().find(|row| row.id == self.last_ids[i]);
                if let (Some(known), Some(way)) = (known, way(&self.last[i], &now[j])) {
                    pairs.push((known.at, way));
                }
                i += 1;
                j += 1;
            } else if best[i][j] == best[i + 1][j] {
                i += 1;
            } else {
                j += 1;
            }
        }
        // Most of the chat lies beyond the end the list came from: that stays where it is,
        // and the few rows on the other side of the change are moved to agree with it.
        let by = if expected >= 0.0 {
            pairs.last()?.1
        } else {
            pairs.first()?.1
        };
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        for row in &mut self.rows {
            if row.stretch == self.stretch {
                let near = pairs
                    .iter()
                    .rev()
                    .find(|(at, _)| *at <= row.at + 0.01)
                    .unwrap_or(&pairs[0]);
                row.at += near.1 - by;
            }
        }
        Some(by)
    }

    /// Take in one look. `expected` is how far the list was asked to move since the last one.
    /// Returns how far it did move (if that could be told) and how many rows are new.
    fn add(&mut self, now: Vec<Seen>, expected: f64) -> (Option<f64>, usize) {
        let (found, other) = if self.begun {
            self.movements(&now, expected)
        } else {
            (None, false)
        };
        let mut moved = self.joins(&now, expected);
        // A distance that lays the two looks over each other may still leave a row elsewhere
        // that changed its height, where little else is in view.
        let found = found.filter(|found| self.read || !self.parted(&now, *found));
        let mut settled = false;
        if self.begun
            && !self.read
            && found.is_none()
            && let Some(by) = moved
            && let Some(by) = self.settle(&now, by, expected)
        {
            moved = Some(by);
            settled = true;
        }
        // Read from pictures, with nothing but rows that read alike to tell how far the
        // list went, and those allowing more than one distance: the one taken is a guess,
        // and rows may be missing or twice there.
        if self.read && !self.exact && found.is_some() && other {
            self.gaps += 1;
        }
        self.begun = true;
        // Where the way the list went was only taken from the finger, the place may be off by
        // a little, and rows known already would be taken for new ones. They are looked for
        // near where they should be, and the place is set right by them.
        let guessed = moved.is_some() && found.is_none() && !settled;
        match moved {
            Some(moved) => {
                self.offset -= moved;
                if guessed && !self.exact {
                    self.offset += self.correction(&now);
                }
            }
            None => {
                // Nothing in common with the last look: put this one clear of everything known,
                // on the side the list was moved to, and remember that rows may be missing.
                // At the newest end of the list it is newer than everything known,
                // whichever way the list was moved: messages that came in meanwhile.
                self.gaps += 1;
                if now.is_empty() {
                    self.last = now;
                    self.last_ids.clear();
                    return (None, 0);
                }
                self.stretches += 1;
                self.stretch = self.stretches;
                self.apart.push(self.stretch);
                let span = now.last().map_or(0.0, |r| r.top + r.height) - now[0].top;
                self.offset = if expected >= 0.0 && !self.newest {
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
        // Where the pictures tell to the dot how far the list went, two looks that both
        // cover a stretch must show the same rows in it. A row that one of them has between
        // rows the other one read, and the other one has not, was passed over or made up by
        // one of the two: both are kept, and the place is counted as one where the chat
        // may not be whole.
        if self.exact && moved.is_some() {
            let placed = |rows: &[Seen], offset: f64| -> Vec<(f64, f64)> {
                rows.iter()
                    .filter(|row| row.whole())
                    .map(|row| (row.top + offset, row.top + row.height + offset))
                    .collect()
            };
            let before = placed(&self.last, self.last_offset);
            let after = placed(&now, self.offset);
            let alone = |rows: &[(f64, f64)], others: &[(f64, f64)]| {
                let (Some(first), Some(last)) = (others.first(), others.last()) else {
                    return 0;
                };
                rows.iter()
                    .filter(|(top, bottom)| {
                        *top > first.0 + SAME_PLACE
                            && *bottom < last.1 - SAME_PLACE
                            && !others
                                .iter()
                                .any(|other| same_room((*top, *bottom), *other))
                    })
                    .count()
            };
            if alone(&before, &after) + alone(&after, &before) > 0 {
                self.gaps += 1;
            }
        }
        // In a stretch set apart from the others (nothing was known where it began): where
        // a look of it shows rows of another one, it is known where it lies, and its rows
        // are put there. Reading upwards from messages that came in meanwhile comes to
        // those that were read before.
        if moved.is_some() && self.apart.contains(&self.stretch) {
            let here = self.stretch;
            if let Some((offset, other)) = self.among_rows(&now, |row| row.stretch != here) {
                let shift = offset - self.offset;
                self.stretch = other;
                self.laid_to(here, shift);
            }
        }
        self.last_offset = self.offset;
        let mut gained = 0;
        let mut ids = Vec::with_capacity(now.len());
        for row in &now {
            // A lower part is put just above its lower end: after everything above the row
            // and before everything below it, wherever the row begins. Not so near the end
            // that it would be taken for the row that follows.
            let at = match row.entry {
                Entry::Piece { upper: false, .. } => row.top + row.height - 2.0 * SAME_PLACE,
                _ => row.top,
            } + self.offset;
            // With the place known to the dot, a whole row that takes the room of a known
            // one is that row, wherever its edges were found this time.
            let room = (row.top + self.offset, row.top + row.height + self.offset);
            let room = (self.exact && row.whole()).then_some(room);
            let placed = Placed {
                at,
                height: row.height,
                entry: row.entry.clone(),
                stretch: self.stretch,
                id: self.ids,
            };
            self.ids += 1;
            // Of the rows known in its room, the one it names (if any): the day that
            // floats under the top of a list that has just moved may have been read where
            // it lay over the same message.
            let known = self
                .rows
                .iter()
                .position(|known| known.is_at(at, room) && placed.names(known))
                .or_else(|| {
                    self.rows.iter().position(|known| {
                        !self.read && known.is_at(at, room) && known.entry == row.entry
                    })
                })
                .or_else(|| {
                    self.rows.iter().position(|known| {
                        known.is_at(at, room) && !(self.read && known.is_day_over(&row.entry))
                    })
                });
            match known {
                None => {
                    ids.push(placed.id);
                    self.rows.push(placed);
                    gained += 1;
                }
                Some(known) => {
                    let id = self.rows[known].id;
                    let was = &self.rows[known];
                    // What an app tells of a row is what it says: another one may stand there.
                    let other = !self.read && !placed.names(was) && unlike(&was.entry, &row.entry);
                    // The whole row is worth more than a part of it seen before.
                    let better = row.whole() && !was.whole()
                        // And a message with its time more than the same without.
                        || matches!(was.entry, Entry::Item(Item::Untimed { .. }))
                            && matches!(row.entry, Entry::Item(Item::Message { .. }))
                        // And one seen with the name over it more than its lower end alone,
                        // which a look before gave without: the same message, by its time
                        // and words.
                        || placed.names(was)
                        // And how high a row is now more than how high it was.
                        || !self.read && row.whole() && was.entry == row.entry
                        // And of two views of one end of a message the one that shows more:
                        // of the lower end no more may have been in view before than a strip
                        // without its words and its time.
                        || !self.read && same_end(&was.entry, &row.entry) && row.height > was.height;
                    if better && !other {
                        ids.push(id);
                        self.rows[known] = Placed { id, ..placed };
                    } else if other {
                        // What an app tells of a row is what it says: another row stands
                        // there, one that has gone since, or a look was put a little wrong.
                        // Whichever it is, this row is one more and is not left out for it.
                        ids.push(placed.id);
                        self.rows.push(placed);
                        gained += 1;
                    } else {
                        ids.push(id);
                    }
                }
            }
        }
        self.last_ids = ids;
        self.last = now;
        (moved, gained)
    }

    /// The rows in the order of the chat. Messages that were only seen in parts are put
    /// together here: the upper part of a row tells who sent it, the lower part when.
    #[cfg(test)]
    fn oldest_first(self) -> Vec<Entry> {
        self.oldest_first_placed().0
    }

    /// As [`Strip::oldest_first`], and where in the chat each of them is, from its upper to
    /// its lower edge. Last, before which of them parts of messages an app told could not be
    /// kept, their other end not seen, that no whole row explains: something is missing there.
    fn oldest_first_placed(mut self) -> (Vec<Entry>, Vec<(f64, f64)>, Vec<usize>) {
        self.rows.sort_by(|a, b| a.at.total_cmp(&b.at));
        // Where rows were seen as a whole: a part that lies in one of them is that row again.
        // A part that begins where a whole row ends is the row after it.
        // What an app tells of the two has to agree as well: the place alone would lose a
        // message where a look was put a little wrong.
        let read = self.read;
        let whole: Vec<(f64, f64, Entry)> = self
            .rows
            .iter()
            .filter(|row| row.whole())
            .map(|row| (row.at, row.at + row.height, row.entry.clone()))
            .collect();
        let near = |a: f64, b: f64, height: f64| (a - b).abs() < SHIFT.min(height * 0.95);
        let inside = |part: &Placed| {
            whole.iter().any(|(top, bottom, entry)| {
                if read {
                    return part.at > top - SAME_PLACE && part.at < bottom - SAME_PLACE;
                }
                let end = match part.entry {
                    Entry::Piece { upper: true, .. } => *top,
                    _ => bottom - 2.0 * SAME_PLACE,
                };
                near(part.at, end, bottom - top) && part_of(entry, &part.entry)
            })
        };
        // Each by how many entries stand before it.
        let mut loose: Vec<usize> = Vec::new();
        let mut entries = Vec::new();
        let mut rooms: Vec<(f64, f64)> = Vec::new();
        let mut upper: Option<(phone::Piece, f64)> = None;
        // Which of the entries were put together from parts.
        let mut pieced: Vec<usize> = Vec::new();
        let names: std::collections::HashSet<String> = self
            .rows
            .iter()
            .filter_map(|row| match &row.entry {
                Entry::Item(Item::Message { sender, .. }) => Some(sender),
                Entry::Piece { piece, .. } => Some(&piece.sender),
                _ => None,
            })
            .filter_map(|sender| match sender {
                Sender::Named(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        let several = names.len() > 1;
        for row in self.rows {
            match row.entry {
                Entry::Piece { .. } if inside(&row) => {}
                Entry::Piece { upper: true, piece } => {
                    loose.extend(upper.is_some().then_some(entries.len()));
                    upper = Some((piece, row.at));
                }
                Entry::Piece {
                    upper: false,
                    piece,
                } => {
                    // The part right above is the other end of the same message, unless the
                    // two show different words: then they are parts of two messages.
                    let had = upper.is_some();
                    let above =
                        upper
                            .take()
                            .filter(|(above, _)| match (&above.said, &piece.said) {
                                (Some(above), Some(below)) => above == below,
                                // A text and a photo are no two ends of one message.
                                (Some(_), None) => !media(&piece.text),
                                (None, Some(_)) => !media(&above.text),
                                (None, None) => true,
                            });
                    loose.extend((had && above.is_none()).then_some(entries.len()));
                    // Without its time a message cannot be kept; the lower part has it.
                    let Some(time) = piece.time else {
                        loose.push(entries.len());
                        continue;
                    };
                    // (A lower part is placed by its lower end: see `Strip::add`.)
                    let end = row.at + 2.0 * SAME_PLACE;
                    let begins = above.as_ref().map_or(end - row.height, |(_, at)| *at);
                    let (sender, text) = match above {
                        // A name stands at the upper end; the side is told by the time, which
                        // stands at the lower one.
                        Some((above, _)) => (
                            match (above.sender, piece.sender) {
                                (named @ Sender::Named(_), _) => named,
                                (side, Sender::Unknown) => side,
                                (_, side) => side,
                            },
                            above.said.or(piece.said).unwrap_or(above.text),
                        ),
                        // Whose name stood at the end that was not seen is not known where
                        // several write.
                        None => (
                            match piece.sender {
                                Sender::Unnamed if several => Sender::Unknown,
                                sender => sender,
                            },
                            piece.said.unwrap_or(piece.text),
                        ),
                    };
                    pieced.push(entries.len());
                    rooms.push((begins, end));
                    entries.push(Entry::Item(Item::Message { sender, text, time }));
                }
                entry => {
                    loose.extend(upper.take().is_some().then_some(entries.len()));
                    rooms.push((row.at, row.at + row.height));
                    entries.push(entry);
                }
            }
        }
        // (Where reading began in the middle of the chat, the row at the lower edge was cut
        // there, and is in the part that was read before.)
        loose.extend((upper.is_some() && !self.from_here).then_some(entries.len()));
        // A part put a little off its place may be of a row that was seen whole as well:
        // that message is there already, right next to it. It has to be that very message:
        // people say the same thing twice, and photos all read alike.
        let same = |whole: usize, part: usize| {
            let (
                Entry::Item(Item::Message { sender, text, time }),
                Entry::Item(Item::Message {
                    sender: part_sender,
                    text: part_text,
                    time: part_time,
                }),
            ) = (&entries[whole], &entries[part])
            else {
                return false;
            };
            let (top, bottom) = rooms[whole];
            text == part_text
                && (read
                    || time == part_time
                        && (matches!(part_sender, Sender::Unnamed | Sender::Unknown)
                            || part_sender == sender)
                        && near(rooms[part].1, bottom, bottom - top))
        };
        let twice: Vec<usize> = pieced
            .iter()
            .copied()
            .filter(|&at| {
                let from = at.saturating_sub(3);
                let to = (at + 4).min(entries.len());
                (from..to).any(|other| other != at && !pieced.contains(&other) && same(other, at))
            })
            .collect();
        let mut at = 0;
        entries.retain(|_| {
            at += 1;
            !twice.contains(&(at - 1))
        });
        let mut at = 0;
        rooms.retain(|_| {
            at += 1;
            !twice.contains(&(at - 1))
        });
        for place in &mut loose {
            *place -= twice.iter().filter(|at| *at < place).count();
        }
        if read {
            loose.clear();
        }
        (entries, rooms, loose)
    }
}

/// One line of a chat.
#[derive(Default, Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Line {
    pub date: NaiveDate,
    /// `HH:MM`, as LINE shows it. Absent for a line LINE shows no time with: a notice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// Empty for a message of the signed-in user, absent for a notice. Of a message (which
    /// has a time) that LINE does not tell the sender of it is absent too: see
    /// [`Line::sender_unknown`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    pub text: String,
    /// Of a hundred characters the app told of this message, how many the picture of the
    /// screen showed too, in the same order. Absent where the picture was not looked at, or
    /// the row never was in view as a whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<u8>,
    /// The kept pictures the message is seen in, where the screens were kept
    /// (`--keep-screens`): files in the folder [`Transcript::screens`] names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<String>,
    /// Whether LINE showed only the beginning of the text, and said so (read from pictures
    /// alone: what the app tells is always the whole text). Left out where it did not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// Whether this is a message of somebody LINE does not name in any way: then `sender` is
    /// absent, and it is no notice.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sender_unknown: bool,
    /// Messages may be missing between this line and the one before it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gap_before: bool,
    /// What the message is, where that is not a text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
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

impl Line {
    /// Whether this is a message LINE does not tell the sender of.
    pub fn of_nobody_known(&self) -> bool {
        self.sender.is_none() && self.time.is_some()
    }
}

/// One chat, read.
#[derive(Default, Debug, Serialize)]
pub struct Transcript {
    pub format: &'static str,
    /// Which LINE app it was read from, e.g. `line-mac`.
    pub source: String,
    /// How it was read: `tree` (what the app tells of its screen), `picture` (pictures of the
    /// screen alone), `files` (LINE's own files) or `app` (by the reader's Android app).
    pub method: &'static str,
    pub title: String,
    /// The name of the signed-in user, where the reader can tell it. Their own messages have
    /// an empty sender.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_name: Option<String>,
    /// False if reading stopped before the beginning of what the app holds.
    pub reached_start: bool,
    /// What ended the reading.
    pub ended: Ended,
    /// The oldest day that was read as a whole, where the beginning was not reached. (Messages
    /// of a day whose divider was not come to have no date and are left out. Only where that is
    /// the day of the newest message are they kept; there is no such day then.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_back_to: Option<NaiveDate>,
    /// How often the list jumped while it was read, or two looks at the same stretch did
    /// not show the same rows, so that messages may be missing there.
    pub gaps: usize,
    /// What kind of chat it is (a friend, a group, a community, an official account),
    /// where that was asked for and LINE told it.
    #[serde(rename = "chat_kind", skip_serializing_if = "Option::is_none")]
    pub kind: Option<crate::plain::ChatKind>,
    /// The folder of the kept screens, beside this file, where they were kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screens: Option<String>,
    pub lines: Vec<Line>,
}

pub const FORMAT: &str = "glb-line-transcript/2";

/// What ended a reading. Everything but the first leaves older messages unread.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// The beginning of the chat, as far as LINE on the phone holds it.
    Beginning,
    /// The beginning of what LINE holds on this computer. LINE gives a computer only a part of
    /// a chat: older messages, and whole days in between, may be on the phone alone, and
    /// nothing on the computer's screen tells of them.
    ThisComputer,
    /// The day that was asked for (`--since`).
    Since,
    /// The time allowed (`--chat-seconds`).
    Time,
    /// The user.
    Stopped,
    /// LINE's own memory is nearly used up: going on would end LINE.
    Memory,
    /// So many messages were read as LINE is trusted to hold (the Android app's limit).
    Lines,
    /// The chat left the screen: something else came to the front, or LINE ended.
    Left,
    /// The list would not go further back.
    Stuck,
    /// A day or a time stands there in words that are not understood.
    Words,
    /// Something broke; what was read until then is kept.
    Failed,
    /// Whoever read it did not say.
    #[default]
    Unknown,
}

impl Ended {
    /// The same said of the LINE it was read from: whether a chat is whole is known of no
    /// computer.
    fn of(self, source: &str) -> Self {
        match self {
            Ended::Beginning if matches!(source, "line-windows" | "line-mac") => {
                Ended::ThisComputer
            }
            other => other,
        }
    }

    /// Why nothing older was read; nothing where there is nothing older.
    pub fn why(self, chinese: bool) -> Option<&'static str> {
        let (zh, en) = match self {
            Ended::Beginning => return None,
            Ended::ThisComputer => (
                "這台電腦的 LINE 只有到這裡；手機上可能還有更早的，中間也可能有幾天只在手機上",
                "LINE on this computer has nothing older; the phone may have older messages, \
                 and whole days in between that are not here",
            ),
            Ended::Since => ("只要求讀到這一天", "that day was asked for"),
            Ended::Time => ("設定的時間到了", "the time allowed was over"),
            Ended::Stopped => ("使用者停止", "stopped by the user"),
            Ended::Memory => (
                "LINE 的記憶體快用完了，再讀下去 LINE 會當掉",
                "LINE's memory was nearly used up and going on would have ended LINE",
            ),
            Ended::Lines => (
                "已讀到一次能安全讀取的行數",
                "as many lines were read as are safe at one time",
            ),
            Ended::Left => (
                "聊天室離開了畫面，或 LINE 關閉了",
                "the chat left the screen, or LINE ended",
            ),
            Ended::Stuck => ("聊天室捲不上去了", "the list would not go further back"),
            Ended::Words => (
                "看不懂那裡的日期或時間寫法",
                "a day or a time there is written in a way that is not understood",
            ),
            Ended::Failed => ("中途出錯", "something went wrong on the way"),
            Ended::Unknown => ("原因不明", "why was not said"),
        };
        Some(if chinese { zh } else { en })
    }
}

/// How much of the memory LINE may use is used, in KB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub used: u64,
    pub limit: u64,
}

impl Memory {
    /// LINE keeps what it has loaded, and at its limit it ends. The part it may fill.
    const MOST: f64 = 0.7;

    fn scarce(self) -> bool {
        self.used as f64 > self.limit as f64 * Self::MOST
    }
}

/// What a device tells of LINE beside its screen.
pub trait Beside {
    /// LINE's memory; `None` where that cannot be told.
    fn memory(&mut self) -> Option<Memory>;
    /// Whether a chat of LINE is in front; `None` where the device does not answer. Asked only
    /// where a look does not fit the last one.
    fn chat_in_front(&mut self) -> Option<bool>;
}

/// How often LINE's memory is asked for: it grows by some tens of MB a minute.
const MEMORY_EVERY: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 45 });

/// Whether reading goes on though the time allowed for it is over: where no day was seen
/// yet, for as long again at most.
fn reads_on(dated: bool, read_for: Duration, limit: Option<Duration>) -> bool {
    !dated && limit.is_some_and(|limit| read_for <= limit * 2)
}

/// Whether an entry is a day divider, which is no line of its own.
fn is_day(entry: &Entry) -> bool {
    matches!(
        entry,
        Entry::Item(Item::Date(_) | Item::DayWithoutYear { .. })
    )
}

/// How many messages stand before the first day divider: they have no date.
fn undated(entries: &[Entry]) -> usize {
    entries
        .iter()
        .take_while(|entry| !is_day(entry))
        .filter(|entry| {
            matches!(
                entry,
                Entry::Item(Item::Message { .. } | Item::Untimed { .. })
            )
        })
        .count()
}

/// Where the divider of a day was probably not made out: the times of a day run back there and
/// do not come back within the next messages. (Where they do, a message or two arrived late:
/// LINE puts those where they arrived, with the time they were sent at.)
fn missed_days(entries: &[Entry]) -> Vec<usize> {
    const LATE: usize = 3;
    let mut missed = Vec::new();
    let mut begins = 0;
    for day in entries.split_inclusive(|entry| {
        matches!(
            entry,
            Entry::Item(Item::Date(_) | Item::DayWithoutYear { .. })
        )
    }) {
        let times: Vec<_> = day
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| match entry {
                Entry::Item(Item::Message { time, .. }) => Some((begins + at, *time)),
                _ => None,
            })
            .collect();
        for (n, two) in times.windows(2).enumerate() {
            let (before, (at, time)) = (two[0].1, two[1]);
            let mut next = times[n + 2..].iter().take(LATE);
            if time < before && !next.any(|(_, later)| *later >= before) {
                missed.push(at);
            }
        }
        begins += day.len();
    }
    missed
}

/// A place on the screen as a place among the rows, the first of them from 0 to 1: how the
/// rows of a list that tells all of them are counted.
fn by_rows(rows: &[(f64, f64)], at: f64) -> f64 {
    let past = rows.partition_point(|(_, bottom)| *bottom <= at);
    let within = rows.get(past).map_or(0.0, |(top, bottom)| {
        ((at - top) / (bottom - top).max(1.0)).clamp(0.0, 1.0)
    });
    past as f64 + within
}

/// Turn the gathered rows into lines. Rows before the first day divider have no date and are
/// left out; with `since`, so are earlier days. `title` names the sender where a chat between
/// two people does not.
#[cfg(test)]
fn to_lines(
    entries: Vec<Entry>,
    since: Option<NaiveDate>,
    today: NaiveDate,
    title: &str,
) -> Vec<Line> {
    to_lines_from(entries, since, today, title).0
}

/// As [`to_lines`], and which of the entries each line is.
fn to_lines_from(
    entries: Vec<Entry>,
    since: Option<NaiveDate>,
    today: NaiveDate,
    title: &str,
) -> (Vec<Line>, Vec<usize>) {
    let mut senders: Vec<String> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    let mut origins: Vec<usize> = Vec::new();
    for (origin, entry) in entries.into_iter().enumerate() {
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
        origins.push(origin);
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
    let mut lines: Vec<Line> = Vec::new();
    let mut day: Option<NaiveDate> = None;
    let mut last_time = "00:00".to_string();
    // Whether a message of this day gave `last_time`, and which lines still wait for the
    // time of the message after them.
    let mut timed = false;
    let mut waiting: Vec<usize> = Vec::new();
    // Who wrote the message before, if it was not the user.
    let mut before: Option<String> = None;
    // A chat is named after the other person only where there is one other person: where
    // somebody of another name wrote, it says nothing of who sent a message.
    let several = senders.iter().any(|name| name != title);
    let who = |sender: Sender, before: Option<&String>| match sender {
        Sender::Me => Some(String::new()),
        Sender::Named(name) => Some(name),
        Sender::Unnamed => before
            .cloned()
            .or_else(|| (!several).then(|| title.to_string())),
        Sender::Unknown => None,
    };
    // Which entry each line is: an item makes one line or none.
    let mut from: Vec<usize> = Vec::new();
    for (item, origin) in items.into_iter().zip(origins) {
        from.truncate(lines.len());
        from.push(origin);
        match item {
            Item::Date(date) => {
                // What waited in vain was the last of its day: it keeps the time before it.
                // Where its day has no time at all, it is a part of something that was not
                // read whole, and is said to be that rather than given a time nobody read.
                if !timed {
                    for at in waiting.drain(..) {
                        lines[at].sender = None;
                        lines[at].time = None;
                        lines[at].text = crate::sight::UNREAD.to_string();
                    }
                }
                waiting.clear();
                day = Some(date);
                last_time = "00:00".to_string();
                timed = false;
            }
            Item::DayWithoutYear { .. } => {}
            Item::Message { sender, text, time } => {
                let sender = who(sender, before.as_ref());
                before = sender.clone().filter(|name| !name.is_empty());
                let Some(date) = day else { continue };
                last_time = time.format("%H:%M").to_string();
                timed = true;
                // LINE shows no time beside a message where the next one of the same minute
                // has it: a message read without a time is of the time that follows.
                for at in waiting.drain(..) {
                    lines[at].time = Some(last_time.clone());
                }
                lines.push(Line {
                    date,
                    time: Some(last_time.clone()),
                    sender,
                    text,
                    ..Line::default()
                });
            }
            Item::Untimed { sender, text } => {
                let sender = who(sender, before.as_ref());
                before = sender.clone().filter(|name| !name.is_empty());
                let Some(date) = day else { continue };
                waiting.push(lines.len());
                lines.push(Line {
                    date,
                    time: Some(last_time.clone()),
                    sender,
                    text,
                    ..Line::default()
                });
            }
            Item::Notice(text) => {
                let Some(date) = day else { continue };
                if text.is_empty() {
                    continue;
                }
                lines.push(Line {
                    date,
                    time: None,
                    sender: None,
                    text,
                    ..Line::default()
                });
            }
        }
    }
    if !timed {
        for at in waiting.drain(..) {
            lines[at].sender = None;
            lines[at].time = None;
            lines[at].text = crate::sight::UNREAD.to_string();
        }
    }
    from.truncate(lines.len());
    for line in &mut lines {
        line.sender_unknown = line.of_nobody_known();
    }
    if let Some(since) = since {
        let mut dates = lines.iter().map(|line| line.date);
        from.retain(|_| dates.next().is_some_and(|date| date >= since));
        lines.retain(|line| line.date >= since);
    }
    (lines, from)
}

/// What to read of the chat.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Leave out days before this one, and stop going back once they are reached.
    pub since: Option<NaiveDate>,
    /// Stop after this long, keeping what was read.
    pub limit: Option<Duration>,
    /// Begin where the list stands, not at the newest message: a part of a long chat whose
    /// newer part was read before.
    pub from_here: bool,
    /// The day of the newest message, where something else tells it (the list of chats): a day
    /// with very many messages may not be read back to its divider in the time allowed.
    pub newest_day: Option<NaiveDate>,
}

/// How far a run is, told while it goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Rows of the chat gathered so far (messages, days, notices).
    pub rows: usize,
    /// The oldest day reached.
    pub oldest: Option<NaiveDate>,
    /// Rows the picture of the screen was laid against.
    pub checked: usize,
}

const SETTLE: Duration = Duration::from_millis(if cfg!(test) { 3 } else { 450 });

/// Reads the chat LINE shows, from its newest message back to its beginning.
pub struct Reader<'a> {
    screen: &'a mut dyn Screen,
    source: String,
    options: Options,
    /// Lets the run be ended from outside and tells how far it is.
    control: Arc<Control>,
    today: NaiveDate,
    /// The picture of the screen laid against what the app tells, where that is wanted.
    check: Option<crate::check::Check>,
    progress: Box<dyn FnMut(Progress) + 'a>,
    told: Progress,
    window: Box<dyn FnMut(Frame, Frame) + 'a>,
    /// Keeps the screens beside the transcript, where that is wanted.
    keeper: Option<Keeper>,
    beside: Option<Box<dyn Beside>>,
    memory_asked: Option<Instant>,
    /// What broke a reading off that is kept all the same.
    trouble: Option<anyhow::Error>,
    /// The kept screens and the places of the lines in the chat, once it is read.
    placed: Option<(Shots, Vec<(f64, f64)>)>,
    /// Whether this chat is one of several of a run.
    among_others: bool,
}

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
            options,
            control,
            today: chrono::Local::now().date_naive(),
            check: None,
            progress: Box::new(|_| {}),
            told: Progress::default(),
            window: Box::new(|_, _| {}),
            keeper: None,
            beside: None,
            memory_asked: None,
            trouble: None,
            placed: None,
            among_others: false,
        }
    }

    /// Ask the device about LINE itself while reading, and end in time.
    pub fn beside(mut self, beside: Box<dyn Beside>) -> Self {
        self.beside = Some(beside);
        self
    }

    /// What broke the reading off, where what was read is kept all the same.
    pub fn trouble(&mut self) -> Option<anyhow::Error> {
        self.trouble.take()
    }

    /// Whether LINE's memory is nearly used up, asked now and then. A figure over the mark is
    /// asked for once more: it may hold what LINE is just about to let go.
    fn memory_scarce(&mut self) -> bool {
        let Some(beside) = &mut self.beside else {
            return false;
        };
        if self
            .memory_asked
            .is_some_and(|asked| asked.elapsed() < MEMORY_EVERY)
        {
            return false;
        }
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let mut scarce = || {
            let memory = beside.memory();
            if trace {
                eprintln!("LINE's memory: {memory:?}");
            }
            memory.is_some_and(Memory::scarce)
        };
        let ended = scarce() && {
            sleep(SETTLE * 4);
            scarce()
        };
        self.memory_asked = Some(Instant::now());
        ended
    }

    /// Whether the chat is certainly not on screen any more.
    fn left(&mut self) -> bool {
        self.beside
            .as_mut()
            .is_some_and(|beside| beside.chat_in_front() == Some(false))
    }

    /// Lay the picture of the screen against what the app tells of each row.
    pub fn check_with(mut self, recognizer: Box<dyn crate::ocr::Recognizer>) -> Self {
        self.check = Some(crate::check::Check::new(recognizer));
        self
    }

    /// Be told how far the run is, each time that changes.
    pub fn on_progress(mut self, progress: impl FnMut(Progress) + 'a) -> Self {
        self.progress = Box::new(progress);
        self
    }

    /// Be told where LINE's window and its list of messages are, once they are found.
    pub fn on_window(mut self, window: impl FnMut(Frame, Frame) + 'a) -> Self {
        self.window = Box::new(window);
        self
    }

    /// Keep the screens the chat is read from.
    pub fn keep_screens(mut self, keeper: Keeper) -> Self {
        self.keeper = Some(keeper);
        self
    }

    /// What kept the screens, to be finished once the transcript is written.
    pub fn keeper(&mut self) -> Option<Keeper> {
        self.keeper.take()
    }

    /// Keep the screen the latest look saw, if it shows rows no kept one shows. `rows` are
    /// the rows of that look, on the screen, from their upper to their lower edges, and
    /// `place` tells where in the chat a place on the screen is.
    fn keep_look(
        &mut self,
        list: Frame,
        rows: &[(f64, f64)],
        shots: &mut Shots,
        stretch: usize,
        leaving: Option<f64>,
        place: impl Fn(f64) -> f64,
    ) {
        let Some(keeper) = &mut self.keeper else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        // What lies under something as wide as a message is not shown (a bar pinned over
        // the list); a small button beside the messages hides nothing.
        let covers: Vec<Frame> = self
            .screen
            .covered()
            .iter()
            .filter(|cover| cover.width * 2.0 > list.width)
            .copied()
            .collect();
        let whole = |from: f64, to: f64| -> Vec<(f64, f64)> {
            rows.iter()
                .filter(|(top, bottom)| {
                    bottom - top >= 1.0
                        && *top >= from - 1.0
                        && *bottom <= to + 1.0
                        && !covers
                            .iter()
                            .any(|cover| *top + 1.0 < cover.bottom() && cover.y + 1.0 < *bottom)
                })
                .map(|(top, bottom)| (place(*top), place(*bottom)))
                .collect()
        };
        let wanted = |shots: &Shots, from: f64, to: f64| {
            shots.wants(place(from), place(to), &whole(from, to))
        };
        // A picture is only taken if there is something new to see; where the look was read
        // from one, it is there already.
        // A picture of its own takes about as long as reading does: where the next look will
        // still show what is new in this one, it is left to that look.
        let from = leaving.map_or(list.y, |from| from.max(list.y));
        let going: Vec<(f64, f64)> = whole(list.y, list.bottom())
            .into_iter()
            .filter(|(_, bottom)| *bottom > place(from))
            .collect();
        if !self.screen.reads_pictures() && !shots.wants(place(from), place(list.bottom()), &going)
        {
            return;
        }
        let began = Instant::now();
        let shown = match self.screen.shown(list) {
            Ok(Some(shown)) => shown,
            Ok(None) => return,
            Err(error) => {
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!("keep: {error:#}");
                }
                return;
            }
        };
        let (from, to) = (shown.from, shown.to);
        if self.screen.reads_pictures() && !wanted(shots, from, to) {
            return;
        }
        let taken = began.elapsed();
        let id = keeper.keep(shown);
        shots.add(id, place(from), place(to), stretch, whole(from, to));
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!(
                "keep: picture {id}, {} ms to have it, {} ms to hand it on",
                taken.as_millis(),
                (began.elapsed() - taken).as_millis()
            );
        }
    }

    /// How far the picture of the screen agreed with the app, over the run.
    pub fn agreement(&self) -> Option<crate::ocr::Agreement> {
        self.check
            .as_ref()
            .map(|check| check.agreement())
            .or_else(|| self.screen.agreement())
    }

    /// Where the messages of the chat on screen are, and its title.
    fn open_chat(&mut self) -> Result<(String, Frame)> {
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
        let window = Window::of(&root);
        let list = window
            .message_list
            .map(|list| list.frame)
            .context("LINE shows no chat. Open the chat to back up in LINE, then run this again")?;
        (self.window)(root.frame, list);
        Ok((window.title.unwrap_or_default(), list))
    }

    /// The rows in view, each laid against the picture where that is wanted.
    fn rows(&mut self, list: Frame) -> Result<Vec<Node>> {
        let rows = self.screen.rows_in_view(list)?;
        if let Some(check) = &mut self.check
            && let Err(error) = check.look(self.screen, &rows, list)
            && std::env::var_os("GLB_READER_TRACE").is_some()
        {
            eprintln!("check: {error:#}");
        }
        Ok(rows)
    }

    fn tell(&mut self, rows: usize, oldest: Option<NaiveDate>) {
        let now = Progress {
            rows,
            oldest: oldest.or(self.told.oldest),
            checked: match &self.check {
                Some(check) => check.rows(),
                None => self.screen.agreement().map_or(0, |a| a.texts),
            },
        };
        if now != self.told {
            if !self.among_others {
                self.control.set_progress(rows, 0);
            }
            self.told = now;
            (self.progress)(now);
        }
    }

    fn method(&self) -> &'static str {
        if self.screen.reads_pictures() {
            "picture"
        } else {
            "tree"
        }
    }

    /// Read the chat LINE shows, in a run of its own.
    pub fn read_open_chat(&mut self) -> Result<Transcript> {
        self.screen.attach(Arc::clone(&self.control));
        self.screen.begin()?;
        let outcome = self.read_shown();
        self.screen.end();
        outcome
    }

    /// Read the chat LINE shows, in a run that has begun: one chat among others, whose number
    /// of rows is nothing the run as a whole is measured by.
    pub(crate) fn read_among_others(&mut self) -> Result<Transcript> {
        self.among_others = true;
        self.read_shown()
    }

    /// The same for a screen of its own beside the one the run goes by.
    pub(crate) fn read_open_chat_among_others(&mut self) -> Result<Transcript> {
        self.among_others = true;
        self.read_open_chat()
    }

    fn read_shown(&mut self) -> Result<Transcript> {
        self.today = self.screen.today();
        let outcome = self.read_chat();
        let mut marks = Vec::new();
        if let Ok(transcript) = &outcome {
            marks.extend(transcript.lines.iter().map(|l| self.screen.seen(&l.text)));
        }
        let mut transcript = outcome?;
        if let Some(check) = &self.check {
            check.mark(&mut transcript.lines);
        }
        for line in &mut transcript.lines {
            let sender = line.sender.as_deref();
            let sender = sender.or(line.sender_unknown.then_some(""));
            line.kind = kind_of(sender, &line.text);
            line.cut = line.time.is_some()
                && (self.screen.cut_short(&line.text) || ends_at_the_limit(&line.text));
        }
        for (line, mark) in transcript.lines.iter_mut().zip(marks) {
            if line.seen.is_none() {
                line.seen = mark;
            }
        }
        if let (Some(keeper), Some((shots, rows))) = (&mut self.keeper, self.placed.take()) {
            keeper.name_in(&mut transcript, shots, &rows, self.options.since.is_some());
        }
        for line in &mut transcript.lines {
            if line.text.contains('\u{fffc}') {
                line.text = line.text.replace('\u{fffc}', SMALL_PICTURE);
            }
        }
        Ok(transcript)
    }

    fn read_chat(&mut self) -> Result<Transcript> {
        let (title, list) = self.open_chat()?;
        self.screen.reading_chat(&title);
        if let Some(keeper) = &mut self.keeper {
            keeper.open();
        }
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();

        let view = View {
            list,
            today: self.today,
            pictures: self.screen.reads_pictures(),
        };
        let both = Edges {
            top: true,
            bottom: true,
        };
        let inner = Edges {
            top: false,
            bottom: false,
        };

        // To the newest message first: the chat may stand further up. LINE for Android
        // shows a button that goes there at once.
        let from_here = self.options.from_here;
        if !from_here
            && let Ok(root) = self.screen.read()
            && let Some(button) = root
                .walk()
                .into_iter()
                .find(|node| node.id() == "chat_ui_scroll_to_bottom_button")
        {
            self.screen.press(button.handle)?;
            self.settle();
        }
        let mut before = Vec::new();
        for _ in 0..if from_here { 0 } else { 200 } {
            let now = seen(&self.screen.rows_in_view(list)?, view, both);
            if now == before || self.control.stopping() {
                break;
            }
            before = now;
            self.screen.scroll(list, -list.height * 3.0)?;
            self.settle();
        }

        // The time allowed is for reading: getting to the newest message is not counted.
        let started = Instant::now();
        let limit = self.options.limit;
        let control = Arc::clone(&self.control);
        let ending =
            move || control.stopping() || limit.is_some_and(|limit| started.elapsed() > limit);
        let mut went_on = false;

        // A list that tells all its rows, in view or not, is not gone through screen by
        // screen. It is only moved towards its beginning so that LINE fetches what is older,
        // and what it tells then is laid over what it told before, by the order of the rows.
        if self.screen.tells_all_rows() {
            let mut all: Vec<Seen> = Vec::new();
            let mut gaps = 0;
            let mut still = 0;
            let mut away = 0;
            let ended;
            let mut shots = Shots::default();
            // Reading alone goes four screens at a time, over messages that never come into
            // view. To keep the screens, every one is gone to: in steps that are set by how
            // much two pictures in a row share, since how far a turn of the wheel moves the
            // list is LINE's matter.
            let keeps = self.keeper.is_some();
            let mut step = list.height * if keeps { 0.4 } else { 4.0 };
            let mut last_top: Option<f64> = None;
            loop {
                let rows = match self.rows(list) {
                    Ok(rows) => rows,
                    Err(error) if !all.is_empty() => {
                        self.trouble = Some(error);
                        ended = Ended::Failed;
                        break;
                    }
                    Err(error) => return Err(error),
                };
                let now = seen(&rows, view, both);
                let on_screen: Vec<(f64, f64)> = if keeps {
                    now.iter()
                        .map(|row| (row.top, row.top + row.height))
                        .collect()
                } else {
                    Vec::new()
                };
                let before = all.len();
                let oldest_day = now.iter().find_map(|row| row.day(self.today));
                // Whether the list stands at its beginning: LINE fetches older messages only
                // once it does, and high rows (photos) take many turns of the wheel.
                let first_top = now.first().map(|row| row.top);
                let at_top = first_top.is_none_or(|top| top >= list.y - 2.0);
                let joined;
                let firsts;
                (all, joined, firsts) = laid_over(all, now);
                if keeps {
                    shots.laid(None, 0, firsts.0 as f64);
                    let place = |at: f64| firsts.1 as f64 + by_rows(&on_screen, at);
                    self.keep_look(list, &on_screen, &mut shots, 0, None, place);
                    let (top, bottom) = (place(list.y), place(list.bottom()));
                    if let Some(last) = last_top.map(|last| last + firsts.0 as f64)
                        && last > top
                    {
                        let shared = (bottom - last) / (bottom - top).max(0.01);
                        if shared < 0.1 {
                            step = (step / 2.0).max(100.0);
                        } else if shared > 0.4 {
                            step = (step * 1.25).min(list.height * 0.9);
                        }
                    }
                    last_top = Some(top);
                }
                if !joined {
                    gaps += 1;
                }
                self.tell(all.len(), oldest_day);
                if let (Some(since), Some(day)) = (self.options.since, oldest_day)
                    && day < since
                {
                    ended = Ended::Since;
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
                    // Only a list that could be read says that there is nothing older.
                    if !self.screen.in_place() {
                        still = 0;
                        continue;
                    }
                    ended = Ended::Beginning;
                    break;
                }
                // A list that will not go to its beginning: what is there is kept.
                if away >= if keeps { 1200 } else { 60 } {
                    ended = Ended::Stuck;
                    break;
                }
                if ending() {
                    ended = self.asked_to_end();
                    break;
                }
                match self.screen.scroll(list, step) {
                    Ok(true) => {}
                    Ok(false) => {
                        ended = Ended::Stuck;
                        break;
                    }
                    Err(error) => {
                        self.trouble = Some(error);
                        ended = Ended::Failed;
                        break;
                    }
                }
                sleep(if still > 0 { SETTLE * 2 } else { SETTLE });
            }
            let mut entries: Vec<Entry> = all.into_iter().map(|row| row.entry).collect();
            let within = self.within_one_day(&entries, ended, gaps);
            if let Some(day) = within {
                entries.insert(0, Entry::Item(Item::Date(day)));
            }
            let (lines, from) = to_lines_from(entries, self.options.since, self.today, &title);
            // (The day that was put before them is no row of the list.)
            let put = usize::from(within.is_some());
            let rooms = from
                .iter()
                .map(|at| at.saturating_sub(put) as f64)
                .map(|at| (at, at + 1.0));
            self.placed = Some((shots, rooms.collect()));
            return Ok(Transcript {
                format: FORMAT,
                source: self.source.clone(),
                method: self.method(),
                title,
                own_name: None,
                reached_start: ended == Ended::Beginning,
                ended,
                read_back_to: back_to(ended, &lines).filter(|_| within.is_none()),
                gaps,
                kind: None,
                screens: None,
                lines,
            });
        }

        // Then back in time, a part of a screen at a time, until the app has nothing older.
        let full_step = (list.height * 0.5).round();
        let mut step = full_step;
        let mut strip = Strip {
            from_here,
            ..Strip::default()
        };
        let mut asked = 0.0;
        // How far the device says the list has moved since the last look that was taken in.
        let mut told = Some(0.0);
        let ended;
        let mut still = 0;
        let mut still_since = Instant::now();
        // How often in a row a look could not be joined to the one before.
        let mut lost = 0;
        // How often in a row the list did not move when it was moved back after such a look.
        let mut stood = 0;
        // How many looks in a row showed no row at all: something lies over the chat.
        let mut blank = 0;
        // How many looks could not be joined since the last one that brought new rows.
        let mut astray = 0;
        // The list stands at its end now, so the row at its lower edge is whole. (Not where
        // reading begins in the middle of the chat.)
        let mut edges = Edges {
            top: false,
            bottom: !from_here,
        };
        loop {
            let rows = match self.rows(list) {
                Ok(rows) => rows,
                Err(error) if !strip.rows.is_empty() => {
                    ended = if self.left() {
                        Ended::Left
                    } else {
                        Ended::Failed
                    };
                    self.trouble = Some(error);
                    break;
                }
                Err(error) => return Err(error),
            };
            let words = rows
                .iter()
                .filter(|_| !self.screen.reads_pictures())
                .find_map(|row| phone::strange_words(row, self.today));
            if let Some(words) = words {
                // Reading on would put messages under a wrong day or leave them out. What
                // was read before is good, and is kept: older messages may be told in
                // another form than newer ones (with the year).
                if !strip.rows.iter().any(|row| is_day(&row.entry)) {
                    anyhow::bail!(
                        "LINE shows a day or a time as \"{words}\", which is not understood, so \
                         no message could be put under its day. Set LINE to Chinese, Japanese, \
                         English or Thai while it is read (on the phone: Settings, Apps, LINE, \
                         Language) and read the chat again"
                    );
                }
                eprintln!(
                    "LINE shows a day or a time as \"{words}\", which is not understood: \
                     reading ends there, and what is older is missing"
                );
                ended = Ended::Words;
                break;
            }
            let now = seen(&rows, view, edges);
            edges = inner;
            let went = self.screen.scrolled();
            told = told.zip(went).map(|(before, now)| before + now);
            // A screen that knows where the list stands against earlier looks says how far
            // it is from the last one taken in, whatever lay between: after a look that
            // could not be followed the list is moved back, to rows that are known.
            if let Some(by) = self
                .screen
                .place()
                .and_then(|place| strip.found(place, told))
            {
                if trace && told != Some(by) {
                    eprintln!("the screen knows the place: {by:.0} from the last look taken in");
                }
                told = Some(by);
            }
            // Moved back and not gone anywhere, twice, with nothing on the screen that says
            // newer messages lie below: the list stands at its newest end.
            stood = if lost > 0 && went == Some(0.0) && !self.screen.newer_below() {
                stood + 1
            } else {
                0
            };
            strip.newest = stood >= 2;
            // What the device tells is more exact than what the wheel was asked to do.
            let expected = told.unwrap_or(asked);
            strip.sure = told.is_some() && strip.begun;
            strip.read = self.screen.reads_pictures();
            strip.exact = strip.sure && strip.read;
            // The list went further than this look can be joined to the last one (LINE put
            // older messages in, or pictures took their room): go back towards the last look
            // until one joins, then on in smaller steps, rather than lose what lies between.
            let apart = strip.joins(&now, expected).is_none();
            // Nothing in common with the last look at all: before anything on the screen is
            // moved, it has to be the chat that is there.
            blank = if now.is_empty() { blank + 1 } else { 0 };
            if (apart || blank > 0) && !strip.rows.is_empty() && (blank >= 8 || self.left()) {
                ended = Ended::Left;
                break;
            }
            if apart && lost < 6 && !strip.newest {
                lost += 1;
                astray += 1;
                step = (step / 2.0).round().max((list.height * 0.15).round());
                if trace {
                    eprintln!("no row in common: back");
                }
                if let Err(error) = self.screen.scroll(list, -(list.height * 0.3).round()) {
                    self.trouble = Some(error);
                    ended = Ended::Failed;
                    break;
                }
                self.settle();
                asked = 0.0;
                continue;
            }
            lost = 0;
            let oldest_day_in_view = now.iter().find_map(|row| row.day(self.today));
            if std::env::var("GLB_READER_TRACE").is_ok_and(|v| v == "rows") {
                // Which row stood where, by a number worked out from what it says: enough
                // to play a look again, without a word of it.
                use std::hash::{Hash, Hasher};
                eprintln!("look expected {expected}");
                for row in &now {
                    let mut hash = std::collections::hash_map::DefaultHasher::new();
                    row.text.hash(&mut hash);
                    let kind = match &row.entry {
                        Entry::Piece { upper: true, .. } => "upper",
                        Entry::Piece { .. } => "lower",
                        entry if is_day(entry) => "day",
                        Entry::Item(Item::Notice(_)) => "notice",
                        _ => "message",
                    };
                    let number = hash.finish() % 100_000;
                    eprintln!("row {kind} {} {} {number}", row.top, row.height);
                }
            }
            let (moved, gained) = strip.add(now, expected);
            self.screen.went(moved);
            if let Some(place) = self.screen.place() {
                strip.stands(place);
            }
            // The list does not always go as far as it is asked to, but at times further.
            let next = (step * 1.5).min(full_step) * 1.25;
            let leaving = (gained > 0).then_some(list.bottom() - next);
            self.keep_strip(list, &mut strip, leaving);
            told = Some(0.0);
            if trace {
                eprintln!(
                    "moved {moved:?} of {expected} gained {gained} rows {}",
                    strip.rows.len()
                );
            }
            if gained > 0 {
                astray = 0;
            }
            self.tell(strip.rows.len(), oldest_day_in_view);
            if let (Some(since), Some(day)) = (self.options.since, oldest_day_in_view)
                && day < since
            {
                self.keep_strip(list, &mut strip, None);
                ended = Ended::Since;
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
                // Only a list that could be read says that there is nothing older.
                if !self.screen.in_place() {
                    still = 0;
                    asked = 0.0;
                    continue;
                }
                // Read from pictures, a list that seems to stand still after looks that could
                // not be joined was more likely misread than read to its beginning: that is
                // said, rather than a part of the chat given out as all of it.
                if self.screen.reads_pictures() && astray > 0 {
                    anyhow::bail!(
                        "The chat could not be followed while it moved: what the pictures \
                         showed did not fit together ({} rows were read). Its looks are not \
                         understood well enough by `--method picture` yet. Read it with \
                         `--method screen`",
                        strip.rows.len()
                    );
                }
                ended = Ended::Beginning;
                // The list stands at its beginning, so the row at its upper edge is whole.
                let top = Edges {
                    top: true,
                    bottom: false,
                };
                if let Ok(rows) = self.rows(list) {
                    strip.add(seen(&rows, view, top), 0.0);
                    self.keep_strip(list, &mut strip, None);
                }
                break;
            }
            if ending() {
                // A message is written under its day. Where the time allowed for reading
                // pictures ran out before any divider between days was seen, nothing read
                // so far could be written: reading goes on to the first divider, for as
                // long again at most.
                let dated = strip.rows.iter().any(|row| {
                    matches!(
                        row.entry,
                        Entry::Item(Item::Date(_) | Item::DayWithoutYear { .. })
                    )
                });
                let longer = !self.control.stopping()
                    && self.screen.reads_pictures()
                    && reads_on(dated, started.elapsed(), limit);
                if !longer {
                    self.keep_strip(list, &mut strip, None);
                    ended = self.asked_to_end();
                    break;
                }
                if trace && !went_on {
                    eprintln!("the time allowed is over with no day seen: reading on to the first");
                }
                went_on = true;
            }
            if self.memory_scarce() {
                self.keep_strip(list, &mut strip, None);
                ended = Ended::Memory;
                break;
            }
            if moved.is_some() {
                step = (step * 1.5).round().min(full_step);
            }
            asked = step;
            if let Err(error) = self.screen.scroll(list, step) {
                self.trouble = Some(error);
                ended = Ended::Failed;
                break;
            }
            if still > 0 {
                // LINE may be fetching older messages: that takes its time on any screen.
                sleep(SETTLE * 2);
            } else {
                self.settle();
            }
        }

        let mut gaps = strip.gaps + self.screen.lost() + usize::from(ended == Ended::Words);
        let read = strip.rows.len();
        let shots = std::mem::take(&mut strip.shots);
        let (mut entries, mut rooms, loose) = strip.oldest_first_placed();
        // A message of which only a part could be read is a place where the chat is not whole.
        gaps += loose.len();
        if trace && !loose.is_empty() {
            // Told by how many messages and notices are newer.
            let newer = |place: &usize| {
                entries[*place..]
                    .iter()
                    .filter(|entry| !is_day(entry))
                    .count()
            };
            let newer: Vec<usize> = loose.iter().map(newer).collect();
            eprintln!(
                "{} parts of messages could not be kept, with so many newer: {newer:?}",
                loose.len()
            );
        }
        // A chat begins with the divider of its first day. Where it was read to its
        // beginning and messages stand over the first divider that was seen (it may lie
        // under an announcement pinned over the list, in pictures), they have no day and
        // cannot be written: that is a place where the chat is not whole.
        let undated = undated(&entries);
        if ended == Ended::Beginning && undated > 0 {
            gaps += 1;
            if trace {
                eprintln!("{undated} messages stand over the first day and are left out");
            }
        }
        // A divider that was not made out in the pictures puts what stands under it under the
        // day before. Where the times tell that, it is said: in the place itself, and as one
        // where the chat is not whole.
        if self.screen.reads_pictures() {
            for at in missed_days(&entries).into_iter().rev() {
                gaps += 1;
                if trace {
                    eprintln!("the times run back at row {at}: a day was probably not made out");
                }
                let unread = Item::Notice(crate::sight::UNREAD.to_string());
                entries.insert(at, Entry::Item(unread));
                rooms.insert(at, rooms[at]);
            }
        }
        // Between the parts of a message that was cut off no day can stand unseen: only where
        // looks could not be joined may there be one.
        let within = self.within_one_day(&entries, ended, gaps - loose.len());
        if let Some(day) = within {
            entries.insert(0, Entry::Item(Item::Date(day)));
            rooms.insert(0, (rooms[0].0, rooms[0].0));
        }
        let (lines, from) = to_lines_from(entries, self.options.since, self.today, &title);
        self.placed = Some((shots, from.iter().map(|at| rooms[*at]).collect()));
        // A message is written under its day, and the day is told by the divider over it.
        // Pictures in which no divider was made out leave every message without one: that
        // is said as what it is.
        if lines.is_empty() && read > 0 && self.screen.reads_pictures() {
            anyhow::bail!(
                "{read} rows were read from the pictures of this chat, but no day among them \
                 (the dividers between the days were not made out, or reading stopped before \
                 the first one), so nothing can be written. Give it more time (`--chat-seconds`), or read \
                 it with `--method screen`"
            );
        }
        Ok(Transcript {
            format: FORMAT,
            source: self.source.clone(),
            method: self.method(),
            title,
            own_name: None,
            reached_start: ended == Ended::Beginning,
            ended,
            read_back_to: back_to(ended, &lines).filter(|_| within.is_none()),
            gaps,
            kind: None,
            screens: None,
            lines,
        })
    }

    /// Which of the two it was that asked for the end.
    /// The day all of `entries` are of, where reading ended before it came to any divider:
    /// that of the newest message, as long as nothing was lost on the way and the times do not
    /// run back. The day is not whole then.
    fn within_one_day(&self, entries: &[Entry], ended: Ended, gaps: usize) -> Option<NaiveDate> {
        self.options.newest_day?;
        // A computer's rows are sentences still, the dividers as well.
        let entries: Vec<Entry> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Sentence(row) => Entry::Item(parse::parse_row(row, &[])),
                other => other.clone(),
            })
            .collect();
        self.options.newest_day.filter(|_| {
            ended != Ended::Beginning
                && gaps == 0
                && !self.options.from_here
                && !self.screen.reads_pictures()
                && undated(&entries) > 0
                && !entries.iter().any(is_day)
                && missed_days(&entries).is_empty()
        })
    }

    fn asked_to_end(&self) -> Ended {
        if self.control.stopping() {
            Ended::Stopped
        } else {
            Ended::Time
        }
    }

    /// As [`Reader::keep_look`], of the look the strip took in last. What stands over
    /// `leaving` will be there in the next look, too.
    fn keep_strip(&mut self, list: Frame, strip: &mut Strip, leaving: Option<f64>) {
        if self.keeper.is_none() {
            return;
        }
        let rows: Vec<(f64, f64)> = strip
            .last
            .iter()
            .filter(|row| row.whole())
            .map(|row| (row.top, row.top + row.height))
            .collect();
        // (In the middle of a message higher than the list no row is whole.)
        let parts = strip.last.iter().map(|row| (row.top, row.top));
        let rows = if rows.is_empty() {
            parts.collect()
        } else {
            rows
        };
        let mut shots = std::mem::take(&mut strip.shots);
        let offset = strip.offset;
        self.keep_look(list, &rows, &mut shots, strip.stretch, leaving, |at| {
            at + offset
        });
        strip.shots = shots;
    }

    /// Give a list that was moved the time to come to rest, unless the screen waits for that
    /// itself before it is looked at.
    fn settle(&self) {
        if !self.screen.waits_for_rest() {
            sleep(SETTLE);
        }
    }
}

/// What a line of a chat is, where it is no text: a notice has no sender, and in place of a
/// photo or a sticker LINE has words that say so.
pub(crate) fn kind_of(sender: Option<&str>, text: &str) -> Option<&'static str> {
    if sender.is_none() {
        return Some("notice");
    }
    if text == parse::MEDIA_PLACEHOLDER {
        return Some("media");
    }
    Some(match chats::stands_for(text)? {
        "image" => "photo",
        "audio" => "voice",
        other => other,
    })
}

/// Whether a text is as long as LINE on a computer tells one at most, and ends the way it cuts
/// a longer one off.
fn ends_at_the_limit(text: &str) -> bool {
    text.ends_with("...") && text.chars().count() >= 990
}

/// Stands for a small picture in a text (one of LINE's own emoji), of which LINE tells screen
/// readers only that something is there.
const SMALL_PICTURE: &str = "(emoji)";

/// What is written under a text LINE showed only the beginning of.
pub const CUT: &str = "[LINE 只顯示了開頭，後面還有]";

/// Stands for the sender of a message LINE does not tell the sender of.
pub const NOBODY_KNOWN: &str = "[LINE 沒有說是誰]";

/// The day a reading came back to, where it did not come to the beginning.
/// Two readings of one chat as one: `newer` as far as it goes back, before it what `older` has.
/// They are put together at the oldest day `newer` has, which it has as a whole. Where `older`
/// was not read from that day on, or the day does not begin with the same messages in it,
/// something may be missing between them: that is told as a gap, in its place. Where `older`
/// has nothing older, `newer` is given back as it was.
pub(crate) fn join(newer: Transcript, older: Transcript) -> Result<Transcript, Box<Transcript>> {
    let (Some(seam), Some(last)) = (
        newer.lines.first().map(|line| line.date),
        older.lines.last().map(|line| line.date),
    ) else {
        return Err(Box::new(newer));
    };
    let first = older.lines.partition_point(|line| line.date < seam);
    if first == 0 || newer.title != older.title {
        return Err(Box::new(newer));
    }
    // Not each of the messages has to be the same: one may have come or been unsent meanwhile,
    // and who wrote a message is not told alike in every look.
    let begins = |lines: &[Line]| -> Vec<(Option<String>, String)> {
        let of_the_day = || lines.iter().take_while(|line| line.date == seam);
        let said = |line: &Line| (line.time.clone(), line.text.clone());
        let timed = of_the_day().filter(|line| line.time.is_some());
        let timed: Vec<_> = timed.take(8).map(said).collect();
        if timed.is_empty() {
            of_the_day().take(8).map(said).collect()
        } else {
            timed
        }
    };
    let (ours, theirs) = (begins(&newer.lines), begins(&older.lines[first..]));
    let mut alike = 0;
    let mut from = 0;
    for one in &theirs {
        if let Some(at) = ours[from..].iter().position(|other| other == one) {
            from += at + 1;
            alike += 1;
        }
    }
    let meet = alike >= theirs.len().min(ours.len()).clamp(1, 3);
    if !meet {
        eprintln!(
            "two parts of a long chat do not meet, and a gap is told there: the older ends {} \
             days before the day they were to meet on, which begins with {} and {} messages, \
             {alike} of them alike",
            (seam - last).num_days().max(0),
            ours.len(),
            theirs.len(),
        );
    }
    let mut lines = older.lines;
    lines.truncate(first);
    let seam_at = lines.len();
    lines.extend(newer.lines);
    lines[seam_at].gap_before |= !meet;
    Ok(Transcript {
        reached_start: older.reached_start,
        ended: older.ended,
        read_back_to: older.read_back_to,
        // Which of its gaps are in what is left out of `older` is not known: all are told.
        gaps: newer.gaps + older.gaps + usize::from(!meet),
        lines,
        ..newer
    })
}

pub(crate) fn back_to(ended: Ended, lines: &[Line]) -> Option<NaiveDate> {
    (ended != Ended::Beginning)
        .then(|| lines.first().map(|line| line.date))
        .flatten()
}

impl Transcript {
    /// The same, with its end told for the LINE it was read from: a computer's LINE holds only a
    /// part of a chat, so the beginning of its list is not known to be that of the chat.
    pub fn told_for_its_line(mut self) -> Self {
        let ended = self.ended.of(&self.source);
        if ended != self.ended {
            self.ended = ended;
            self.reached_start = false;
            self.read_back_to = back_to(ended, &self.lines);
        }
        self
    }
}

/// What the text file says under its title where the chat is not whole: one line, where LINE's
/// own export says when it was written, and which programs that read this format pass over.
pub fn note(transcript: &Transcript) -> Option<String> {
    let mut zh = Vec::new();
    let mut en = Vec::new();
    if let (Some(why_zh), Some(why_en)) = (transcript.ended.why(true), transcript.ended.why(false))
    {
        let day = transcript.read_back_to.map(|day| day.format("%Y-%m-%d"));
        match day {
            Some(day) => {
                zh.push(format!("只往回讀到 {day}，更早的訊息不在這裡（{why_zh}）"));
                en.push(format!(
                    "read back to {day}, nothing older is here ({why_en})"
                ));
            }
            None => {
                zh.push(format!("沒有讀到訊息（{why_zh}）"));
                en.push(format!("no message was read ({why_en})"));
            }
        }
    }
    if transcript.gaps > 0 {
        zh.push(format!("有 {} 處可能少了訊息", transcript.gaps));
        en.push(format!(
            "messages may be missing in {} places",
            transcript.gaps
        ));
    }
    // Read to the end of what a computer has, and joined everywhere: then it is not known.
    let (sure_zh, sure_en) = if transcript.ended == Ended::ThisComputer && transcript.gaps == 0 {
        ("可能不完整", "Maybe incomplete")
    } else {
        ("不完整", "Incomplete")
    };
    (!zh.is_empty()).then(|| {
        format!(
            "{sure_zh}：{}。{sure_en}: {}.",
            zh.join("；"),
            en.join("; ")
        )
    })
}

/// The chat as LINE's phone apps write one out as text: a format other programs read.
pub fn as_export(transcript: &Transcript, own_name: &str) -> String {
    let mut out = format!("[LINE] {}的聊天記錄\n", transcript.title);
    if let Some(note) = note(transcript) {
        out.push_str(&note);
        out.push('\n');
    }
    let mut day = None;
    let mut last = "00:00";
    for line in &transcript.lines {
        // LINE's own export has a line for a message somebody else unsent, and none for one's own.
        if line.sender.is_none() && says_own_unsent(&line.text) {
            continue;
        }
        if day != Some(line.date) {
            day = Some(line.date);
            last = "00:00";
            out.push_str(&format!("\n{}\n", line.date.format("%Y/%m/%d")));
        }
        // Every line of this format begins with a time: one that does not goes on with the
        // message before it. LINE writes a notice as its time, a tab and its text; the time is
        // not on the screen, so it stands at the one before it.
        let time = line.time.as_deref().unwrap_or(last);
        last = time;
        let mut text = line.text.replace('\n', "\n\t\t");
        if line.cut {
            text.push_str(&format!("\n\t\t{CUT}"));
        }
        match line.sender.as_deref() {
            None if line.of_nobody_known() => {
                out.push_str(&format!("{time}\t{NOBODY_KNOWN}\t{text}\n"));
            }
            None => out.push_str(&format!("{time}\t{text}\n")),
            Some("") => out.push_str(&format!("{time}\t{own_name}\t{text}\n")),
            Some(sender) => out.push_str(&format!("{time}\t{sender}\t{text}\n")),
        }
    }
    out
}

/// Whether a line without a sender is the one LINE leaves where one unsent a message oneself.
fn says_own_unsent(notice: &str) -> bool {
    // (Japanese and Thai as they follow from what LINE says of somebody else, which has the
    // name in front.)
    const OWN: [&str; 5] = [
        "您已收回訊息",
        "你已收回訊息",
        "You unsent a message",
        "メッセージの送信を取り消しました",
        "คุณยกเลิกข้อความ",
    ];
    OWN.iter().any(|own| notice.trim_start().starts_with(own))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sender_line_does_not_tell_is_said_to_be_unknown() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 3).unwrap();
        let rows = |all: &[&str]| all.iter().map(|r| Entry::Sentence(r.to_string())).collect();
        let lines = to_lines(
            rows(&[
                "2026.01.02 星期五",
                "Alice, hi, 下午 8:49",
                "取消, 下午 8:50",
                "Alice joined the chat.",
            ]),
            None,
            today,
            "Alice",
        );
        assert_eq!(lines[1].sender, None);
        let written = serde_json::to_string(&lines[1]).unwrap();
        assert!(written.contains(r#""sender_unknown":true"#), "{written}");
        let notice = serde_json::to_string(&lines[2]).unwrap();
        assert!(!notice.contains("sender"), "{notice}");
        // In a chat of several the chat's name is not the name of a sender.
        let unnamed = |title: &str| {
            let mut all: Vec<Entry> = rows(&[
                "2026.01.02 星期五",
                "Alice, hi, 下午 8:49",
                "ok, 下午 8:50, 已讀",
            ]);
            all.push(Entry::Item(Item::Message {
                sender: Sender::Unnamed,
                text: "yes".into(),
                time: chrono::NaiveTime::from_hms_opt(20, 51, 0).unwrap(),
            }));
            to_lines(all, None, today, title)[2].sender.clone()
        };
        assert_eq!(unnamed("Alice").as_deref(), Some("Alice"));
        assert_eq!(unnamed("Book club"), None);
    }

    #[test]
    fn a_text_line_cuts_off_is_known_by_its_length_and_end() {
        assert!(ends_at_the_limit(&("字".repeat(994) + "...")));
        assert!(!ends_at_the_limit(&"字".repeat(997)));
        assert!(!ends_at_the_limit("well..."));
    }

    #[test]
    fn times_that_run_back_for_good_tell_of_a_day_that_was_missed() {
        let day = |d| Entry::Item(Item::Date(NaiveDate::from_ymd_opt(2026, 3, d).unwrap()));
        let at = |hour, minute| {
            Entry::Item(Item::Message {
                sender: Sender::Me,
                text: "x".into(),
                time: chrono::NaiveTime::from_hms_opt(hour, minute, 0).unwrap(),
            })
        };
        // The divider between 23:07 and 11:43 is missing.
        let missing = [day(1), at(9, 0), at(23, 7), at(11, 43), at(15, 55), day(3)];
        assert_eq!(missed_days(&missing), [3]);
        // With it nothing is wrong, nor where a message or two arrived late.
        let whole = [day(1), at(9, 0), at(23, 7), day(2), at(11, 43), at(15, 55)];
        assert!(missed_days(&whole).is_empty());
        let late = [
            day(1),
            at(13, 7),
            at(13, 4),
            at(13, 4),
            at(13, 13),
            at(14, 0),
        ];
        assert!(missed_days(&late).is_empty());
    }

    #[test]
    fn a_text_shown_only_in_part_is_said_to_be_that_in_both_files() {
        let line = |text: &str, cut| Line {
            date: NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(),
            time: Some("08:01".to_string()),
            sender: Some("Alice".to_string()),
            text: text.to_string(),
            seen: None,
            cut,
            ..Line::default()
        };
        let transcript = Transcript {
            format: FORMAT,
            method: "tree",
            own_name: None,
            source: "line-android".to_string(),
            title: "Alice".to_string(),
            reached_start: true,
            ended: Ended::Beginning,
            read_back_to: None,
            gaps: 0,
            kind: None,
            screens: None,
            lines: vec![line("one\ntwo", true), line("three", false)],
        };
        assert_eq!(
            as_export(&transcript, "me"),
            format!(
                "[LINE] Alice的聊天記錄\n\n2026/01/02\n08:01\tAlice\tone\n\t\ttwo\n\t\t{CUT}\n08:01\tAlice\tthree\n"
            )
        );
        let json = serde_json::to_value(&transcript).unwrap();
        assert_eq!(json["lines"][0]["cut"], true);
        assert!(json["lines"][1].get("cut").is_none());
    }

    #[test]
    fn ones_own_unsent_message_is_told_from_another_ones_in_every_language() {
        for own in [
            "您已收回訊息",
            "You unsent a message.",
            "メッセージの送信を取り消しました",
            "คุณยกเลิกข้อความ",
        ] {
            assert!(says_own_unsent(own), "{own}");
        }
        for other in [
            "Alice已收回訊息",
            "Alice unsent a message.",
            "Aliceがメッセージの送信を取り消しました",
            "Alice ยกเลิกข้อความ",
        ] {
            assert!(!says_own_unsent(other), "{other}");
        }
    }

    #[test]
    fn a_time_line_does_not_show_is_not_written() {
        let rows = [
            "2026年12月26日",
            "Alice已收回訊息",
            "2026年12月27日",
            "Bob joined the chat",
            "Alice, hi, 上午 9:05",
            "Alice已收回訊息",
            "您已收回訊息",
            "Bob left the chat",
            "Alice, 我已收回訊息, 上午 9:06",
        ];
        let entries = rows
            .into_iter()
            .map(|row| Entry::Sentence(row.to_string()))
            .collect();
        let day = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let transcript = Transcript {
            format: FORMAT,
            method: "tree",
            own_name: None,
            source: "line-mac".to_string(),
            title: "Alice".to_string(),
            reached_start: true,
            ended: Ended::Beginning,
            read_back_to: None,
            gaps: 0,
            kind: None,
            screens: None,
            lines: to_lines(entries, None, day, "Alice"),
        };
        // The JSON keeps every line, and says no time where LINE shows none.
        let json = serde_json::to_value(&transcript).unwrap();
        assert_eq!(json["format"], FORMAT);
        let times: Vec<Option<&str>> = json["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.get("time").map(|time| time.as_str().unwrap()))
            .collect();
        assert_eq!(
            times,
            [None, None, Some("09:05"), None, None, None, Some("09:06")]
        );
        // The TXT leaves out what one unsent oneself, as LINE does, and nothing else.
        assert_eq!(
            as_export(&transcript, "me"),
            "[LINE] Alice的聊天記錄\n\n2026/12/26\n00:00\tAlice已收回訊息\n\n2026/12/27\n\
             00:00\tBob joined the chat\n09:05\tAlice\thi\n09:05\tAlice已收回訊息\n\
             09:05\tBob left the chat\n09:06\tAlice\t我已收回訊息\n"
        );
    }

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
    fn reading_goes_on_past_its_time_only_until_a_day_is_seen_and_not_for_ever() {
        let minute = Duration::from_secs(60);
        assert!(reads_on(false, minute + minute / 2, Some(minute)));
        assert!(!reads_on(true, minute + minute / 2, Some(minute)));
        assert!(!reads_on(false, minute * 2 + minute / 60, Some(minute)));
        assert!(!reads_on(false, minute, None));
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

    /// Made-up chats read from a list that tells all the rows it holds: older ones come in at
    /// its beginning, and what else `with` says happens. `d`: rows go from its newest end once
    /// it holds many. `n`: new messages come in there. `g`: a row in it goes. `c`: one comes in
    /// between. `r`: a row reads differently from one look to the next. Of the rows that stood
    /// in the chat from the first look to the last: how many there were, how many were lost,
    /// how many of those where no gap was told, how many are there more than once, and the
    /// gaps; and how many new messages that were told are not there.
    fn fetched(chats: u64, with: &str) -> (usize, usize, usize, usize, usize, usize) {
        let mut sums = (0, 0, 0, 0, 0, 0);
        for chat in 1..=chats {
            let mut state = chat.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut random = move |below: u64| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) % below
            };
            // Each row: what it reads as, and who it is. Every third is a photo, and photos of
            // one sender and minute read the same.
            let mut made = 0usize;
            let mut row = |random: &mut dyn FnMut(u64) -> u64, new: bool| {
                made += 1;
                let text = if random(3) == 0 {
                    format!("[photo] {} {}", random(2), made / 6)
                } else {
                    format!("message {made}")
                };
                (text, made, new)
            };
            let mut rows: Vec<(String, usize, bool)> =
                (0..400).map(|_| row(&mut random, false)).collect();
            let stood: Vec<usize> = rows.iter().map(|row| row.1).collect();
            let mut gone: Vec<usize> = Vec::new();
            let mut told_new: Vec<usize> = Vec::new();
            // What the list holds: from its oldest row to the one after its newest.
            let (mut from, mut to) = (rows.len() - 40, rows.len());
            let mut all: Vec<Seen> = Vec::new();
            let mut gaps = 0;
            let mut last = false;
            loop {
                let now: Vec<Seen> = rows[from..to]
                    .iter()
                    .map(|(text, id, _)| Seen {
                        // How many have read it is a part of what a row reads as.
                        text: if with.contains('r') && random(12) == 0 {
                            format!("{text} read {}", random(50))
                        } else {
                            text.clone()
                        },
                        top: 0.0,
                        height: 50.0,
                        entry: Entry::Sentence(id.to_string()),
                    })
                    .collect();
                told_new.extend(rows[from..to].iter().filter(|row| row.2).map(|row| row.1));
                let joined;
                (all, joined, _) = laid_over(all, now);
                gaps += usize::from(!joined);
                if last {
                    break;
                }
                from = from.saturating_sub(5 + random(26) as usize);
                last = from == 0;
                if with.contains('n') && random(4) == 0 {
                    let whole = to == rows.len();
                    for _ in 0..=random(3) {
                        rows.push(row(&mut random, true));
                    }
                    to = if whole { rows.len() } else { to };
                }
                if with.contains('g') && random(4) == 0 {
                    let at = from + random((to - from) as u64) as usize;
                    gone.push(rows.remove(at).1);
                    to -= 1;
                }
                if with.contains('c') && random(4) == 0 {
                    let at = from + random((to - from) as u64) as usize;
                    let comes = row(&mut random, false);
                    rows.insert(at, comes);
                    to += 1;
                }
                if with.contains('d') && to - from > 100 {
                    to = from + 60 + random(40) as usize;
                }
            }
            let mut times: std::collections::HashMap<usize, usize> =
                std::collections::HashMap::new();
            for row in &all {
                if let Entry::Sentence(id) = &row.entry {
                    *times.entry(id.parse().unwrap()).or_default() += 1;
                }
            }
            let stood = stood.iter().filter(|id| !gone.contains(id));
            let lost = stood.clone().filter(|id| !times.contains_key(id)).count();
            told_new.sort_unstable();
            told_new.dedup();
            told_new.retain(|id| !gone.contains(id) && !times.contains_key(id));
            sums.0 += stood.clone().count();
            sums.1 += lost;
            sums.2 += if gaps == 0 { lost } else { 0 };
            sums.3 += stood
                .filter(|id| times.get(id).is_some_and(|n| *n > 1))
                .count();
            sums.4 += gaps;
            sums.5 += told_new.len();
        }
        sums
    }

    #[test]
    fn nothing_is_lost_in_silence_on_a_list_that_tells_all_its_rows() {
        for with in ["", "r", "n", "g", "c", "d", "dn", "dr", "dg", "dc", "dngcr"] {
            let (rows, lost, silent, twice, gaps, new) = fetched(150, with);
            let told = format!(
                "with '{with}': rows {rows}, lost {lost} (in silence {silent}), twice {twice}, gaps {gaps}, new ones lost {new}"
            );
            // Rows that read alike at the very end of what the list holds cannot be told
            // apart; nothing else may be lost or doubled, and that only where rows change.
            let changes = with.contains(['g', 'c']);
            let few = if changes { rows / 10_000 } else { 0 };
            assert!(
                lost <= few && silent <= few && twice <= few && new == 0,
                "{told}"
            );
        }
    }

    #[test]
    fn what_a_list_tells_is_laid_over_what_it_told_before() {
        let read = |rows: &[Seen]| rows.iter().map(|r| r.text.clone()).collect::<Vec<_>>();
        let look = |texts: &[&str]| look(0.0, texts);
        // Older rows were put in before the known ones.
        let (all, joined, _) = laid_over(look(&["c", "d", "e"]), look(&["a", "b", "c", "d", "e"]));
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c", "d", "e"]);
        // The list dropped its newest rows as it took in older ones.
        let (all, joined, _) = laid_over(
            look(&["c", "d", "e", "f"]),
            look(&["a", "b", "c", "d", "e"]),
        );
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c", "d", "e", "f"]);
        // Nothing new.
        let (all, joined, _) = laid_over(look(&["a", "b", "c"]), look(&["a", "b", "c"]));
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c"]);
        // A newer row came in at the end.
        let (all, joined, _) = laid_over(look(&["a", "b", "c", "d"]), look(&["b", "c", "d", "e"]));
        assert!(joined);
        assert_eq!(read(&all), ["a", "b", "c", "d", "e"]);
        // Nothing in common: what is told now is older.
        let (all, joined, _) = laid_over(look(&["x", "y", "z"]), look(&["a", "b", "c"]));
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
    fn rows_alike_that_leave_the_way_a_guess_are_counted_when_read_from_pictures() {
        // Photos that read the same, one under the other: the list may have gone by one
        // of them or by two, and nothing but the rows is there to tell.
        for (read, gaps) in [(true, 1), (false, 0)] {
            let mut strip = Strip {
                read,
                ..Strip::default()
            };
            strip.add(look(100.0, &["p", "p", "p"]), 0.0);
            let (moved, _) = strip.add(look(100.0, &["p", "p", "p"]), 90.0);
            assert_eq!(moved, Some(100.0));
            assert_eq!(strip.gaps, gaps);
        }
    }

    #[test]
    fn looks_that_do_not_show_the_same_rows_are_counted_and_nothing_is_dropped() {
        // The place of each look is known to the dot, as pictures tell it.
        let mut strip = Strip::default();
        strip.add(look(100.0, &["c", "d", "e"]), 0.0);
        strip.sure = true;
        strip.exact = true;
        strip.read = true;
        // The list went down by 100, and this look passed "c" over between "b" and "d".
        let mut now = look(100.0, &["a", "b"]);
        now.extend(look(250.0, &["d"]));
        assert_eq!(strip.add(now, 100.0), (Some(100.0), 2));
        assert_eq!(strip.gaps, 1);
        // The same place again: "c" is there, and "d" was found a little smaller. It is
        // the row known already, not another one.
        let mut again = look(100.0, &["a", "b", "c"]);
        again.push(Seen {
            text: "d".into(),
            top: 256.0,
            height: 44.0,
            entry: Entry::Sentence("d".into()),
        });
        assert_eq!(strip.add(again, 0.0), (Some(0.0), 0));
        assert_eq!(strip.gaps, 2);
        assert_eq!(texts(strip), ["a", "b", "c", "d", "e"]);
    }

    /// What a strip holds, oldest first, as the words of its rows.
    fn words(strip: Strip) -> Vec<String> {
        strip
            .oldest_first()
            .into_iter()
            .map(|entry| match entry {
                Entry::Sentence(text) => text,
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// Eight messages read from the newest end upwards in three looks, the list going 100
    /// at a time; a screen that knows where the list stands tells it after each.
    fn read_upwards() -> Strip {
        let mut strip = Strip::default();
        strip.add(look(100.0, &["m5", "m6", "m7", "m8"]), 0.0);
        strip.stands((0, 0.0));
        strip.add(look(100.0, &["m3", "m4", "m5", "m6"]), 100.0);
        strip.stands((0, 100.0));
        strip.add(look(100.0, &["m1", "m2", "m3", "m4"]), 100.0);
        strip.stands((0, 200.0));
        strip
    }

    #[test]
    fn rows_seen_again_after_the_list_jumped_are_not_written_twice() {
        // A message came in and the list went to its newest end by itself: the look shares
        // nothing with the one before, but three of its rows were taken in earlier.
        let mut strip = read_upwards();
        let jumped = look(100.0, &["m6", "m7", "m8", "n1"]);
        assert_eq!(strip.movement(&jumped, 100.0), None);
        assert_eq!(strip.joins(&jumped, 100.0), Some(-250.0));
        let (moved, gained) = strip.add(jumped, 100.0);
        assert_eq!((moved, gained), (Some(-250.0), 1));
        assert_eq!(strip.gaps, 0);
        // The new message stands at the newest end, after the last one known.
        assert_eq!(
            words(strip),
            ["m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "n1"]
        );
    }

    #[test]
    fn two_jumps_in_a_row_leave_every_row_once() {
        let mut strip = read_upwards();
        assert_eq!(
            strip.add(look(100.0, &["m6", "m7", "m8", "n1"]), 100.0).1,
            1
        );
        // Upwards again by 100, and another message comes in: back at the newest end.
        assert_eq!(
            strip.add(look(100.0, &["m4", "m5", "m6", "m7"]), 100.0).1,
            0
        );
        let again = look(100.0, &["m7", "m8", "n1", "n2"]);
        assert_eq!(strip.add(again, 100.0), (Some(-150.0), 1));
        // And once more before the list was moved at all.
        let third = look(100.0, &["m8", "n1", "n2", "n3"]);
        assert_eq!(strip.add(third, 0.0), (Some(-50.0), 1));
        assert_eq!(strip.gaps, 0);
        assert_eq!(
            words(strip),
            [
                "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "n1", "n2", "n3"
            ]
        );
    }

    #[test]
    fn a_jump_by_more_than_a_screen_at_the_newest_end_is_newer_than_all_that_is_known() {
        // More messages came in than the list shows: nothing in view is known. The list
        // would not go further towards the newer ones, so it stands at its newest end.
        let mut strip = read_upwards();
        let jumped = look(100.0, &["n1", "n2", "n3", "n4"]);
        assert_eq!(strip.joins(&jumped, 0.0), None);
        strip.newest = true;
        assert_eq!(strip.add(jumped, 0.0), (None, 4));
        strip.newest = false;
        // The screen is in a stretch of its own from here.
        strip.stands((1, 0.0));
        // Told once that messages may be missing between, and never put before the others.
        assert_eq!(strip.gaps, 1);
        // Upwards by 100: rows that are known come into view, and the screen sees that
        // this is where the first look of all stood, less 100.
        (strip.sure, strip.exact) = (true, true);
        assert_eq!(strip.found((1, 100.0), Some(100.0)), Some(100.0));
        let by = strip.found((0, -100.0), Some(100.0)).unwrap();
        assert_eq!(strip.add(look(100.0, &["m7", "m8", "n1", "n2"]), by).1, 0);
        // So nothing is missing between after all, and every row is there once.
        assert_eq!(strip.gaps, 0);
        let places: Vec<f64> = {
            let mut places: Vec<f64> = strip.rows.iter().map(|row| row.at).collect();
            places.sort_by(f64::total_cmp);
            places
        };
        assert!(places.windows(2).all(|pair| pair[1] - pair[0] == 50.0));
        assert_eq!(
            words(strip),
            [
                "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "n1", "n2", "n3", "n4"
            ]
        );
    }

    #[test]
    fn reading_upwards_from_messages_that_came_in_meets_the_rows_read_before() {
        // As above, on a screen that tells only how far the list went from look to look.
        let mut strip = read_upwards();
        strip.newest = true;
        assert_eq!(
            strip.add(look(100.0, &["n1", "n2", "n3", "n4"]), 0.0),
            (None, 4)
        );
        strip.newest = false;
        (strip.sure, strip.exact) = (true, true);
        // Two known rows in view: too few to say where this is.
        strip.add(look(100.0, &["m7", "m8", "n1", "n2"]), 100.0);
        assert_eq!(strip.gaps, 1);
        // Four: the stretch is laid to them, and what it held of them is not kept twice.
        assert_eq!(
            strip.add(look(100.0, &["m5", "m6", "m7", "m8"]), 100.0).1,
            0
        );
        assert_eq!(strip.gaps, 0);
        assert_eq!(
            words(strip),
            [
                "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "n1", "n2", "n3", "n4"
            ]
        );
    }

    #[test]
    fn a_look_that_shares_nothing_and_is_not_at_the_newest_end_is_older_as_before() {
        let mut strip = read_upwards();
        assert_eq!(
            strip.add(look(100.0, &["k1", "k2", "k3"]), 100.0),
            (None, 3)
        );
        assert_eq!(strip.gaps, 1);
        assert_eq!(words(strip)[..4], ["k1", "k2", "k3", "m1"]);
    }

    #[test]
    fn the_place_the_screen_tells_holds_over_looks_that_were_not_taken_in() {
        // After the third look the list went further than could be followed; the look
        // there was not taken in, the list was moved back twice, and the screen then found
        // itself 50 on from the third look: every row in view is known.
        let mut strip = read_upwards();
        (strip.sure, strip.exact) = (true, true);
        let by = strip.found((0, 250.0), None).unwrap();
        assert_eq!(by, 50.0);
        let back = look(100.0, &["m0", "m1", "m2", "m3"]);
        assert_eq!(strip.add(back, by), (Some(50.0), 1));
        assert_eq!(strip.gaps, 0);
        assert_eq!(words(strip).len(), 9);
        // A stretch the strip has no look of says nothing.
        assert_eq!(read_upwards().found((3, 250.0), None), None);
    }

    #[test]
    fn rows_that_all_read_the_same_do_not_say_where_a_look_stands() {
        // Photos, one after another: found again everywhere, so they tell no place.
        let mut strip = Strip::default();
        strip.add(look(100.0, &["photo", "photo", "photo", "end"]), 0.0);
        strip.add(look(100.0, &["photo", "photo", "photo", "photo"]), 100.0);
        strip.add(look(100.0, &["photo", "photo", "photo", "photo"]), 200.0);
        assert_eq!(
            strip.among(&look(100.0, &["photo", "photo", "photo"])),
            None
        );
        // With one row among them that reads otherwise there is one place only.
        assert_eq!(
            strip.among(&look(100.0, &["photo", "photo", "end"])),
            Some(strip.offset - 50.0)
        );
        // A row that stands where another one is known: not that place.
        assert_eq!(strip.among(&look(100.0, &["photo", "other", "end"])), None);
    }

    /// A message in view as a whole.
    fn message(top: f64, height: f64, sender: Sender, text: &str, minute: u32) -> Seen {
        let item = Item::Message {
            sender,
            text: text.to_string(),
            time: chrono::NaiveTime::from_hms_opt(4, minute, 0).unwrap(),
        };
        Seen {
            text: format!("{item:?}"),
            top,
            height,
            entry: Entry::Item(item),
        }
    }

    /// A card pushes everything down, and in the same look a picture that came moves short
    /// rows by more than their height besides: neither rule alone puts all of them right.
    #[test]
    fn a_card_and_a_picture_that_come_at_once_double_nothing() {
        let row = |top: f64, height: f64, words: &str, minute| {
            message(top, height, Sender::Named("甲".to_string()), words, minute)
        };
        let mut strip = Strip::default();
        strip.add(
            vec![
                row(300.0, 60.0, "one", 5),
                row(360.0, 200.0, "a picture's words", 6),
                row(560.0, 60.0, "two", 7),
                row(620.0, 60.0, "three", 8),
                row(680.0, 60.0, "two", 9),
            ],
            0.0,
        );
        strip.sure = true;
        // The list went 700; the card pushed by 464, the picture grew by 68.
        let now = vec![
            row(280.0, 1184.0, "with a card", 3),
            row(1464.0, 60.0, "one", 5),
            row(1524.0, 268.0, "a picture's words", 6),
            row(1792.0, 60.0, "two", 7),
            row(1852.0, 60.0, "three", 8),
            row(1912.0, 60.0, "two", 9),
        ];
        let (_, gained) = strip.add(now, 700.0);
        assert_eq!((gained, strip.gaps), (1, 0));
        let (entries, _, loose) = strip.oldest_first_placed();
        let minutes: Vec<String> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Item(Item::Message { time, .. }) => time.format("%M").to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(minutes, ["03", "05", "06", "07", "08", "09"]);
        assert!(loose.is_empty());
    }

    /// The card of a link comes under an older message and pushes all below it down, which no
    /// scrolling tells.
    #[test]
    fn rows_that_a_card_pushed_down_are_followed() {
        let row = |top: f64, height: f64, words: &str, minute| {
            message(top, height, Sender::Named("甲".to_string()), words, minute)
        };
        let begun = |rows: Vec<Seen>| {
            let mut strip = Strip::default();
            strip.add(rows, 0.0);
            strip.sure = true;
            strip
        };
        let mut strip = begun(vec![
            row(271.0, 61.0, "one", 5),
            row(350.0, 377.0, "two", 6),
            row(745.0, 274.0, "three", 7),
        ]);
        let now = vec![
            row(280.0, 1200.0, "with a card", 3),
            row(1498.0, 61.0, "one", 5),
            row(1577.0, 377.0, "two", 6),
        ];
        assert_eq!(strip.add(now, 700.0), (Some(1227.0), 1));
        assert_eq!(strip.gaps, 0);
        let (entries, _, loose) = strip.oldest_first_placed();
        let words = |entry: &Entry| match entry {
            Entry::Item(Item::Message { text, .. }) => text.clone(),
            other => format!("{other:?}"),
        };
        let words: Vec<String> = entries.iter().map(words).collect();
        assert_eq!(words, ["with a card", "one", "two", "three"]);
        assert!(loose.is_empty());
        // One text is enough, one mark that reads like others is not: then nothing is joined.
        let now = |words: &str| vec![row(280.0, 1400.0, "a", 3), row(1700.0, 319.0, words, 5)];
        let strip = begun(vec![row(300.0, 319.0, "one", 5)]);
        assert_eq!(strip.joins(&now("one"), 900.0), Some(1400.0));
        let strip = begun(vec![row(300.0, 319.0, "[照片]", 5)]);
        assert_eq!(strip.joins(&now("[照片]"), 900.0), None);
        // What the device told holds where nothing speaks against it.
        assert_eq!(strip.joins(&now("other"), 900.0), Some(900.0));
        // A text that ought to be well in view and is nowhere was pushed out of it.
        let strip = begun(vec![row(300.0, 319.0, "one", 5)]);
        assert_eq!(strip.joins(&now("other"), 900.0), None);
        assert_eq!(strip.joins(&now("other"), 1900.0), Some(1900.0));
    }

    /// Two looks that share nothing but videos, which all read alike, and a card between them.
    #[test]
    fn a_push_is_noticed_where_only_photos_and_videos_are_in_common() {
        let bob = || Sender::Named("乙".to_string());
        let part = |upper,
                    top: f64,
                    height: f64,
                    sender,
                    said: Option<&str>,
                    text: &str,
                    minute: Option<u32>| Seen {
            top,
            height,
            text: format!("part of {text}"),
            entry: Entry::Piece {
                upper,
                piece: phone::Piece {
                    sender,
                    said: said.map(str::to_string),
                    text: text.into(),
                    time: minute.map(|m| chrono::NaiveTime::from_hms_opt(4, m, 0).unwrap()),
                },
            },
        };
        let row =
            |top: f64, height: f64, words: &str, minute| message(top, height, bob(), words, minute);
        let begun = |rows: Vec<Seen>| {
            let mut strip = Strip::default();
            strip.add(rows, 0.0);
            strip.sure = true;
            strip
        };
        // The text under the video ought to be in view, and only a video's upper end is there.
        let strip = begun(vec![
            part(
                false,
                271.0,
                273.0,
                Sender::Unnamed,
                None,
                "[影片]",
                Some(4),
            ),
            row(562.0, 255.0, "short", 5),
            row(1328.0, 380.0, "[影片]", 44),
        ]);
        let now = |words: &str| {
            vec![
                part(
                    false,
                    271.0,
                    1523.0,
                    Sender::Unnamed,
                    Some("long"),
                    "long",
                    Some(3),
                ),
                part(true, 1812.0, 257.0, bob(), None, words, None),
            ]
        };
        assert_eq!(strip.joins(&now("[影片]"), 1090.0), None);
        // An end that shows nothing of what it is may be that text.
        assert_eq!(
            strip.joins(&now(parse::MEDIA_PLACEHOLDER), 1090.0),
            Some(1090.0)
        );
        // The photo of 9:50 is 558 lower than the list went, among others that read alike.
        let strip = begun(vec![
            part(
                false,
                271.0,
                118.0,
                Sender::Unnamed,
                None,
                "[照片]",
                Some(50),
            ),
            row(407.0, 379.0, "[照片]", 57),
        ]);
        let now = vec![
            part(
                false,
                271.0,
                1471.0,
                Sender::Unnamed,
                Some("long"),
                "long",
                Some(50),
            ),
            row(1760.0, 269.0, "[照片]", 50),
        ];
        assert_eq!(strip.joins(&now, 1082.0), None);
    }

    /// The upper end of a video and the lower end of a text are no message, and whose text it
    /// is nobody knows where several write.
    #[test]
    fn ends_of_a_text_and_of_a_photo_are_not_put_together() {
        let piece = |sender, said: Option<&str>, text: &str, minute: Option<u32>| phone::Piece {
            sender,
            said: said.map(str::to_string),
            text: text.into(),
            time: minute.map(|m| chrono::NaiveTime::from_hms_opt(9, m, 0).unwrap()),
        };
        let mut strip = Strip::default();
        for (at, height, entry) in [
            (0.0, 60.0, said("甲", "one", 1)),
            (100.0, 60.0, said("乙", "two", 2)),
            (
                200.0,
                300.0,
                Entry::Piece {
                    upper: true,
                    piece: piece(Sender::Named("乙".into()), None, "[影片]", None),
                },
            ),
            (
                900.0,
                300.0,
                Entry::Piece {
                    upper: false,
                    piece: piece(Sender::Unnamed, Some("long"), "long", Some(3)),
                },
            ),
        ] {
            strip.rows.push(Placed {
                at,
                height,
                entry,
                stretch: 0,
                id: 0,
            });
        }
        let (entries, _, loose) = strip.oldest_first_placed();
        assert_eq!(loose, [2]);
        assert!(matches!(
            &entries[2],
            Entry::Item(Item::Message { sender: Sender::Unknown, text, .. }) if text == "long"
        ));
    }

    fn said(sender: &str, text: &str, minute: u32) -> Entry {
        Entry::Item(Item::Message {
            sender: Sender::Named(sender.into()),
            text: text.into(),
            time: chrono::NaiveTime::from_hms_opt(9, minute, 0).unwrap(),
        })
    }

    /// The row as a list shows it whose upper and lower edges are at 0 and `list`: cut off
    /// by one of them, only that part of it, as an app tells it.
    fn in_list(entry: &Entry, top: f64, height: f64, list: f64) -> Option<Seen> {
        let (from, to) = (top.max(0.0), (top + height).min(list));
        if to - from < 1.0 {
            return None;
        }
        let (above, below) = (top < 0.0, top + height > list);
        let entry = match entry {
            Entry::Item(Item::Message { sender, text, time }) if above != below => Entry::Piece {
                upper: below,
                piece: phone::Piece {
                    sender: if below {
                        sender.clone()
                    } else {
                        Sender::Unnamed
                    },
                    said: Some(text.clone()),
                    text: text.clone(),
                    time: above.then_some(*time),
                },
            },
            _ if above || below => return None,
            entry => entry.clone(),
        };
        let text = match &entry {
            Entry::Piece { piece, .. } => format!("part of {:?}", piece.text),
            entry => format!("{entry:?}"),
        };
        Some(Seen {
            text,
            top: from,
            height: to - from,
            entry,
        })
    }

    fn in_view(rows: &[(Entry, f64)], position: f64, list: f64) -> Vec<Seen> {
        let mut top = -position;
        rows.iter()
            .filter_map(|(entry, height)| {
                let seen = in_list(entry, top, *height, list);
                top += height;
                seen
            })
            .collect()
    }

    #[test]
    fn a_message_told_in_parts_is_not_left_out_for_one_near_it_that_reads_the_same() {
        // The same word by two people, and by one of them a minute later: one of the four
        // was only ever seen in parts.
        let part = |upper: bool, sender: Sender, time: Option<u32>, top: f64| Seen {
            text: "part of \"ok\"".into(),
            top,
            height: 150.0,
            entry: Entry::Piece {
                upper,
                piece: phone::Piece {
                    sender,
                    said: Some("ok".into()),
                    text: "ok".into(),
                    time: time.map(|minute| chrono::NaiveTime::from_hms_opt(9, minute, 0).unwrap()),
                },
            },
        };
        let whole = |entry: Entry, top: f64| Seen {
            text: format!("{entry:?}"),
            top,
            height: 100.0,
            entry,
        };
        let mut strip = Strip::default();
        strip.add(
            vec![
                whole(said("a", "ok", 1), 100.0),
                part(true, Sender::Named("b".into()), None, 200.0),
                part(false, Sender::Unnamed, Some(1), 350.0),
                whole(said("a", "ok", 2), 500.0),
            ],
            0.0,
        );
        assert_eq!(
            strip.oldest_first(),
            [said("a", "ok", 1), said("b", "ok", 1), said("a", "ok", 2)]
        );
        // Where the upper end tells no side, the lower one, by which the time stands, does.
        let mut strip = Strip::default();
        strip.add(
            vec![
                part(true, Sender::Unknown, None, 200.0),
                part(false, Sender::Me, Some(1), 350.0),
            ],
            0.0,
        );
        assert!(matches!(
            strip.oldest_first()[..],
            [Entry::Item(Item::Message {
                sender: Sender::Me,
                ..
            })]
        ));
        // A part that tells no side may be of anybody's message.
        let end = part(true, Sender::Unknown, None, 200.0).entry;
        assert!(part_of(&said("a", "ok", 1), &end));
    }

    #[test]
    fn a_row_in_the_place_of_one_that_went_is_not_left_out() {
        // The sign over the list went as older rows came in, and the device counts its
        // height as way: "c" stands where the sign was.
        let mut strip = Strip::default();
        strip.add(look(100.0, &["sign", "d", "e", "f"]), 0.0);
        strip.sure = true;
        let (moved, gained) = strip.add(look(100.0, &["b", "c", "d", "e"]), 150.0);
        assert_eq!((moved, gained), (Some(50.0), 2));
        let mut read = texts(strip);
        read.retain(|row| row != "sign");
        assert_eq!(read, ["b", "c", "d", "e", "f"]);
    }

    #[test]
    fn rows_are_known_again_where_one_grew_or_came_in_between_them() {
        let mut strip = Strip::default();
        strip.add(look(100.0, &["d", "e", "f", "g"]), 0.0);
        strip.sure = true;
        let mut grown = look(100.0, &["b", "c", "d", "e", "f"]);
        grown[3].height += 40.0;
        grown[4].top += 40.0;
        assert_eq!(strip.add(grown, 140.0).1, 2);
        assert_eq!(texts(strip), ["b", "c", "d", "e", "f", "g"]);

        let mut strip = Strip::default();
        strip.add(look(400.0, &["c", "d", "e", "f"]), 0.0);
        strip.sure = true;
        let mut parted = look(300.0, &["a", "b", "x", "y", "c", "d"]);
        parted.extend(look(736.0, &["e", "f"]));
        assert_eq!(strip.add(parted, 236.0).1, 4);
        assert_eq!(texts(strip), ["a", "b", "x", "y", "c", "d", "e", "f"]);
    }

    #[test]
    fn a_message_whose_lower_end_was_first_seen_as_a_strip_is_not_left_out() {
        let time = chrono::NaiveTime::from_hms_opt(15, 35, 0);
        let lower = |height: f64, said: Option<&str>| {
            let mut row = part(271.0, height, false, said.unwrap_or("[photo]"));
            if let Entry::Piece { piece, .. } = &mut row.entry {
                piece.said = said.map(str::to_string);
                piece.time = time.filter(|_| said.is_some());
            }
            row
        };
        let mut upper = part(727.0, 1342.0, true, "long");
        if let Entry::Piece { piece, .. } = &mut upper.entry {
            piece.said = Some("long".to_string());
            piece.time = None;
        }
        let mut strip = Strip::default();
        strip.add(vec![lower(65.0, None)], 0.0);
        strip.sure = true;
        strip.add(vec![lower(1152.0, Some("long"))], 1087.0);
        strip.add(vec![upper], 1087.0);
        let (entries, _, loose) = strip.oldest_first_placed();
        assert_eq!((entries.len(), loose.len()), (1, 0));
    }

    #[test]
    fn short_rows_are_known_again_where_a_picture_moved_them_by_more_than_their_height() {
        let row = |top: f64, height: f64, minute: u32| {
            let words = format!("message {minute}");
            message(top, height, Sender::Me, &words, minute)
        };
        let mut strip = Strip::default();
        strip.add(
            vec![
                row(100.0, 60.0, 1),
                row(160.0, 200.0, 2),
                row(360.0, 60.0, 3),
                row(420.0, 60.0, 4),
                row(480.0, 60.0, 5),
            ],
            0.0,
        );
        // The list went 500; the picture of the second one came, and what is under it stands
        // 68 lower, more than a row of small letters is high.
        strip.sure = true;
        let (_, gained) = strip.add(
            vec![
                row(540.0, 60.0, 0),
                row(600.0, 60.0, 1),
                row(660.0, 268.0, 2),
                row(928.0, 60.0, 3),
                row(988.0, 60.0, 4),
                row(1048.0, 60.0, 5),
            ],
            500.0,
        );
        assert_eq!(gained, 1);
        // The same where one row alone tells of it, and the rest fits another distance.
        let mut strip = Strip::default();
        strip.add(vec![row(600.0, 110.0, 1)], 0.0);
        strip.sure = true;
        let (_, gained) = strip.add(vec![row(1400.0, 240.0, 1)], 868.0);
        assert_eq!(gained, 0);
    }

    #[test]
    fn a_part_of_a_message_that_cannot_be_kept_is_counted() {
        let mut strip = Strip::default();
        let mut now = vec![part(100.0, 250.0, true, "long")];
        now.extend(look(350.0, &["end"]));
        strip.add(now, 0.0);
        let (entries, _, loose) = strip.oldest_first_placed();
        assert_eq!((entries.len(), loose.len()), (1, 1));
    }

    /// Reads made-up chats off a list that does what LINE's was seen to do: rows change their
    /// height while others come into view, the way the device tells is off by a sign that
    /// went or by a few points, and people say the same thing twice within a minute. Gives
    /// how many messages there were, how many were lost, how many were too many, and how many
    /// were lost in chats said to be whole. `short`: many rows go on a screen (small letters),
    /// each lower than what a change moves it by.
    fn lively(chats: u64, tells: bool, cuts: bool, short: bool) -> (usize, usize, usize, usize) {
        const LIST: f64 = 1800.0;
        let mut sums = (0, 0, 0, 0);
        for chat in 1..=chats {
            let mut state = chat.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut random = move |below: u64| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) % below
            };
            let mut rows: Vec<(Entry, f64)> = Vec::new();
            let (mut minute, mut last) = (0, String::new());
            let (least, more) = if short { (70.0, 60) } else { (120.0, 300) };
            for at in 0..200 {
                let again = at > 0 && random(8) == 0;
                minute += if again { 0 } else { random(2) as u32 };
                let (text, height) = match random(10) {
                    0..6 if again => (last.clone(), least + random(more) as f64),
                    0..6 => (format!("message {at}"), least + random(more) as f64),
                    6..9 => ("[photo]".to_string(), 600.0),
                    _ => (format!("long {at}"), 2200.0 + random(900) as f64),
                };
                last.clone_from(&text);
                let sender = format!("sender {}", random(3));
                let time = chrono::NaiveTime::from_hms_opt(minute / 60, minute % 60, 0);
                rows.push((
                    Entry::Item(Item::Message {
                        sender: Sender::Named(sender),
                        text,
                        time: time.unwrap(),
                    }),
                    height,
                ));
            }
            let mut wanted: Vec<Entry> = rows.iter().map(|row| row.0.clone()).collect();
            let mut position = rows.iter().map(|row| row.1).sum::<f64>() - LIST;
            let mut strip = Strip::default();
            let (full, mut step) = ((LIST * 0.5).round(), (LIST * 0.5).round());
            let (mut asked, mut told, mut lost, mut still) = (0.0, 0.0, 0, 0);
            while still < 4 {
                let mut now = in_view(&rows, position, LIST);
                if !cuts {
                    // A list on a Mac tells every row in view as a whole.
                    let mut top = -position;
                    now.clear();
                    for (entry, height) in &rows {
                        if top + height > 0.0 && top < LIST {
                            now.push(Seen {
                                text: format!("{entry:?}"),
                                top,
                                height: *height,
                                entry: entry.clone(),
                            });
                        }
                        top += height;
                    }
                }
                let expected = if tells { told } else { asked };
                strip.sure = tells && strip.begun;
                let go = if strip.joins(&now, expected).is_none() && lost < 6 {
                    lost += 1;
                    step = (step / 2.0).max(LIST * 0.15);
                    asked = 0.0;
                    -LIST * 0.3
                } else {
                    lost = 0;
                    strip.add(now, expected);
                    told = 0.0;
                    step = (step * 1.5).min(full);
                    asked = step;
                    step
                };
                // The list goes a little less far than the finger, and not past its ends.
                let total: f64 = rows.iter().map(|row| row.1).sum();
                let to = position - (go * (0.9 + random(80) as f64 / 1000.0)).round();
                let to = to.clamp(0.0, total - LIST);
                let went = position - to;
                position = to;
                told += went;
                still = if position == 0.0 { still + 1 } else { 0 };
                if went == 0.0 {
                    continue;
                }
                if random(25) == 0 {
                    told += 136.0;
                }
                if random(4) == 0 {
                    told += random(13) as f64 - 6.0;
                }
                if random(7) == 0 {
                    let mut top = -position;
                    let shown: Vec<usize> = (0..rows.len())
                        .filter(|at| {
                            let from = top;
                            top += rows[*at].1;
                            top > 0.0 && from < LIST && rows[*at].1 < 1000.0
                        })
                        .collect();
                    if !shown.is_empty() {
                        let row = shown[random(shown.len() as u64) as usize];
                        let by = [-35.0, -31.0, 35.0, 77.0, 134.0][random(5) as usize];
                        rows[row].1 += by;
                        if random(2) == 0 {
                            position = (position + by).max(0.0);
                        }
                    }
                }
            }
            let mut gaps = strip.gaps;
            sums.0 += wanted.len();
            let (entries, _, loose) = strip.oldest_first_placed();
            gaps += loose.len();
            for entry in entries {
                match wanted.iter().position(|one| *one == entry) {
                    Some(at) => {
                        wanted.remove(at);
                    }
                    None => sums.2 += 1,
                }
            }
            sums.1 += wanted.len();
            sums.3 += if gaps == 0 { wanted.len() } else { 0 };
        }
        sums
    }

    #[test]
    fn nothing_is_lost_in_silence_on_a_list_whose_rows_change() {
        // An Android phone; one that does not tell how far the list went; a Mac.
        let kinds = [
            (true, true, false),
            (true, true, true),
            (false, true, false),
            (false, false, false),
        ];
        for (tells, cuts, short) in kinds {
            let (all, lost, twice, silent) = lively(150, tells, cuts, short);
            // Without the device's word nothing tells photos that read alike, or two looks at
            // the middle of a long message, apart: a known limit, held small.
            let (most_silent, most_twice) = match (tells, cuts) {
                (true, _) if short => (all / 10_000, all / 500),
                (true, _) => (0, all / 100),
                (false, true) => (all / 200, all / 25),
                (false, false) => (all / 2000, all / 50),
            };
            let what = format!(
                "told {tells}, cut {cuts}, short {short}: {lost} lost, {silent} silent, {twice} twice of {all}"
            );
            eprintln!("{what}");
            assert!(silent <= most_silent && twice <= most_twice, "{what}");
        }
    }

    #[test]
    fn a_message_under_the_floating_day_is_kept_once_it_is_seen() {
        let mut strip = Strip::default();
        (strip.read, strip.sure, strip.exact) = (true, true, true);
        let day = |top: f64| Seen {
            text: "2026.12.29".to_string(),
            top,
            height: 70.0,
            entry: Entry::Item(Item::Date(NaiveDate::from_ymd_opt(2026, 12, 29).unwrap())),
        };
        // The list has just moved: the day floats at 20, over a short message at 0.
        let mut first = vec![day(20.0)];
        first.push(message(115.0, 90.0, Sender::Unnamed, "below", 37));
        strip.add(first, 0.0);
        // 800 further up that message is in view, and stays so for one more look.
        let second = vec![
            message(685.0, 90.0, Sender::Unnamed, "above", 35),
            message(800.0, 90.0, Sender::Unnamed, "under", 36),
            message(915.0, 90.0, Sender::Unnamed, "below", 37),
        ];
        assert_eq!(strip.add(second, 800.0).1, 2);
        let third = vec![
            message(785.0, 90.0, Sender::Unnamed, "above", 35),
            message(900.0, 90.0, Sender::Unnamed, "under", 36),
            message(1015.0, 90.0, Sender::Unnamed, "below", 37),
        ];
        assert_eq!(strip.add(third, 100.0).1, 0);
        // Back to where the day floats over it: it is not taken out again.
        strip.add(vec![day(20.0)], -900.0);
        let texts: Vec<String> = strip
            .oldest_first()
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item(Item::Message { text, .. }) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["above", "under", "below"]);
    }

    #[test]
    fn a_photo_first_seen_by_its_foot_takes_the_name_seen_with_its_head() {
        // A photo 800 high. The first look has all of it but its foot under what lies over
        // the list: the foot is read as a message of its own, with the time and no name;
        // the day floating under the top of the list is read over it. A sticker follows.
        let named = |name: &str| Sender::Named(name.to_string());
        let mut strip = Strip::default();
        (strip.read, strip.sure, strip.exact) = (true, true, true);
        let mut first = look(100.0, &["2026.12.29"]);
        first.push(message(160.0, 40.0, Sender::Unnamed, "[photo]", 37));
        first.push(message(220.0, 300.0, Sender::Unnamed, "[sticker]", 37));
        strip.add(first, 0.0);
        // 700 further up all of the photo is in view, under the face and name of its
        // sender, and over it a message of somebody else.
        let second = vec![
            message(20.0, 60.0, named("甲"), "before", 30),
            message(100.0, 800.0, named("乙"), "[photo]", 37),
        ];
        assert_eq!(strip.add(second, 700.0).1, 1);
        let senders: Vec<(Sender, String)> = strip
            .oldest_first()
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item(Item::Message { sender, text, .. }) => Some((sender, text)),
                _ => None,
            })
            .collect();
        assert_eq!(
            senders,
            [
                (named("甲"), "before".to_string()),
                (named("乙"), "[photo]".to_string()),
                (Sender::Unnamed, "[sticker]".to_string()),
            ]
        );
        // Another message in the room of a known one does not take its place: not one
        // with other words, nor one sent at another time.
        let mut strip = Strip::default();
        (strip.read, strip.sure, strip.exact) = (true, true, true);
        strip.add(
            vec![message(160.0, 40.0, Sender::Unnamed, "[photo]", 37)],
            0.0,
        );
        strip.add(vec![message(100.0, 110.0, named("乙"), "words", 37)], 0.0);
        strip.add(vec![message(100.0, 110.0, named("乙"), "[photo]", 38)], 0.0);
        assert!(matches!(
            &strip.rows[..],
            [Placed {
                entry: Entry::Item(Item::Message {
                    sender: Sender::Unnamed,
                    ..
                }),
                ..
            }]
        ));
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
            (lines[0].time.as_deref(), lines[0].sender.as_deref()),
            (Some("09:05"), Some("Alice"))
        );
        assert_eq!(
            (lines[1].time.as_deref(), lines[1].sender.as_deref()),
            (None, None)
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
            .map(|l| (l.date.to_string(), l.sender.as_deref().unwrap_or("?")))
            .collect();
        assert_eq!(
            got,
            [
                ("2025-12-30".to_string(), "Bob"),
                ("2025-12-30".to_string(), "Bob"),
                ("2026-01-02".to_string(), ""),
                // Bob wrote here too: the chat is not named after the one other person.
                ("2026-01-02".to_string(), "?"),
            ]
        );
    }

    #[test]
    fn a_message_read_without_a_time_takes_the_time_that_follows_and_none_is_made_up() {
        let day = |d| Entry::Item(Item::Date(NaiveDate::from_ymd_opt(2026, 3, d).unwrap()));
        let said = |text: &str, h| {
            Entry::Item(Item::Message {
                sender: Sender::Me,
                text: text.into(),
                time: chrono::NaiveTime::from_hms_opt(h, 30, 0).unwrap(),
            })
        };
        let untimed = |text: &str| {
            Entry::Item(Item::Untimed {
                sender: Sender::Named("Bob".into()),
                text: text.into(),
            })
        };
        let entries = vec![
            day(1),
            said("one", 9),
            // Two of the minute of the message after them, which alone shows the time.
            untimed("two"),
            untimed("three"),
            said("four", 11),
            // The last of its day: nothing follows, it keeps the time before it.
            untimed("five"),
            // A day of which no time was read at all.
            day(2),
            untimed("six"),
            day(3),
            said("seven", 8),
            // And the same at the very end.
            day(4),
            untimed("eight"),
        ];
        let today = NaiveDate::from_ymd_opt(2026, 3, 9).unwrap();
        let lines = to_lines(entries, None, today, "Bob");
        let got: Vec<(u32, &str, Option<&str>, &str)> = lines
            .iter()
            .map(|l| {
                use chrono::Datelike;
                (
                    l.date.day(),
                    l.time.as_deref().unwrap_or("none"),
                    l.sender.as_deref(),
                    l.text.as_str(),
                )
            })
            .collect();
        let unread = crate::sight::UNREAD;
        assert_eq!(
            got,
            [
                (1, "09:30", Some(""), "one"),
                (1, "11:30", Some("Bob"), "two"),
                (1, "11:30", Some("Bob"), "three"),
                (1, "11:30", Some(""), "four"),
                (1, "11:30", Some("Bob"), "five"),
                (2, "none", None, unread),
                (3, "08:30", Some(""), "seven"),
                (4, "none", None, unread),
            ]
        );
    }

    #[test]
    fn messages_over_the_first_day_are_counted() {
        let day = Entry::Item(Item::Date(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap()));
        let said = || {
            Entry::Item(Item::Message {
                sender: Sender::Me,
                text: "one".into(),
                time: chrono::NaiveTime::from_hms_opt(9, 30, 0).unwrap(),
            })
        };
        let untimed = Entry::Item(Item::Untimed {
            sender: Sender::Me,
            text: "two".into(),
        });
        let notice = Entry::Item(Item::Notice("somebody joined".into()));
        assert_eq!(undated(&[day.clone(), said(), said()]), 0);
        assert_eq!(undated(&[notice.clone(), day.clone(), said()]), 0);
        assert_eq!(undated(&[said(), notice, untimed, day, said()]), 2);
    }

    #[test]
    fn the_member_count_is_not_part_of_the_title() {
        assert_eq!(strip_member_count("讀書會, 12人"), "讀書會");
        assert_eq!(strip_member_count("Open chat, 7,819"), "Open chat");
        assert_eq!(strip_member_count("Alice"), "Alice");
    }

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

    /// A made-up chat in a list of 600 points, forty messages of 60, which can end on the way.
    struct Fake {
        at: f64,
        rows: Vec<String>,
        looks: usize,
        breaks_at: usize,
        gone_at: usize,
        scrolls_elsewhere: std::rc::Rc<std::cell::Cell<usize>>,
    }

    /// The same chat asked beside its screen: whether it is in front, and LINE's memory.
    struct FakeBeside {
        front: std::rc::Rc<std::cell::Cell<bool>>,
        used: Vec<u64>,
    }

    impl Beside for FakeBeside {
        fn memory(&mut self) -> Option<Memory> {
            let used = if self.used.len() > 1 {
                self.used.remove(0)
            } else {
                *self.used.first()?
            };
            Some(Memory { used, limit: 100 })
        }
        fn chat_in_front(&mut self) -> Option<bool> {
            Some(self.front.get())
        }
    }

    fn made(role: Role, id: &str, value: &str, frame: Frame, children: Vec<Node>) -> Node {
        Node {
            role,
            native_role: format!("x#{id}"),
            label: String::new(),
            value: value.to_string(),
            frame,
            handle: 0,
            children,
        }
    }

    const LIST: Frame = Frame {
        x: 0.0,
        y: 100.0,
        width: 400.0,
        height: 600.0,
    };

    impl Screen for Fake {
        fn read(&mut self) -> Result<Node> {
            let title = made(Role::Text, "header_title", "Alice", LIST, vec![]);
            let list = made(Role::List, "chathistory_message_list", "", LIST, vec![]);
            Ok(made(Role::Window, "", "", LIST, vec![title, list]))
        }
        fn rows_in_view(&mut self, _list: Frame) -> Result<Vec<Node>> {
            self.looks += 1;
            if self.looks == self.breaks_at {
                anyhow::bail!("the device is gone");
            }
            if self.gone_at > 0 && self.looks >= self.gone_at {
                return Ok(Vec::new());
            }
            let end = LIST.bottom() + self.at;
            let count = self.rows.len() as f64;
            Ok(self
                .rows
                .iter()
                .enumerate()
                .map(|(row, text)| {
                    let frame = Frame {
                        x: 0.0,
                        y: end - (count - row as f64) * 60.0,
                        width: 400.0,
                        height: 60.0,
                    };
                    let words = made(Role::Text, "", text, frame, vec![]);
                    made(Role::Row, "", "", frame, vec![words])
                })
                .filter(|row| row.frame.y >= LIST.y && row.frame.bottom() <= LIST.bottom())
                .collect())
        }
        fn press(&mut self, _handle: usize) -> Result<()> {
            Ok(())
        }
        fn scroll(&mut self, _list: Frame, distance: f64) -> Result<bool> {
            if self.gone_at > 0 && self.looks >= self.gone_at {
                self.scrolls_elsewhere.set(self.scrolls_elsewhere.get() + 1);
            }
            let most = self.rows.len() as f64 * 60.0 - LIST.height;
            self.at = (self.at + distance).clamp(0.0, most);
            Ok(true)
        }
        fn waits_for_rest(&self) -> bool {
            true
        }
        fn today(&self) -> NaiveDate {
            NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()
        }
        fn describe(&self) -> String {
            "made up".to_string()
        }
    }

    /// Reads the made-up chat; `front` and `used` are what is told beside the screen.
    fn read_fake(
        breaks_at: usize,
        gone_at: usize,
        used: Vec<u64>,
        options: Options,
        stop: bool,
    ) -> (Transcript, bool, usize) {
        let mut rows = Vec::new();
        for day in 27..31 {
            rows.push(format!("2026年12月{day}日"));
            rows.extend((0..10).map(|n| format!("Alice, {day} {n}, 上午 9:{n:02}")));
        }
        let elsewhere = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut screen = Fake {
            at: 0.0,
            rows,
            looks: 0,
            breaks_at,
            gone_at,
            scrolls_elsewhere: elsewhere.clone(),
        };
        let front = std::rc::Rc::new(std::cell::Cell::new(gone_at == 0));
        let control = Arc::new(Control::default());
        if stop {
            control.want_stop();
        }
        let mut reader = Reader::new(&mut screen, "line-android", options, control)
            .beside(Box::new(FakeBeside { front, used }));
        let transcript = reader.read_open_chat().unwrap();
        let trouble = reader.trouble().is_some();
        drop(reader);
        (transcript, trouble, elsewhere.get())
    }

    #[test]
    fn a_reading_says_what_ended_it_in_both_files() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let since = Options {
            since: Some(day),
            limit: None,
            ..Options::default()
        };
        let none = Options::default;
        let short = Options {
            since: None,
            limit: Some(Duration::ZERO),
            ..Options::default()
        };
        for (ended, (transcript, trouble, elsewhere)) in [
            (Ended::Beginning, read_fake(0, 0, vec![10], none(), false)),
            (Ended::Since, read_fake(0, 0, vec![10], since, false)),
            (Ended::Time, read_fake(0, 0, vec![10], short, false)),
            (Ended::Stopped, read_fake(0, 0, vec![10], none(), true)),
            (Ended::Memory, read_fake(0, 0, vec![71], none(), false)),
            (Ended::Left, read_fake(0, 5, vec![10], none(), false)),
            (Ended::Failed, read_fake(5, 0, vec![10], none(), false)),
        ] {
            assert_eq!(transcript.ended, ended);
            let whole = ended == Ended::Beginning;
            assert_eq!(transcript.reached_start, whole, "{ended:?}");
            assert_eq!(trouble, ended == Ended::Failed, "{ended:?}");
            assert_eq!(elsewhere, 0, "nothing else is moved: {ended:?}");
            // What was read is there, up to the newest.
            let last = transcript.lines.last().map(|line| line.text.as_str());
            if !transcript.lines.is_empty() {
                assert_eq!(last, Some("30 9"), "{ended:?}");
            }
            if matches!(ended, Ended::Left | Ended::Failed) {
                assert!(!transcript.lines.is_empty(), "{ended:?}");
            }
            let text = as_export(&transcript, "me");
            let second = text.lines().nth(1).unwrap_or_default();
            assert_eq!(second.is_empty(), whole, "{ended:?}: {second}");
            assert_eq!(second.starts_with("不完整"), !whole);
            let first = transcript.lines.first().map(|line| line.date);
            assert_eq!(transcript.read_back_to, first.filter(|_| !whole));
            if let Some(day) = first.filter(|_| !whole) {
                assert!(second.contains(&format!("只往回讀到 {day}")), "{second}");
                assert!(second.contains(&format!("read back to {day}")), "{second}");
            }
        }
    }

    #[test]
    fn of_a_computer_it_is_never_said_that_the_chat_is_whole() {
        for source in ["line-windows", "line-mac"] {
            assert_eq!(Ended::Beginning.of(source), Ended::ThisComputer);
            assert_eq!(Ended::Time.of(source), Ended::Time);
        }
        assert_eq!(Ended::Beginning.of("line-android"), Ended::Beginning);
        let (mut transcript, ..) = read_fake(0, 0, vec![10], Options::default(), false);
        transcript.ended = transcript.ended.of("line-windows");
        transcript.read_back_to = back_to(transcript.ended, &transcript.lines);
        let first = transcript.lines[0].date;
        let said = note(&transcript).unwrap();
        assert!(
            said.starts_with(&format!("可能不完整：只往回讀到 {first}")),
            "{said}"
        );
        assert!(
            said.contains(&format!("Maybe incomplete: read back to {first}")),
            "{said}"
        );
        assert!(
            said.contains("LINE on this computer has nothing older"),
            "{said}"
        );
        // Where two looks could not be joined as well, it is not whole for certain.
        transcript.gaps = 1;
        assert!(note(&transcript).unwrap().starts_with("不完整"));
        let json = serde_json::to_value(&transcript).unwrap();
        assert_eq!(json["ended"], "this_computer");
    }

    #[test]
    fn a_figure_over_the_mark_that_goes_down_again_ends_nothing() {
        let (transcript, ..) = read_fake(0, 0, vec![90, 20], Options::default(), false);
        assert_eq!(transcript.ended, Ended::Beginning);
        let json = serde_json::to_value(&transcript).unwrap();
        assert_eq!(json["ended"], "beginning");
        assert!(json.get("read_back_to").is_none());
    }
}

#[cfg(test)]
mod whole_tests;
