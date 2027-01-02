//! The albums and the notes of a chat, read from the window LINE shows them in.
//!
//! LINE tells an album by the title of the window that shows one of its items, `name(3/52)`:
//! its name in LINE's own words, and how many items it has. So each item is opened and saved,
//! one after the other, and an album counts as read whole only when the last one was reached
//! and none was left out on the way.
//!
//! Of a note LINE tells nothing but how high it is. Its author, its text and its comments are
//! read from pictures, and with mistakes: small drawings in a text are lost. Nothing is touched
//! that would write, like, share or delete; a comment field that opens along with the comments
//! gets no key.

use crate::ocr::TextLine;
use crate::ui::Frame;
use anyhow::{Result, bail};
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone as _};
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

/// What the title of a window tells that shows one item of several: `name(3/52)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    pub name: String,
    pub at: usize,
    pub of: usize,
}

impl Counted {
    pub fn told(title: &str) -> Option<Self> {
        let (name, rest) = title.trim_end().strip_suffix(')')?.rsplit_once('(')?;
        let (at, of) = rest.split_once('/')?;
        let (at, of) = (at.trim().parse().ok()?, of.trim().parse().ok()?);
        (at >= 1 && at <= of).then(|| Self {
            name: name.trim().to_string(),
            at,
            of,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Albums,
    Notes,
}

/// Something in a note that is no text: its photos, or the card of a link, which would open a
/// browser and is never clicked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    pub frame: Frame,
    pub photos: bool,
}

/// What the window shows of the notes. Places are counted from its upper left corner.
#[derive(Debug, Clone, Default)]
pub struct View {
    /// From where to where it is the list of notes, with nothing lying over it.
    pub top: f64,
    pub bottom: f64,
    pub lines: Vec<TextLine>,
    pub blocks: Vec<Block>,
    /// Where the fields to write a comment are, as far as they are told by their button.
    pub fields: Vec<Frame>,
}

/// The button under a note that shows its comments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CommentButton {
    pub x: f64,
    pub y: f64,
    /// A number worked out from how the count beside it looks.
    pub count: u64,
}

/// The window with the albums and the notes of one chat.
pub trait Shelf {
    /// Open it for the chat on screen; `false` where the chat has none.
    fn open(&mut self, title: &str) -> Result<bool>;
    /// Put everything away that was opened.
    fn close(&mut self) -> Result<()>;
    fn show(&mut self, tab: Tab) -> Result<()>;
    /// The list of albums and its rows, as far as they are told.
    fn albums(&mut self) -> Result<(Frame, Vec<Frame>)>;
    fn look(&mut self) -> Result<View>;
    /// Go further down, or up for less than nothing. How far it went; `None` if it cannot be
    /// told.
    fn turn(&mut self, down: f64) -> Result<Option<f64>>;
    fn click(&mut self, x: f64, y: f64) -> Result<()>;
    /// The button for the comments of the note whose date stands at this height in the last
    /// look; `None` where it has no comments.
    fn comments_at(&mut self, date: f64) -> Option<CommentButton>;
    /// The item that is shown in a window of its own.
    fn item(&mut self) -> Option<Counted>;
    fn step(&mut self, forward: bool) -> Result<bool>;
    /// Save the item that is shown. `None` where LINE offers no way that is certain.
    fn save(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>>;
    fn close_item(&mut self) -> Result<()>;
    /// Whether comments may be opened: the field to write one has the keyboard then.
    fn opens_comments(&self) -> bool;
    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

pub const FORMAT: &str = "glb-line-keepsakes/1";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AlbumFound {
    pub name: String,
    /// How many items LINE says it has.
    pub told: usize,
    /// Whether `files` is all it has: what is not among them is gone from LINE.
    pub all: bool,
    /// Names of files in the folder of the transcripts.
    pub files: Vec<String>,
    /// Written down by whoever stores it, and told to the next run.
    pub mark: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CommentFound {
    pub author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<FixedOffset>>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteFound {
    pub author: String,
    pub at: DateTime<FixedOffset>,
    pub text: String,
    pub files: Vec<String>,
    pub comments: Vec<CommentFound>,
    pub mark: String,
}

/// What is handed over, as soon as it is there.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    Album(AlbumFound),
    Notes {
        notes: Vec<NoteFound>,
        /// Written down with them: the chat was gone through.
        mark: Option<String>,
    },
}

/// What earlier runs have read and a backup has stored.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// Of an album of a chat: how many items it had, how many of them were saved from the first
    /// on, and whether that was all.
    albums: BTreeMap<(String, String), (usize, usize, bool)>,
    notes: BTreeSet<String>,
    chats: BTreeSet<String>,
}

impl Seen {
    pub fn read(marks: &str) -> Self {
        let mut seen = Self::default();
        for line in marks.lines() {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["album", chat, album, of, done, whole] => {
                    if let (Ok(of), Ok(done)) = (of.parse(), done.parse()) {
                        let key = (chat.to_string(), album.to_string());
                        seen.albums.insert(key, (of, done, whole == "1"));
                    }
                }
                ["note", ..] => {
                    seen.notes.insert(line.to_string());
                }
                ["shelf", chat] => {
                    seen.chats.insert(chat.to_string());
                }
                _ => {}
            }
        }
        seen
    }

    /// Whether the albums and notes of a chat were all gone through once.
    pub fn has(&self, title: &str) -> bool {
        self.chats.contains(&number(&[title]))
    }
}

/// A number worked out from texts, the same in every run.
fn number(of: &[&str]) -> String {
    let mut sum: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in of.iter().flat_map(|text| text.bytes().chain([0x1f])) {
        sum = (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{sum:016x}")
}

/// What one run reads of one chat.
pub struct Reading<'a> {
    pub shelf: &'a mut dyn Shelf,
    /// The title of the chat as its window has it, and as the list of chats has it, which the
    /// marks go by.
    pub title: String,
    pub key: String,
    pub folder: PathBuf,
    /// The names of the files begin with this.
    pub prefix: String,
    pub seen: &'a Seen,
    /// How many items may still be saved in this run.
    pub left: &'a mut usize,
    pub zone: FixedOffset,
    /// Whether to end here.
    pub stop: &'a dyn Fn() -> bool,
    pub saved: usize,
}

/// So many items in a row that could not be saved: it is not the items.
const FAILED_ITEMS: usize = 3;
/// Where the first photo of an album is in its row.
const FIRST_PHOTO: f64 = 81.0;
/// The single row that says there is no album is lower than that of an album.
const LOWEST_ALBUM: f64 = 300.0;

impl Reading<'_> {
    /// Read both and hand over what is new. Whatever happens, the window is closed again.
    pub fn read(&mut self, sink: &mut dyn FnMut(Found) -> Result<()>) -> Result<()> {
        let chat = format!("shelf\t{}", number(&[&self.key]));
        let done = match self.shelf.open(&self.title) {
            Ok(false) => Ok(true),
            Ok(true) => {
                // The notes first: they are few, and an album can take all a run may save. What
                // one of them failed of does not keep the other from being read.
                let notes = self.notes(sink);
                let _ = self.shelf.close_item();
                self.albums(sink)
                    .and_then(|albums| notes.map(|notes| albums && notes))
            }
            Err(error) => Err(error),
        };
        let closed = self.shelf.close();
        if done? && !(self.stop)() {
            sink(Found::Notes {
                notes: Vec::new(),
                mark: Some(chat),
            })?;
        }
        closed
    }

    fn over(&self) -> bool {
        *self.left == 0 || (self.stop)()
    }

    /// `true` if every album was gone through.
    fn albums(&mut self, sink: &mut dyn FnMut(Found) -> Result<()>) -> Result<bool> {
        self.shelf.show(Tab::Albums)?;
        let (mut names, mut whole) = (BTreeMap::<String, usize>::new(), true);
        let mut stood = 0;
        for _ in 0..500 {
            let (list, rows) = self.shelf.albums()?;
            if rows.len() <= 1 && rows.iter().all(|row| row.height < LOWEST_ALBUM) {
                return Ok(whole);
            }
            // Where the photos of a row are in view, high enough above the button that makes an
            // album.
            let place = |row: &Frame| {
                let (from, to) = (row.y.max(list.y) + 24.0, row.y + row.height - 110.0);
                (from < to && from < list.bottom() - 120.0).then_some(from)
            };
            let now: Vec<(Frame, f64)> = rows
                .iter()
                .filter(|row| row.height >= LOWEST_ALBUM)
                .filter_map(|row| Some((*row, place(row)?)))
                .collect();
            let mut news = false;
            for (_, y) in &now {
                if self.over() {
                    return Ok(false);
                }
                self.shelf.click(FIRST_PHOTO, *y)?;
                let Some(first) = self.item_comes() else {
                    // An album without items, or one LINE does not show.
                    whole = false;
                    continue;
                };
                let times = names.entry(first.name.clone()).or_default();
                *times += 1;
                if *times == 1 {
                    news = true;
                    whole &= self.album(first, sink)?;
                }
                self.shelf.close_item()?;
            }
            let Some((last, _)) = now.last() else {
                bail!("the albums of a chat are not in view");
            };
            // The next one comes to the top.
            let moved = self.shelf.turn((last.bottom() - list.y).max(40.0))?;
            if !news && moved.is_none_or(|moved| moved < 1.0) {
                stood += 1;
            } else {
                stood = 0;
            }
            if stood >= 2 || (!news && moved.is_some_and(|moved| moved < 1.0)) {
                return Ok(whole);
            }
        }
        Ok(false)
    }

    fn item_comes(&mut self) -> Option<Counted> {
        for _ in 0..30 {
            if let Some(item) = self.shelf.item() {
                return Some(item);
            }
            self.shelf.wait(Duration::from_millis(200));
        }
        None
    }

    /// Save the items of the album whose first one is shown, or those an earlier run did not
    /// come to. `true` if none are left.
    fn album(&mut self, first: Counted, sink: &mut dyn FnMut(Found) -> Result<()>) -> Result<bool> {
        let key = (number(&[&self.key]), number(&[&first.name]));
        let (before, done, was_whole) = self.seen.albums.get(&key).copied().unwrap_or_default();
        if first.at != 1 {
            return Ok(false);
        }
        // (Gone through, though LINE offered no certain way to save some of it: that is as it was.)
        if before == first.of && (was_whole || done == first.of) {
            return Ok(true);
        }
        // (The newest item is the first: only where none came may the rest be read alone.)
        let begun = if before == first.of && done < first.of {
            done
        } else {
            0
        };
        if !self.go_to(begun + 1)? {
            return Ok(false);
        }
        let run = self.items(first.of, begun)?;
        let reached = run.reached;
        let through = reached == first.of && run.failed == 0;
        let whole = through && run.unsure == 0;
        // Fewer than before may be all there is, or all LINE has fetched: told twice, it is so.
        let fewer = before > first.of;
        let mark = format!(
            "album\t{}\t{}\t{}\t{}\t{}",
            key.0,
            key.1,
            first.of,
            match run.failed {
                _ if fewer => 0,
                0 => reached,
                _ => begun,
            },
            u8::from(whole && !fewer)
        );
        sink(Found::Album(AlbumFound {
            name: first.name,
            told: first.of,
            all: whole && begun == 0 && !fewer,
            files: run.files,
            mark,
        }))?;
        Ok(through && !fewer)
    }

    /// Show a certain item, by what the window says: a click may be missed, or come late.
    fn go_to(&mut self, at: usize) -> Result<bool> {
        let mut last = None;
        for _ in 0..at + 20 {
            // (While its window is moved out of sight it is not found for a moment.)
            let Some(now) = self.item_comes() else {
                break;
            };
            if now.at == at {
                return Ok(true);
            }
            last = Some((now.at, now.of));
            if !self.shelf.step(now.at < at)? {
                break;
            }
        }
        eprintln!("LINE did not go on to item {at} of an album or a note, it shows {last:?}");
        Ok(false)
    }

    /// Save the item that is shown and those after it, `of` in all.
    fn items(&mut self, of: usize, begun: usize) -> Result<Items> {
        let mut run = Items {
            reached: begun,
            ..Items::default()
        };
        let mut failed = 0;
        while let Some(now) = self.shelf.item() {
            // Another number of items means another album, or that it is being changed.
            if now.of != of || now.at != run.reached + 1 || self.over() {
                break;
            }
            let name = format!("{}-{:04}", self.prefix, self.saved + 1);
            match self.shelf.save(&self.folder, &name) {
                Ok(Some(file)) => {
                    self.saved += 1;
                    *self.left -= 1;
                    failed = 0;
                    let file = file.file_name().unwrap_or_default();
                    run.files.push(file.to_string_lossy().to_string());
                }
                Ok(None) => run.unsure += 1,
                Err(error) => {
                    eprintln!("an item was not saved: {error:#}");
                    failed += 1;
                    run.failed += 1;
                }
            }
            run.reached += 1;
            if failed >= FAILED_ITEMS || now.at == of {
                break;
            }
            // What was saved up to here is kept, whatever becomes of the rest.
            match self.go_to(run.reached + 1) {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    eprintln!("the rest of an album or a note was not read: {error:#}");
                    break;
                }
            }
        }
        Ok(run)
    }
}

#[derive(Debug, Default)]
struct Items {
    files: Vec<String>,
    /// How many were gone through, those an earlier run saved among them.
    reached: usize,
    /// How many LINE did not save, and for how many no button to save them was certain.
    failed: usize,
    unsure: usize,
}

static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(\d{4})\s*[./-]\s*(\d{1,2})\s*[./-]\s*(\d{1,2})\.?\s*(上午|下午|午前|午後|AM|PM|am|pm)?\s*(\d{1,2})\s*[:：]\s*(\d{2})\s*(AM|PM|am|pm)?$",
    )
    .expect("a pattern")
});

/// The day and time under a note or a comment.
fn date_of(text: &str, zone: FixedOffset) -> Option<DateTime<FixedOffset>> {
    let found = DATE.captures(text.trim())?;
    let number = |at: usize| found.get(at)?.as_str().parse::<u32>().ok();
    let half = found.get(4).or(found.get(7)).map(|half| half.as_str());
    let hour = number(5)?;
    let hour = match half {
        Some("下午" | "午後" | "PM" | "pm") => hour % 12 + 12,
        Some(_) => hour % 12,
        None => hour,
    };
    let day = NaiveDate::from_ymd_opt(number(1)? as i32, number(2)?, number(3)?)?;
    zone.from_local_datetime(&day.and_hms_opt(hour, number(6)?, 0)?)
        .single()
}

/// The words at the end of a text that is not shown whole.
const MORE: [&str; 4] = ["顯示更多", "See more", "もっと見る", "ดูเพิ่มเติม"];
/// What stands in the field to write a comment, and on the button beside it.
const WRITE: [&str; 7] = [
    "請寫下您的留言",
    "貼文",
    "Write a comment",
    "Post",
    "コメントを入力",
    "投稿",
    "โพสต์",
];

/// Where the texts of a note begin, those beside a picture of a person, and where the list ends.
const OF_NOTE: f64 = 30.0;
const OF_PERSON: std::ops::Range<f64> = 44.0..66.0;
const EDGE: f64 = 311.0;

fn is_more(text: &str) -> bool {
    MORE.iter().any(|more| text.trim_end().ends_with(more))
}

fn is_field(line: &TextLine) -> bool {
    let text = line.text.trim();
    // (Left of where comments begin, or the button right of them.)
    (line.frame.x < 40.0 || line.frame.x > 250.0)
        && WRITE.iter().any(|word| text.contains(word))
        && text.chars().count() < 24
}

/// The lines of a text put together: a line that only went on below is one with the one before.
fn text_of(lines: &[TextLine]) -> String {
    let mut text = String::new();
    for (at, line) in lines.iter().enumerate() {
        let now = line.text.trim();
        if at == 0 {
            text.push_str(now);
            continue;
        }
        let last = &lines[at - 1];
        let pitch = line.frame.y - last.frame.y;
        let height = last.frame.height.max(line.frame.height).max(1.0);
        let wide = |text: &str| -> f64 {
            let letters = text.chars().map(|c| if c.is_ascii() { 0.55 } else { 1.0 });
            letters.sum::<f64>() * 14.0
        };
        // The first word of this line, or its first letter where words are not parted.
        let first = match now.chars().next() {
            Some(c) if c.is_ascii() => now
                .split(|c: char| c.is_whitespace() || !c.is_ascii())
                .next()
                .unwrap_or_default()
                .to_string(),
            Some(c) => c.to_string(),
            None => String::new(),
        };
        if pitch > height * 1.9 {
            // So many lines are empty between them.
            let empty = ((pitch / 17.0).round() as usize).clamp(2, 6) - 1;
            text.push_str(&"\n".repeat(empty + 1));
        } else if last.frame.x + last.frame.width + wide(&first) > EDGE
            // (An address begins a line of its own.)
            && !now.starts_with("http")
        {
            let latin = |c: Option<char>| c.is_some_and(|c| c.is_ascii_graphic());
            let in_address = (last.text.split_whitespace().last())
                .is_some_and(|word| word.contains("://") || word.starts_with("www."));
            if latin(text.chars().last()) && latin(now.chars().next()) && !in_address {
                text.push(' ');
            }
        } else {
            text.push('\n');
        }
        text.push_str(now);
    }
    text
}

/// The comments in what stands between the date of a note and the field to write one.
fn comments_of(lines: &[TextLine], zone: FixedOffset) -> Vec<CommentFound> {
    let mut found = Vec::new();
    let mut open: Vec<TextLine> = Vec::new();
    for line in lines {
        // (What is written in a small photo of a comment is no text of it.)
        if line.frame.height < 9.0 {
            continue;
        }
        let Some(at) = date_of(&line.text, zone) else {
            open.push(line.clone());
            continue;
        };
        let said = std::mem::take(&mut open);
        if let Some((author, text)) = said.split_first() {
            found.push(CommentFound {
                author: author.text.trim().to_string(),
                at: Some(at),
                text: text_of(text),
            });
        }
    }
    found
}

/// The notes as they were seen so far, in one long list: its places do not change while it
/// moves through the window.
#[derive(Default)]
struct Roll {
    /// Where the upper edge of the window is in it.
    at: f64,
    lines: Vec<TextLine>,
    blocks: Vec<Block>,
    fields: Vec<Frame>,
}

impl Roll {
    fn take(&mut self, view: &View) {
        for line in &view.lines {
            let middle = line.frame.y + line.frame.height / 2.0;
            if line.frame.y < view.top || line.frame.bottom() > view.bottom {
                continue;
            }
            let mut line = line.clone();
            line.frame.y += self.at;
            let same = |one: &TextLine| {
                (one.frame.y + one.frame.height / 2.0 - middle - self.at).abs() < 5.0
                    && one.frame.x < line.frame.x + line.frame.width
                    && line.frame.x < one.frame.x + one.frame.width
            };
            if !self.lines.iter().any(same) {
                self.lines.push(line);
            }
        }
        for block in &view.blocks {
            let mut block = *block;
            block.frame.y += self.at;
            let known = self.blocks.iter_mut().find(|one| {
                one.frame.y <= block.frame.bottom() && block.frame.y <= one.frame.bottom()
            });
            match known {
                Some(one) => {
                    let end = one.frame.bottom().max(block.frame.bottom());
                    one.frame.y = one.frame.y.min(block.frame.y);
                    one.frame.height = end - one.frame.y;
                    one.photos |= block.photos;
                }
                None => self.blocks.push(block),
            }
        }
        for field in &view.fields {
            let y = field.y + self.at;
            if !self.fields.iter().any(|one| (one.y - y).abs() < 20.0) {
                self.fields.push(Frame { y, ..*field });
            }
        }
        self.lines.sort_by(|a, b| a.frame.y.total_cmp(&b.frame.y));
    }

    /// Something was unfolded: what was seen from there on stands elsewhere now.
    fn forget_from(&mut self, y: f64) {
        self.lines.retain(|line| line.frame.y < y);
        self.blocks.retain(|block| block.frame.y < y);
        self.fields.retain(|field| field.y < y);
    }

    /// Where the window is, by the lines that are known from before.
    fn settle(&mut self, view: &View) {
        let mut ways: BTreeMap<i64, usize> = BTreeMap::new();
        for line in &view.lines {
            for known in self.lines.iter().filter(|known| {
                known.text == line.text
                    && known.text.chars().count() > 3
                    && (known.frame.x - line.frame.x).abs() < 3.0
            }) {
                let way = (known.frame.y - line.frame.y).round() as i64;
                *ways.entry(way).or_default() += 1;
            }
        }
        // (Of several that are told as often, the one nearest to where it was.)
        let best = ways
            .into_iter()
            .max_by_key(|(way, times)| (*times, -(*way - self.at.round() as i64).abs()));
        if let Some((way, _)) = best {
            self.at = way as f64;
        }
    }

    /// The lines between two heights that are in no photo and no card.
    fn between(&self, from: f64, to: f64) -> Vec<TextLine> {
        let middle = |line: &TextLine| line.frame.y + line.frame.height / 2.0;
        let covered = |line: &TextLine| {
            (self.blocks.iter()).any(|block| {
                middle(line) > block.frame.y - 1.0 && middle(line) < block.frame.bottom() + 1.0
            })
        };
        (self.lines.iter())
            .filter(|line| line.frame.y > from && line.frame.y < to && !covered(line))
            .cloned()
            .collect()
    }
}

/// How high the row of buttons over the date of a note is.
const BUTTONS: f64 = 36.0;

impl Reading<'_> {
    /// `true` if the notes were gone through to their end.
    fn notes(&mut self, sink: &mut dyn FnMut(Found) -> Result<()>) -> Result<bool> {
        self.shelf.show(Tab::Notes)?;
        let mut roll = Roll::default();
        let mut whole = true;
        // Up to here everything was taken.
        let mut done = f64::MIN;
        let mut tried: Vec<f64> = Vec::new();
        let mut unfolded: Option<(NoteFound, f64)> = None;
        let (mut stood, mut anew) = (0, false);
        for _ in 0..2000 {
            if (self.stop)() {
                return Ok(false);
            }
            let view = self.shelf.look()?;
            if std::mem::take(&mut anew) {
                roll.settle(&view);
            }
            // A text that is not shown whole is unfolded first: at its end, where no link is.
            let cut = view.lines.iter().find(|line| {
                line.frame.x < OF_NOTE
                    && is_more(&line.text)
                    && line.frame.y > view.top
                    && line.frame.bottom() < view.bottom
                    && !(tried.iter()).any(|y| (y - line.frame.y - roll.at).abs() < 6.0)
            });
            if let Some(cut) = cut {
                let y = cut.frame.y + roll.at;
                let (x, middle) = (
                    cut.frame.x + cut.frame.width - 18.0,
                    cut.frame.y + cut.frame.height / 2.0,
                );
                tried.push(y);
                // What stands above it tells where the window is afterwards.
                roll.take(&view);
                roll.forget_from(y - 3.0);
                self.shelf.click(x, middle)?;
                self.shelf.wait(Duration::from_millis(900));
                anew = true;
                continue;
            }
            roll.take(&view);
            if let Some((note, from)) = unfolded.take() {
                let after = roll.between(from, f64::MAX);
                // They end at the field to write one. Where that was not told, the next note
                // ends them: a date where only notes have one.
                let field = (after
                    .iter()
                    .find(|line| is_field(line))
                    .map(|line| line.frame))
                .into_iter()
                .chain(roll.fields.iter().filter(|field| field.y > from).copied())
                .min_by(|a, b| a.y.total_cmp(&b.y));
                let next = after.iter().find(|line| {
                    line.frame.x < OF_NOTE && date_of(&line.text, self.zone).is_some()
                });
                let next = next.map_or(f64::MAX, |line| line.frame.y);
                let end = match field.filter(|field| field.y < next) {
                    Some(field) => Some((field.y - 3.0, field.bottom() + 6.0)),
                    None if next < f64::MAX => (after.iter())
                        .rfind(|line| {
                            line.frame.y < next
                                && line.frame.x >= OF_NOTE
                                && date_of(&line.text, self.zone).is_some()
                        })
                        .map(|last| (last.frame.bottom() + 1.0, last.frame.bottom() + 1.0))
                        .or(Some((from, from))),
                    None => None,
                };
                if let Some((end, then)) = end {
                    let note = self.with_comments(note, &roll.between(from, end));
                    done = then;
                    sink(Found::Notes {
                        notes: vec![note],
                        mark: None,
                    })?;
                } else {
                    unfolded = Some((note, from));
                }
            }
            while unfolded.is_none() {
                let lines = roll.between(done, f64::MAX);
                let Some((end, at)) = lines.iter().enumerate().find_map(|(n, line)| {
                    (line.frame.x < OF_NOTE).then_some(())?;
                    Some((n, date_of(&line.text, self.zone)?))
                }) else {
                    break;
                };
                let date = lines[end].frame;
                let from = std::mem::replace(&mut done, date.bottom());
                let said: Vec<TextLine> = (lines[..end].iter())
                    .filter(|line| line.frame.bottom() < date.y - BUTTONS + 14.0)
                    .cloned()
                    .collect();
                let Some((author, text)) =
                    (said.split_first()).filter(|(author, _)| OF_PERSON.contains(&author.frame.x))
                else {
                    whole = false;
                    continue;
                };
                let text = text_of(text);
                whole &= !is_more(&text);
                let author = author.text.trim().to_string();
                let button = self.shelf.comments_at(date.y - roll.at);
                let count = button.map_or(0, |button| button.count);
                let mark = format!(
                    "note\t{}\t{}\t{}\t{count:x}",
                    number(&[&self.key]),
                    number(&[&author, &at.to_rfc3339()]),
                    number(&[&text])
                );
                if self.seen.notes.contains(&mark) {
                    continue;
                }
                let photos = (roll.blocks.iter()).rfind(|block| {
                    block.photos && block.frame.y > from && block.frame.bottom() < date.y
                });
                let mut note = NoteFound {
                    author,
                    at,
                    text,
                    files: Vec::new(),
                    comments: Vec::new(),
                    mark,
                };
                if let Some(photos) = photos {
                    let y = photos.frame.bottom() - 24.0 - roll.at;
                    match self.photos_of_note(y) {
                        Ok(Some(files)) => note.files = files,
                        // The note is handed over as it is and read again next time.
                        Ok(None) => {
                            note.mark.clear();
                            whole = false;
                        }
                        Err(error) => {
                            eprintln!("the photos of a note were not saved: {error:#}");
                            self.shelf.close_item()?;
                            note.mark.clear();
                            whole = false;
                        }
                    }
                }
                if let Some(button) = button {
                    if self.shelf.opens_comments() {
                        roll.forget_from(date.bottom() + 2.0);
                        self.shelf.click(button.x, button.y)?;
                        self.shelf.wait(Duration::from_millis(1200));
                        unfolded = Some((note, date.bottom()));
                        anew = true;
                        break;
                    }
                    note.mark.clear();
                    whole = false;
                }
                sink(Found::Notes {
                    notes: vec![note],
                    mark: None,
                })?;
            }
            if anew {
                continue;
            }
            let step = ((view.bottom - view.top) * 0.6).max(60.0);
            match self.shelf.turn(step)? {
                Some(moved) if moved >= 1.0 => {
                    roll.at += moved;
                    stood = 0;
                }
                Some(_) => {
                    stood += 1;
                    if stood >= 2 {
                        if let Some((note, from)) = unfolded {
                            let note = self.with_comments(note, &roll.between(from, f64::MAX));
                            sink(Found::Notes {
                                notes: vec![note],
                                mark: None,
                            })?;
                        }
                        return Ok(whole);
                    }
                }
                None => bail!("how far the notes moved could not be told"),
            }
        }
        Ok(false)
    }

    fn with_comments(&self, mut note: NoteFound, lines: &[TextLine]) -> NoteFound {
        note.comments = comments_of(lines, self.zone);
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!("{} comments in these lines:", note.comments.len());
            for line in lines {
                let (text, frame) = (crate::mask(&line.text), line.frame);
                eprintln!(
                    "  {:.0},{:.0} {:.0} high: {text}",
                    frame.x, frame.y, frame.height
                );
            }
        }
        if note.comments.is_empty() {
            note.mark.clear();
        }
        note
    }

    /// The photos and videos of a note, the lowest of which is at this height. `None` if not
    /// all of them were saved.
    fn photos_of_note(&mut self, y: f64) -> Result<Option<Vec<String>>> {
        if self.over() {
            return Ok(None);
        }
        self.shelf.click(60.0, y)?;
        let Some(item) = self.item_comes() else {
            return Ok(None);
        };
        let first = self.go_to(1)?;
        let mut files = None;
        if first {
            let run = self.items(item.of, 0)?;
            files = (run.reached == item.of && run.failed == 0).then_some(run.files);
        }
        self.shelf.close_item()?;
        Ok(files)
    }
}
