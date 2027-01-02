//! All the chats of a LINE app, one after the other: which are read, how each is opened, and
//! what LINE is asked to save of it itself. How one chat is read off the screen is told in
//! [`super`].

use super::parse;
use super::shelf::{Found, Reading, Seen};
use super::{Beside, Ended, FORMAT, Line, Media, Reader, SETTLE, Transcript, Window, phone};
use crate::control::Control;
use crate::keep::Keeper;
use crate::known::{Known, Place};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result};
use chrono::{NaiveDate, NaiveTime, Timelike};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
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
    pub(super) fields: Vec<String>,
    /// The title, where the app tells it apart from the rest.
    pub(crate) title: Option<String>,
    /// Whether the row shows unread messages, where the app tells.
    pub(crate) unread: Option<bool>,
    pub(crate) last: Option<NaiveDate>,
    /// The edge of the list lies over a part of the row.
    pub(crate) cut: bool,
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
            cut: false,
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

    /// Whether the title is that of this chat but for spaces, or for an end left out.
    fn may_be_titled(&self, title: &str) -> bool {
        let plain = |text: &str| text.split_whitespace().collect::<String>();
        let (own, other) = (plain(self.title_hint()), plain(title));
        let begins = |cut: &str, whole: &str| {
            cut.strip_suffix('…')
                .or_else(|| cut.strip_suffix("..."))
                .is_some_and(|begin| !begin.is_empty() && whole.starts_with(begin))
        };
        own == other || begins(&own, &other) || begins(&other, &own)
    }

    /// The day of the latest message, when the row tells it.
    pub fn last_date(&self) -> Option<NaiveDate> {
        self.last
    }

    /// Whether the row is not seen whole, where the app tells the parts of a row: that the chat
    /// has unread messages may be what is hidden.
    pub fn is_cut_off(&self) -> bool {
        self.cut
    }

    /// Whether the row, seen whole, shows neither a last message nor when it was written, where
    /// the app tells the parts of a row. That it shows no unread messages then says nothing.
    pub fn tells_nothing(&self) -> bool {
        self.title.is_some() && self.fields.is_empty()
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

impl Window<'_> {
    /// The field that searches the chats: the one right above the chat list.
    pub fn search_field(&self, root: &Node) -> Option<usize> {
        self.searched(root).map(|(field, _)| field)
    }

    /// The same field, and what is written in it.
    fn searched(&self, root: &Node) -> Option<(usize, String)> {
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
            .map(|n| (n.handle, n.value.trim().to_string()))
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
        // The header has several small buttons in a row; an announcement between it and the
        // messages has one, which unfolds it.
        let beside = |one: &Node| {
            above
                .iter()
                .filter(|n| {
                    (n.frame.y - one.frame.y).abs() <= 10.0
                        && n.frame.width <= one.frame.width * 2.0
                        && one.frame.width <= n.frame.width * 2.0
                })
                .count()
        };
        let in_a_row: Vec<&Node> = (above.iter().copied())
            .filter(|n| n.frame.width <= n.frame.height * 2.0 && beside(n) >= 2)
            // Never the buttons of the window itself, which stand in a row at its upper edge.
            .filter(|n| n.frame.y >= root.frame.y + n.frame.height * 1.5)
            .collect();
        let of_header = if in_a_row.is_empty() { above } else { in_a_row };
        let lowest = (of_header.iter())
            .map(|n| n.frame.y)
            .fold(f64::NEG_INFINITY, f64::max);
        of_header
            .into_iter()
            .filter(|n| n.frame.y >= lowest - 10.0)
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

/// The chats of the rows in view. One that is lower than the others and touches the edge of the
/// list is cut off: its badge of unread messages may be what is hidden, whatever else it shows.
pub(super) fn rows_of(rows: &[Node], list: Frame, today: NaiveDate) -> Vec<ChatRow> {
    let whole = rows.iter().map(|row| row.frame.height).fold(0.0, f64::max);
    rows.iter()
        .filter_map(|row| {
            let mut chat = chat_row(row, today)?;
            let at_the_edge =
                row.frame.y <= list.y + 2.0 || row.frame.bottom() >= list.bottom() - 2.0;
            if chat.title.is_some() && at_the_edge && row.frame.height < whole - 2.0 {
                chat.cut = true;
            }
            Some(chat)
        })
        .collect()
}

/// What a row says, but for the counts in it: chats that differ in it are not the same, or
/// something was written meanwhile. The title comes first.
pub(super) fn key_of(row: &ChatRow) -> String {
    let counts = |field: &&String| {
        !field.is_empty()
            && field
                .chars()
                .all(|c| c.is_ascii_digit() || c == ',' || c == '+')
    };
    let said = row.fields().iter().skip(1).filter(|field| !counts(field));
    std::iter::once(row.title_hint())
        .chain(said.map(String::as_str))
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

/// What ended a run through the chats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Over {
    /// There was nothing left to read.
    #[default]
    Done,
    /// As many chats were read as were asked for (`--max-chats`).
    Enough,
    /// The user.
    Stopped,
    /// LINE's memory was nearly used up.
    Full,
}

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
    /// An album or notes of the chat that was handed over just before.
    Kept { title: String, found: Found },
    /// It could not be read this time; the run goes on with the next one.
    Failed {
        title: String,
        why: String,
        /// The way that failed, where another reading of the chat may have come about.
        method: Option<&'static str>,
    },
}

/// What to read.
#[derive(Debug, Clone, Default)]
pub struct ChatsOptions {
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
    /// The ways this run reads in: what another way has read is not known to this one.
    pub ways: String,
    /// Whether to read a chat by what the app tells of its screen, where it was not saved by
    /// the app itself. Without it only what [`Chats::from_pictures`] was given reads.
    pub tree: bool,
    /// Keep the screens a chat is read from, in `folder`.
    pub screens: bool,
    /// Whether to take pictures of the photos of a chat LINE saved as text, where the device
    /// can show them.
    pub photos: bool,
    /// Read the albums and notes of the chats too, and save at most so many of their photos and
    /// videos in this run.
    pub keepsakes: Option<usize>,
}

/// A chat that is not read on purpose, and why.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn refused(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Refused>().is_some()
        || error.downcast_ref::<crate::sight::NotPlain>().is_some()
}

/// Whether nothing speaks for reading this chat again before something new is written in it.
fn ends_well(chat: &Chat) -> bool {
    match chat {
        Chat::Saved { .. } => true,
        Chat::Read(transcript) => match transcript.ended {
            Ended::Beginning | Ended::ThisComputer | Ended::Since => true,
            Ended::Stopped | Ended::Left | Ended::Failed => false,
            // Not even one day was read as a whole.
            _ => transcript.read_back_to.is_some(),
        },
        Chat::Kept { .. } | Chat::Failed { .. } => false,
    }
}

/// What tells of LINE's memory while a chat is read. The chat can be read without it, so where
/// it cannot be had that is only said.
fn watched(beside: Result<Box<dyn Beside>>) -> Option<Box<dyn Beside>> {
    beside
        .inspect_err(|error| {
            eprintln!("LINE's memory is not watched while this chat is read: {error:#}");
        })
        .ok()
}

/// Run a reading of the chat on screen and put its kept screens in their place.
fn finished(reader: &mut Reader, begun: bool) -> Result<Transcript> {
    let mut read = if begun {
        reader.read_among_others()
    } else {
        reader.read_open_chat_among_others()
    };
    if let Some(trouble) = reader.trouble() {
        eprintln!("a chat broke off, and what was read of it is kept: {trouble:#}");
    }
    let mut keeper = reader.keeper();
    match (&mut read, &mut keeper) {
        (Ok(read), Some(keeper)) => keeper.finish(read)?,
        (Err(_), Some(keeper)) => keeper.discard(),
        _ => {}
    }
    read
}

/// How many photos of one chat are pictured in one run: each takes a few seconds.
/// So many turns in a row that change nothing tell that the list of chats is at its end.
const STILL_AT_END: usize = 3;
/// How often chats are looked for where none is told.
const LOOKS_FOR_CHATS: usize = 10;
/// No list of chats is longer than so many turns of three times its height.
const MOST_TURNS_TO_FIRST: usize = 200;

/// How a reading of the window itself is called.
const TREE: &str = "tree";

const PHOTOS_PER_CHAT: usize = 40;
/// The same for the viewer of a phone, where each takes about five seconds.
const PHOTOS_OPENED: usize = 20;

/// How many photos of one chat are opened in the viewer of a phone, the newest first.
fn photos_opened() -> usize {
    std::env::var("GLB_READER_PHOTOS")
        .ok()
        .and_then(|most| most.trim().parse().ok())
        .unwrap_or(PHOTOS_OPENED)
}

/// What a line of a chat LINE saved as text stands for, where that is a file: LINE writes a
/// word in place of the photo, video, sticker or file.
pub(crate) fn stands_for(text: &str) -> Option<&'static str> {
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
    /// Where the app can, and the screen is read beside it: two readings of the chat.
    Beside,
}

/// Reads the chats of one LINE app.
pub struct Chats<'a> {
    screen: &'a mut dyn Screen,
    source: String,
    pub(super) options: ChatsOptions,
    /// Lets the run be paused and tells how far it is.
    control: Arc<Control>,
    known: Known,
    today: NaiveDate,
    /// How many chats of this run could not be read and were left for the next run.
    left_out: usize,
    /// How many of them one after the other, the last ones.
    failed_in_a_row: usize,
    /// Asks the device about LINE itself while a chat is read, where it can tell.
    beside: Option<BesideMaker<'a>>,
    /// Shows the open chat as pictures alone.
    pictures: Option<PicturesMaker<'a>>,
    /// LINE's memory is nearly used up: no further chat is opened.
    line_is_full: bool,
    /// The chats that were left alone because they may have unread messages.
    unread: BTreeMap<String, usize>,
    /// What the rows say whose number was seen to be no more than the size of the chat.
    only_size: BTreeSet<String>,
    /// How often a row that says the same was opened in this run, and how many of those chats,
    /// from the first on, were read: chats without members have one name, and may show the
    /// same last message.
    pub(super) opened: BTreeMap<String, usize>,
    noted: BTreeMap<String, usize>,
    /// The day the chat being read was read up to before.
    look_back: Option<NaiveDate>,
    /// Up to where the chat being read is read now, for each way.
    places: Vec<(&'static str, Place)>,
    /// How many chats did not have the place they were read up to before, and were read whole.
    not_joined: usize,
    /// Which of the chats that look alike is being read, counted from 0 down the list.
    twin: usize,
    /// The titles that several chats have.
    shared: BTreeSet<String>,
    /// Rows of a chat's title that say something was written since the run began: that chat
    /// again, or another of the name, which nothing tells.
    not_told_apart: BTreeSet<String>,
    /// Titles of rows that were only seen cut off, and of those seen whole.
    only_cut: BTreeSet<String>,
    /// Titles of rows that show no last message, and were not opened for it.
    nothing_shown: BTreeSet<String>,
    seen_whole: BTreeSet<String>,
    /// When the run began, by the clock of the device.
    pub(super) begun: NaiveTime,
    /// How many chats that were to be read were in view when the run ended.
    not_reached: usize,
    /// Whether the list of chats was gone through to its end.
    whole_list: bool,
    why_over: Over,
    /// LINE was started again and has read no chat since.
    fresh: bool,
    /// LINE was started again and the chat being read is no longer open.
    anew: bool,
    /// The chat that was open when the list of chats was last looked at.
    shown: Option<String>,
    /// The albums and notes earlier runs have brought, and how many items this one may still.
    shelf_seen: Seen,
    shelf_left: usize,
    /// For how many chats they were read in this run.
    shelf_files: usize,
}

/// The ways a chat is read off the screen.
#[derive(Clone, Copy)]
enum Way {
    Tree,
    Pictures,
}

/// Connects to the device a second time, to ask about LINE beside its screen.
pub type BesideMaker<'a> = Box<dyn FnMut() -> Result<Box<dyn Beside>> + 'a>;
/// Makes the screen that shows the open chat as pictures alone.
pub type PicturesMaker<'a> = Box<dyn FnMut() -> Result<Box<dyn Screen>> + 'a>;

/// After so many chats in a row that could not be read, something is wrong with more than
/// a chat, and the run ends.
const FAILED_CHATS_IN_A_ROW: usize = 3;

/// What was taken in of earlier runs, as whoever stores it wrote it down beside the state.
fn taken_before(known: Option<&std::path::Path>) -> String {
    known
        .and_then(|known| std::fs::read_to_string(known.with_extension("taken")).ok())
        .unwrap_or_default()
}

impl<'a> Chats<'a> {
    pub fn new(
        screen: &'a mut dyn Screen,
        source: &str,
        options: ChatsOptions,
        control: Arc<Control>,
    ) -> Self {
        Self {
            screen,
            source: source.to_string(),
            known: Known::load(options.known.clone(), &options.ways),
            shelf_seen: Seen::read(&taken_before(options.known.as_deref())),
            shelf_left: options.keepsakes.unwrap_or_default(),
            shelf_files: 0,
            options,
            control,
            today: chrono::Local::now().date_naive(),
            left_out: 0,
            failed_in_a_row: 0,
            beside: None,
            pictures: None,
            line_is_full: false,
            unread: Default::default(),
            only_size: Default::default(),
            opened: Default::default(),
            noted: Default::default(),
            look_back: None,
            places: Vec::new(),
            not_joined: 0,
            twin: 0,
            shared: Default::default(),
            not_told_apart: Default::default(),
            only_cut: Default::default(),
            nothing_shown: Default::default(),
            seen_whole: Default::default(),
            begun: NaiveTime::MIN,
            not_reached: 0,
            whole_list: false,
            why_over: Over::default(),
            fresh: false,
            anew: false,
            shown: None,
        }
    }

    /// Ask the device about LINE itself while a chat is read, and end in time.
    pub fn beside(mut self, make: BesideMaker<'a>) -> Self {
        self.beside = Some(make);
        self
    }

    /// Read each chat from pictures of the screen too, or alone.
    pub fn from_pictures(mut self, make: PicturesMaker<'a>) -> Self {
        self.pictures = Some(make);
        self
    }

    /// How many chats were left alone because they may have unread messages.
    pub fn left_unread(&self) -> usize {
        self.unread.values().sum()
    }

    /// How many chats that were to be read were not: those in view when the run was ended, and
    /// those asked for by a title that no row had, and
    /// those whose rows were never seen whole. Further down the list there may be more,
    /// where [`Self::whole_list`] is not so.
    pub fn not_reached(&self) -> usize {
        self.not_reached + self.only_cut.len()
    }

    /// Whether every chat the list has was looked at.
    pub fn whole_list(&self) -> bool {
        self.whole_list
    }

    /// Rows that may be a chat of their own or one that was read, and were not opened.
    pub fn not_told_apart(&self) -> usize {
        self.not_told_apart.len()
    }

    /// How many chats were read further back than what is new in them, for what was read
    /// before was not found again.
    pub fn not_joined(&self) -> usize {
        self.not_joined
    }

    /// How many titles have a row that shows no last message, so that nothing tells whether the
    /// chat has unread ones. They are not opened where those are to be left alone.
    pub fn nothing_shown(&self) -> usize {
        self.nothing_shown.len()
    }

    /// The thumbnails the app keeps as files of the chats this run read, whose pictures are
    /// `chats`, put into the folder of the transcripts.
    pub fn thumbnails_kept(&mut self, chats: &[super::ChatPictures]) -> Result<super::Collected> {
        // (Written by whoever stores them, as only that one knows which were.)
        let taken = (taken_before(self.options.known.as_deref()).lines())
            .map(str::to_string)
            .collect();
        super::thumbs::collect(self.screen, chats, &taken, &self.options.folder)
    }

    /// What ended the run.
    pub fn why_over(&self) -> Over {
        self.why_over
    }

    /// Whether the run ended because LINE's memory was nearly used up.
    pub fn line_is_full(&self) -> bool {
        self.line_is_full
    }

    /// The rows of a view that are still to be read, each with its place among those in view
    /// that say the same: chats without members share one name, and may share the last message.
    pub(super) fn left(&mut self, rows: &[ChatRow]) -> Vec<(ChatRow, usize)> {
        let keys: Vec<String> = rows.iter().map(key_of).collect();
        let mut left = Vec::new();
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            let told = |row: &ChatRow| {
                let title = crate::known::number_of(row.title_hint());
                let key = crate::known::number_of(&key_of(row));
                format!("{}/{} {}", &title[..6], &key[..6], row.fields().len())
            };
            eprintln!(
                "chats in view: {:?}",
                rows.iter().map(told).collect::<Vec<_>>()
            );
        }
        for (at, row) in rows.iter().enumerate() {
            let twin = keys[..at].iter().filter(|key| **key == keys[at]).count();
            let alike = keys.iter().filter(|key| **key == keys[at]).count();
            let title = row.title_hint();
            // It is seen whole further on.
            if row.is_cut_off() {
                if !self.seen_whole.contains(title) {
                    self.only_cut.insert(title.to_string());
                }
                continue;
            }
            self.only_cut.remove(title);
            self.seen_whole.insert(title.to_string());
            if row.tells_nothing() && self.options.skip_unread {
                let asked_for = self.options.only.is_empty()
                    || self.options.only.iter().any(|title| row.is_titled(title));
                let read = self
                    .opened
                    .keys()
                    .any(|key| key.split('\u{1f}').next() == Some(title));
                if asked_for && !read && !self.options.except.iter().any(|t| row.is_titled(t)) {
                    self.nothing_shown.insert(title.to_string());
                }
                continue;
            }
            if !row.tells_nothing() && !self.shared.contains(title) {
                self.nothing_shown.remove(title);
            }
            if rows.iter().filter(|r| r.title_hint() == title).count() > 1 {
                self.shared.insert(title.to_string());
            }
            if self.opened.get(&keys[at]).is_some_and(|n| *n > twin) || !self.wanted(row, alike) {
                continue;
            }
            let read = |key: &&String| key.split('\u{1f}').next() == Some(title);
            // LINE shows some rows without the last message for a while, before or after the
            // chat was opened: by its title alone such a row is the chat that was read, unless
            // more rows have the title than chats were read.
            if !self.opened.contains_key(&keys[at])
                && (keys[at] == title || self.opened.contains_key(title))
            {
                let in_view = rows.iter().filter(|r| r.title_hint() == title).count();
                let opened: usize = self
                    .opened
                    .iter()
                    .filter(|(key, _)| read(key))
                    .map(|(_, times)| times)
                    .sum();
                if opened >= in_view {
                    continue;
                }
            }
            // A chat that was read and got a message since says something else now. To read it
            // again each time would never end where people write.
            if !self.opened.contains_key(&keys[at])
                && self.opened.keys().any(|key| read(&key))
                && self.written_since(row)
            {
                if self.shared.contains(title) {
                    self.not_told_apart.insert(keys[at].clone());
                }
                continue;
            }
            left.push((row.clone(), twin));
        }
        left
    }

    /// Whether the latest message of a chat was written since the run began.
    fn written_since(&self, row: &ChatRow) -> bool {
        row.fields()
            .last()
            .and_then(|when| parse::parse_clock(when.trim()))
            .is_some_and(|time| time >= self.begun)
    }

    /// Open one of the chats that are left and read it.
    fn read_row(&mut self, row: &ChatRow, twin: usize, number: usize) -> Result<Vec<Chat>> {
        self.twin = twin;
        self.places.clear();
        let opened = self.opened.entry(key_of(row)).or_default();
        *opened = (*opened).max(twin + 1);
        self.try_chat(row, number)
    }

    /// Whether a chat is to be read. `alike` rows in view say what this one says.
    fn wanted(&mut self, row: &ChatRow, alike: usize) -> bool {
        let titled = |title: &String| row.is_titled(title);
        if !self.options.only.is_empty() && !self.options.only.iter().any(titled) {
            return false;
        }
        if self.options.except.iter().any(titled) {
            return false;
        }
        if self.known.unchanged(row, self.today, alike) && !self.shelf_is_new(row) {
            return false;
        }
        if let (Some(since), Some(last)) = (self.options.since, row.last_date())
            && last < since
        {
            return false;
        }
        if self.options.skip_unread && self.has_unread(row) {
            let key = key_of(row);
            let of_it = |known: &String| known.split('\u{1f}').next() == Some(row.title_hint());
            // One that is written in while the run goes on is still one chat.
            let bare = key == row.title_hint() || self.unread.contains_key(row.title_hint());
            let same = !self.unread.contains_key(&key)
                && self.unread.keys().any(of_it)
                && (bare || self.written_since(row));
            if !same {
                let most = self.unread.entry(key).or_default();
                *most = (*most).max(alike);
            }
            return false;
        }
        true
    }

    /// Whether a chat is to be taken for one with unread messages. Where the row tells a number
    /// and not what it is of, its picture says whether that is the size of the chat.
    fn has_unread(&mut self, row: &ChatRow) -> bool {
        if !row.may_have_unread() || self.only_size.contains(&row.label) {
            return false;
        }
        let only_size = row.unread.is_none() && self.screen.draws_unread(row.handle) == Some(false);
        if only_size {
            self.only_size.insert(row.label.clone());
        }
        !only_size
    }

    /// Whether the albums and notes of a chat are still to be read for the first time. After
    /// that they are looked at where something was written: LINE writes a line into the chat for
    /// each that is added.
    fn shelf_is_new(&self, row: &ChatRow) -> bool {
        self.shelf_left > 0 && !self.shelf_seen.has(row.title_hint())
    }

    /// The albums and notes of the chat that was just read, which is still open. Whatever fails
    /// here takes nothing from the chat.
    fn keepsakes(&mut self, row: &ChatRow, sink: &mut dyn FnMut(Chat) -> Result<()>) -> Result<()> {
        // Of two chats with one title nothing tells whose the window is.
        if self.shelf_left == 0
            || self.control.stopping()
            || self.shared.contains(row.title_hint())
            || self.screen.shelf().is_none()
        {
            return Ok(());
        }
        let (title, _) = (self.chat_is_there(row))
            .and_then(|()| self.look())
            .map(|(_, list, title)| (title.unwrap_or_default(), list))?;
        if !row.is_titled(&title) {
            anyhow::bail!("another chat is open by now");
        }
        let control = Arc::clone(&self.control);
        let zone = match self.screen.utc_offset_minutes() {
            Some(minutes) => chrono::FixedOffset::east_opt(minutes * 60),
            None => Some(*chrono::Local::now().offset()),
        };
        self.shelf_files += 1;
        let Some(shelf) = self.screen.shelf() else {
            return Ok(());
        };
        let mut reading = Reading {
            shelf,
            title,
            key: row.title_hint().to_string(),
            folder: self.options.folder.clone(),
            prefix: format!("shelf-{:04}", self.shelf_files),
            seen: &self.shelf_seen,
            left: &mut self.shelf_left,
            zone: zone.unwrap_or_else(|| chrono::FixedOffset::east_opt(0).expect("no offset")),
            stop: &|| control.stopping(),
            saved: 0,
        };
        let title = row.title_hint().to_string();
        reading.read(&mut |found| {
            sink(Chat::Kept {
                title: title.clone(),
                found,
            })
        })
    }

    /// Read every wanted chat and hand each to `sink` as soon as it is read.
    pub fn read_all(&mut self, mut sink: impl FnMut(Chat) -> Result<()>) -> Result<usize> {
        self.screen.attach(Arc::clone(&self.control));
        self.control.begin();
        self.screen.begin()?;
        self.today = self.screen.today();
        self.begun = match self.screen.utc_offset_minutes() {
            Some(minutes) => {
                (chrono::Utc::now() + chrono::Duration::minutes(i64::from(minutes))).time()
            }
            None => chrono::Local::now().time(),
        };
        self.begun = self.begun.with_second(0).unwrap_or(self.begun);
        let outcome = self.read_chats(&mut sink);
        self.screen.end();
        outcome.map(|chats| chats.saturating_sub(self.left_out))
    }

    /// How many chats of the run could not be read. They are not marked as read, so the next
    /// run tries them again.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// Open one chat and read it; nothing where this chat could not be read. One chat LINE
    /// shows in a way this program does not know must not keep all the others from being
    /// backed up, so it is left out and told of. After several in a row the run ends with
    /// what the last one failed of: then it is not the chats.
    fn try_chat(&mut self, row: &ChatRow, number: usize) -> Result<Vec<Chat>> {
        match self.read_chat(row, number) {
            Ok(readings) => {
                self.failed_in_a_row = 0;
                Ok(readings)
            }
            // A chat that is not read on purpose says nothing about the ones after it.
            Err(error) if refused(&error) => Ok(vec![Chat::Failed {
                title: row.title_hint().to_string(),
                why: format!("{error:#}"),
                method: None,
            }]),
            Err(error) => {
                self.failed_in_a_row += 1;
                if self.failed_in_a_row >= FAILED_CHATS_IN_A_ROW || self.control.stopping() {
                    return Err(error.context(format!(
                        "{FAILED_CHATS_IN_A_ROW} chats in a row could not be read"
                    )));
                }
                eprintln!("a chat was left out, to be tried again next time: {error:#}");
                // Whatever the chat left open (a menu, a panel, a window) is put away.
                self.screen.begin()?;
                Ok(vec![Chat::Failed {
                    title: row.title_hint().to_string(),
                    why: format!("{error:#}"),
                    method: None,
                }])
            }
        }
    }

    /// Between two chats: stand still while a pause is wanted. `true` if the run is to end.
    fn pause_point(&mut self) -> Result<bool> {
        if self.line_is_full {
            self.why_over = Over::Full;
            return Ok(true);
        }
        let passed = self.control.between_chats();
        if passed.waited && !passed.stop {
            // The user had LINE meanwhile: it may show anything now.
            self.screen.begin()?;
        }
        if passed.stop {
            self.why_over = Over::Stopped;
        }
        Ok(passed.stop)
    }

    /// Hand the readings of a chat on, and note how far its row says it is read. A chat that
    /// was broken off is not noted: the next run reads it again.
    fn hand_over(
        &mut self,
        row: &ChatRow,
        readings: Vec<Chat>,
        done: usize,
        total: usize,
        sink: &mut dyn FnMut(Chat) -> Result<()>,
    ) -> Result<()> {
        // A chat whose window was not read beside what LINE saved is read again next time.
        let only_saved = (readings.iter())
            .any(|one| matches!(one, Chat::Failed { method, .. } if *method == Some(TREE)));
        let read = readings.iter().any(ends_well) && !only_saved;
        let mut none = true;
        for reading in readings {
            let reading = match reading {
                // A chat of which nothing can be told is not a chat that was read.
                Chat::Read(nothing)
                    if nothing.lines.is_empty()
                        && !matches!(
                            nothing.ended,
                            Ended::Beginning | Ended::ThisComputer | Ended::Since
                        ) =>
                {
                    Chat::Failed {
                        title: nothing.title,
                        why: "Reading ended before it came to the divider of a day, so no \
                              message could be put under its day. This chat is tried again \
                              next time; give it more time (`--chat-seconds`) if that happens \
                              again"
                            .to_string(),
                        method: Some(nothing.method),
                    }
                }
                Chat::Read(transcript) => Chat::Read(transcript.told_for_its_line()),
                reading => reading,
            };
            none &= matches!(reading, Chat::Failed { .. });
            sink(reading)?;
        }
        self.left_out += usize::from(none);
        // Of chats that look alike none is known for read unless all before it are.
        let noted = self.noted.entry(key_of(row)).or_default();
        if read && *noted == self.twin {
            *noted += 1;
            let places = std::mem::take(&mut self.places);
            self.known.note(row, self.today, *noted, places)?;
        }
        if read && let Err(error) = self.keepsakes(row, sink) {
            eprintln!("the albums and notes of a chat were not read: {error:#}");
            self.screen.begin()?;
        }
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

    /// Empty the field that searches the chats. With something in it, left by a run that was
    /// ended or by the user, the list holds what was found alone, and every other chat would be
    /// missing from the backup without a word.
    fn show_all_chats(&mut self) -> Result<()> {
        for _ in 0..3 {
            let root = self.screen.read()?;
            let searched = Window::of(&root).searched(&root);
            if searched.is_none_or(|(_, text)| text.is_empty()) {
                return Ok(());
            }
            eprintln!("LINE's list of chats was searched: all chats are shown again");
            self.search("")?;
        }
        Ok(())
    }

    /// Read the chats that were asked for by title, finding each through LINE's search: the
    /// chat list cannot be moved from outside, so a chat further down is out of reach otherwise.
    fn read_named_chats(
        &mut self,
        sink: &mut dyn FnMut(Chat) -> Result<()>,
    ) -> Result<Option<usize>> {
        let titles = self.options.only.clone();
        let mut done = 0;
        'titles: for (index, title) in titles.iter().enumerate() {
            // Several chats may have the title: each is looked for anew.
            loop {
                if self.pause_point()? {
                    self.not_reached += titles.len() - index;
                    break 'titles;
                }
                if !self.search(title)? {
                    if index == 0 && done == 0 {
                        return Ok(None);
                    }
                    self.not_reached += 1;
                    break;
                }
                let (chat_list, ..) = self.look()?;
                let Some(list) = chat_list else {
                    self.not_reached += 1;
                    break;
                };
                let rows: Vec<ChatRow> = self.chat_rows(list)?;
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!("search for {:?}:", crate::mask(title));
                    for row in &rows {
                        eprintln!(
                            "   {:?} wanted={}",
                            crate::mask(&row.label),
                            self.wanted(row, 1)
                        );
                    }
                }
                let named: Vec<ChatRow> = rows
                    .into_iter()
                    .filter(|row| row.is_titled(title))
                    .collect();
                if named.is_empty() {
                    self.not_reached += 1;
                    break;
                }
                let left = self.left(&named);
                let Some((row, twin)) = left.first() else {
                    break;
                };
                done += 1;
                let readings = self.read_row(row, *twin, done)?;
                self.hand_over(row, readings, done, titles.len(), sink)?;
                if left.len() == 1 {
                    break;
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
        let mut done = 0;
        let mut named: BTreeSet<usize> = BTreeSet::new();
        let mut in_view = 0;
        let mut unchanged = 0;
        let mut before: Vec<String> = Vec::new();
        // How many chats there are to read, where the app tells all of them at once.
        let mut total = 0;
        self.show_all_chats()?;
        self.begin_at_first_chat()?;
        loop {
            if self.pause_point()? {
                self.not_reached = in_view;
                break;
            }
            let (list, rows) = self.chats_in_view()?;
            let left = self.left(&rows);
            for (at, title) in self.options.only.iter().enumerate() {
                if rows.iter().any(|row| row.is_titled(title)) {
                    named.insert(at);
                }
            }
            if self.screen.tells_all_rows() {
                total = (done + left.len()).min(self.options.max_chats.unwrap_or(usize::MAX));
                self.control.set_progress(done, total);
            }
            in_view = left.len().saturating_sub(1);
            if let Some((row, twin)) = left.first() {
                done += 1;
                let readings = self.read_row(row, *twin, done)?;
                self.hand_over(row, readings, done, total, sink)?;
                // LINE moves the list by itself when a chat is opened, back to where it stood
                // before perhaps: that says nothing of its end.
                before.clear();
                unchanged = 0;
                if self.options.max_chats.is_some_and(|max| done >= max) {
                    self.why_over = Over::Enough;
                    self.not_reached = in_view;
                    break;
                }
                continue;
            }
            // Every title that was asked for has been seen, and what has it in view was read.
            if !self.options.only.is_empty() && named.len() == self.options.only.len() {
                break;
            }
            // The list is in the order of the latest message: below a chat that is too old
            // there are only older ones.
            if let (Some(since), Some(last)) =
                (self.options.since, rows.last().and_then(ChatRow::last_date))
                && last < since
            {
                self.whole_list = true;
                break;
            }
            // Nothing left among the chats in view: move the list on, until it moves no more.
            let labels: Vec<String> = rows.into_iter().map(|row| row.label).collect();
            unchanged = if labels == before { unchanged + 1 } else { 0 };
            if unchanged >= STILL_AT_END || !self.move_chats(list, -(list.height * 0.7))? {
                self.whole_list = true;
                self.not_reached = self.options.only.len() - named.len();
                break;
            }
            before = labels;
        }
        // Leave the app where it was found: at its chat list.
        let _ = self.show_chat_list();
        Ok(done)
    }

    /// Go to the upper end of the list of chats. It stands where the user or the run before left
    /// it, and what is over that place would not be read.
    fn begin_at_first_chat(&mut self) -> Result<()> {
        let mut before: Option<Vec<String>> = None;
        let mut unchanged = 0;
        for _ in 0..MOST_TURNS_TO_FIRST {
            let (list, rows) = self.chats_in_view()?;
            let labels: Vec<String> = rows.into_iter().map(|row| row.label).collect();
            unchanged = if before.as_ref() == Some(&labels) {
                unchanged + 1
            } else {
                0
            };
            if unchanged >= 2 || !self.move_chats(list, list.height * 3.0)? {
                break;
            }
            before = Some(labels);
        }
        Ok(())
    }

    /// Move the list of chats, and wait until it has come to rest. Right after a chat was open
    /// LINE may take a moment to answer the wheel: a list that does not move is given more time.
    fn move_chats(&mut self, list: Frame, distance: f64) -> Result<bool> {
        let moves = self.screen.scroll(list, distance)?;
        if moves && !self.screen.rests(SETTLE * 2) {
            self.settle();
        }
        Ok(moves)
    }

    /// The chats in view where there must be some. LINE tells none of them now and then, for a
    /// moment: that is neither the end of the list nor a LINE without chats.
    fn chats_in_view(&mut self) -> Result<(Frame, Vec<ChatRow>)> {
        for look in 0..LOOKS_FOR_CHATS {
            if look > 0 {
                sleep(SETTLE * 2);
            }
            if look == LOOKS_FOR_CHATS / 2 {
                self.screen.begin()?;
            }
            let list = self.show_chat_list()?;
            let rows = self.chat_rows(list)?;
            if !rows.is_empty() {
                return Ok((list, rows));
            }
        }
        anyhow::bail!(
            "LINE's list of chats told no chat. Look whether LINE shows any, and try again"
        )
    }

    fn chat_rows(&mut self, list: Frame) -> Result<Vec<ChatRow>> {
        Ok(rows_of(&self.screen.rows_in_view(list)?, list, self.today))
    }

    /// Get to the chat list and tell where it is. Where a chat fills the whole screen, that
    /// means leaving the chat.
    fn show_chat_list(&mut self) -> Result<Frame> {
        // No chat is being read while the list of chats is looked at.
        self.screen.reading_chat("");
        // After a menu or a panel closes, the window takes a moment to be readable again.
        for attempt in 0..14 {
            let root = self.screen.read()?;
            let window = Window::of(&root);
            if let Some(list) = window.chat_list {
                let list = list.frame;
                self.shown = window.message_list.and(window.title);
                return Ok(list);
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
        if asks_to_sign_in(&self.screen.read()?) {
            anyhow::bail!("LINE is signed out: it asks for a name and a password. Sign in to LINE")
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
                time: Some(minute),
                sender: Some(String::new()),
                text: "[照片]".to_string(),
                media,
                ..Line::default()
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
            method: "files",
            reached_start: false,
            lines,
            ..Transcript::default()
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
            // in at the top waits for the next look, which goes half a list further, so that
            // all of it is there to be pictured. Every other row counts, in view as a
            // whole or not, since it is by its rows that a look is joined to the one before.
            let can_be_clicked = |row: &Node| {
                let inside = row.frame.bottom().min(list.bottom()) - row.frame.y.max(list.y);
                inside >= row.frame.height.min((list.height * 0.45).max(160.0))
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
                        time: Some(minute),
                        sender: Some(String::new()),
                        text: format!("[檔案] {name}"),
                        media,
                        ..Line::default()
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
                let mut next = next_saved(&images, at, told, &minute_seen);
                // Several photos sent at once are one row and as many lines of the saved chat.
                // Where LINE did not save all of them, the rest of that minute goes by.
                if next.is_none() && at > 0 {
                    let met = images[at - 1].clone();
                    let rest = (images[at..].iter())
                        .take_while(|one| (&one.0, &one.1) == (&met.0, &met.1) && one.2 == met.2)
                        .count();
                    next = (rest > 0 && met.2 != "sticker")
                        .then(|| next_saved(&images, at + rest, told, &minute_seen))
                        .flatten();
                    if next.is_some() {
                        lines.extend((0..rest).map(|_| file_line(&met.0, &met.1, met.2, None)));
                    }
                }
                let Some(found) = next else {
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
                    .is_some_and(|line| line.date == *day && line.time.as_ref() == Some(minute));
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
                    // Where the app offers no saving, a picture of how it shows the photo or
                    // the video.
                    Ok(None) => {
                        saved_before = self.screen.saved_before();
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
                lines.push(file_line(day, minute, kind, media));
                for file in self.screen.further_of_row() {
                    let of_it = (images.get(at))
                        .filter(|one| (&one.0, &one.1) == (day, minute) && one.2 != "sticker");
                    let Some((day, minute, kind)) = of_it else {
                        // More than the saved chat has of this minute: whose it is, is not told.
                        let _ = std::fs::remove_file(file);
                        continue;
                    };
                    at += 1;
                    taken += 1;
                    let media = Media {
                        file: file
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        kind,
                        name: None,
                        preview: false,
                    };
                    lines.push(file_line(day, minute, kind, Some(media)));
                }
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
            method: "files",
            reached_start: false,
            lines,
            ..Transcript::default()
        }))
    }

    /// Press a row of the list. Every chat is opened here: one that may have unread messages
    /// is not where they are to be left alone, and so is none whose row does not tell.
    pub(super) fn open(&mut self, row: &ChatRow) -> Result<()> {
        if row.is_cut_off() {
            anyhow::bail!("a chat whose row is not seen whole is not opened");
        }
        if self.options.skip_unread && row.tells_nothing() {
            anyhow::bail!("a chat whose row does not tell of unread messages is not opened");
        }
        let drawn = (self.options.skip_unread)
            .then(|| self.screen.draws_unread(row.handle))
            .flatten();
        // (A number alone may be the size of the chat.)
        let told = row.unread == Some(true) || (row.may_have_unread() && drawn != Some(false));
        if self.options.skip_unread && told {
            return Err(Refused("this chat has unread messages by now".to_string()).into());
        }
        // LINE may name its parts anew and the mark then be overlooked.
        if drawn == Some(true) {
            return Err(Refused(
                "the picture of this chat's row shows a mark of unread messages that LINE's \
                 elements do not tell of"
                    .to_string(),
            )
            .into());
        }
        self.screen.press(row.handle)
    }

    /// Open one chat and read it from the newest message back.
    fn read_chat(&mut self, row: &ChatRow, number: usize) -> Result<Vec<Chat>> {
        self.anew = false;
        self.open(row)?;
        let (title, list) = match self.wait_for_chat(row) {
            // LINE may miss a click, as while it is busy with something else: once more.
            Err(_) if self.shown.is_some() => {
                self.open_again(row)?;
                self.wait_for_chat(row)?
            }
            opened => opened?,
        };
        self.screen.reading_chat(&title);
        let mut readings = Vec::new();
        if self.options.saving != Saving::Never {
            match self.saved_by_line(&title, list, number)? {
                Some(saved) => readings.push(saved),
                None if self.options.saving == Saving::Only => {
                    anyhow::bail!("This LINE app cannot export a chat as a text file here")
                }
                None => {}
            }
        }
        // What LINE wrote itself is all of the chat, in its own words. The screen is read
        // beside it only where that was asked for.
        if self.options.tree && (readings.is_empty() || self.options.saving == Saving::Beside) {
            let read = if readings.is_empty() {
                self.read_what_is_new(row, &title, number, Way::Tree)
            } else {
                self.chat_is_there(row)
                    .and_then(|()| self.read_what_is_new(row, &title, number, Way::Tree))
            };
            match read {
                Ok(read) => readings.push(Chat::Read(read)),
                // What LINE saved of it is there all the same.
                Err(error) if !readings.is_empty() && !self.control.stopping() => {
                    eprintln!("a chat was saved by LINE, but not read from its window: {error:#}");
                    self.screen.begin()?;
                    readings.push(Chat::Failed {
                        title: title.clone(),
                        why: format!("{error:#}"),
                        method: Some(TREE),
                    });
                }
                Err(error) => return Err(error),
            }
        }
        if self.pictures.is_some() && !self.control.stopping() && !self.line_is_full {
            match self.read_what_is_new(row, &title, number, Way::Pictures) {
                Ok(transcript) => readings.push(Chat::Read(transcript)),
                // A second reading that did not come about takes nothing from the first.
                Err(error) if !readings.is_empty() => readings.push(Chat::Failed {
                    title: title.clone(),
                    why: format!("{error:#}"),
                    method: Some("picture"),
                }),
                Err(error) => return Err(error),
            }
        }
        self.fresh = false;
        if readings.is_empty() {
            anyhow::bail!("nothing was read of this chat");
        }
        Ok(readings)
    }

    /// Read a chat back to where it was read before, and all of it where that place is not
    /// found again, or where it was never read from its beginning on without a gap.
    fn read_what_is_new(
        &mut self,
        row: &ChatRow,
        title: &str,
        number: usize,
        way: Way,
    ) -> Result<Transcript> {
        let name = match way {
            Way::Tree => "tree",
            Way::Pictures => "picture",
        };
        let place = self.known.place(row, self.today, name);
        self.look_back = place.as_ref().map(|place| place.day);
        let read = self.read_whole(row, title, number, way, name);
        self.look_back = None;
        let mut read = read?;
        let mut joined = place.as_ref().is_some_and(|p| p.is_in(&read.lines));
        if let Some(place) = &place
            && !joined
            && read.ended == Ended::Since
            && self.options.since.is_none_or(|since| since < place.day)
            && !self.control.stopping()
        {
            eprintln!(
                "what was read of a chat before was not found again in it: it is read further back"
            );
            self.not_joined += 1;
            // Never less than what was just read.
            match self.read_whole(row, title, number, way, &format!("{name}-further")) {
                Ok(further) if further.lines.len() >= read.lines.len() => read = further,
                Ok(_) => {}
                Err(error) => eprintln!("a chat was not read further back: {error:#}"),
            }
            joined = place.is_in(&read.lines);
        }
        if read.gaps == 0
            && (joined || read.ended == Ended::Beginning)
            && let Some(place) = Place::after(&read.lines)
        {
            self.places.push((name, place));
        }
        Ok(read)
    }

    /// Read the chat on screen, as far back as it goes. LINE keeps what it has loaded, and its
    /// memory ends: then LINE is started again, taken to the day that was reached, and the chat
    /// read on from there. Where LINE cannot be taken to a day and the chats before this one
    /// had filled its memory, the chat is read once more with all of the memory for itself.
    fn read_whole(
        &mut self,
        row: &ChatRow,
        title: &str,
        number: usize,
        way: Way,
        name: &str,
    ) -> Result<Transcript> {
        if self.anew {
            // The reading before this one ended LINE.
            self.anew = false;
            self.open_again(row)?;
        }
        let began = Instant::now();
        let name = format!("chat-{number:04}-{name}");
        let options = super::Options {
            newest_day: crate::known::day_of(row, self.today),
            ..self.reading_options()
        };
        let mut whole = self.read_in(title, way, &name, options.clone())?;
        let had_all = self.fresh;
        let mut parts = 1;
        while whole.ended == Ended::Memory && !self.control.stopping() {
            let Some(day) = whole.read_back_to else {
                break;
            };
            let mut options = self.reading_options();
            options.from_here = true;
            if let Some(limit) = options.limit {
                let left = limit.saturating_sub(began.elapsed());
                if left.is_zero() {
                    whole.ended = Ended::Time;
                    break;
                }
                options.limit = Some(left);
            }
            if !self.screen.start_anew()? {
                self.line_is_full = true;
                return Ok(whole);
            }
            self.fresh = true;
            parts += 1;
            let older = match self.read_on_from(row, title, way, &name, parts, day, options) {
                Ok(Some(older)) => older,
                Ok(None) => break,
                Err(error) => {
                    // What was read is not given up for a part that did not come about.
                    eprintln!("a long chat was not gone on with: {error:#}");
                    break;
                }
            };
            whole = match super::join(whole, older) {
                Ok(joined) => joined,
                Err(newer) => {
                    whole = *newer;
                    eprintln!("a further part of a long chat had nothing older");
                    break;
                }
            };
        }
        if whole.ended != Ended::Memory {
            return Ok(whole);
        }
        self.anew = self.screen.start_anew()?;
        self.fresh = self.anew;
        if !self.anew {
            self.line_is_full = true;
            return Ok(whole);
        }
        if had_all || parts > 2 || self.control.stopping() {
            return Ok(whole);
        }
        self.anew = false;
        self.open_again(row)?;
        let again = self.read_in(title, way, &format!("{name}-again"), options);
        if matches!(&again, Ok(again) if again.ended == Ended::Memory) {
            self.anew = self.screen.start_anew()?;
        }
        self.fresh = self.anew;
        match again {
            Ok(again) if again.lines.len() >= whole.lines.len() => Ok(again),
            // What was read is not given up for a second try that went worse.
            _ => Ok(whole),
        }
    }

    /// The part of a long chat that is older than `day`, with that day once more; `None` where
    /// LINE could not be taken to it.
    #[allow(clippy::too_many_arguments)]
    fn read_on_from(
        &mut self,
        row: &ChatRow,
        title: &str,
        way: Way,
        name: &str,
        part: usize,
        day: NaiveDate,
        options: super::Options,
    ) -> Result<Option<Transcript>> {
        self.open_again(row)?;
        if !self.screen.go_to_day(day)? {
            return Ok(None);
        }
        // The day's first messages have to come into view: by them the parts are joined.
        let (_, list) = self.wait_for_chat(row)?;
        self.screen.scroll(list, -(list.height * 0.4).round())?;
        self.settle();
        let mut older = self.read_in(title, way, &format!("{name}-part{part}"), options)?;
        if self.options.screens {
            let folder = &self.options.folder;
            let first = format!("{name}-screens");
            crate::keep::move_together(folder, &first, part, &mut older)?;
        }
        Ok(Some(older))
    }

    fn read_in(
        &mut self,
        title: &str,
        way: Way,
        name: &str,
        options: super::Options,
    ) -> Result<Transcript> {
        match way {
            Way::Tree => self.read_tree(name, options),
            Way::Pictures => self.read_pictures(title, name, options),
        }
    }

    /// Find a chat in the list again and open it.
    /// See to it that the chat is on screen after LINE has saved it: the window takes a moment
    /// to tell its parts again, and the chat may have been closed along with the menu.
    fn chat_is_there(&mut self, row: &ChatRow) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.look()?.1.is_none() {
            if Instant::now() > deadline {
                return self.open_again(row);
            }
            sleep(SETTLE);
        }
        Ok(())
    }

    fn open_again(&mut self, row: &ChatRow) -> Result<()> {
        let mut before: Vec<String> = Vec::new();
        let mut all_seen = false;
        loop {
            let list = self.show_chat_list()?;
            let rows = self.chat_rows(list)?;
            let key = key_of(row);
            // Where several chats have the title, only the row that says the same is this one.
            if let Some(now) = rows
                .iter()
                .filter(|now| key_of(now) == key)
                .nth(self.twin)
                .or_else(|| {
                    rows.iter().find(|now| {
                        !now.is_cut_off()
                            && now.title_hint() == row.title_hint()
                            && !self.shared.contains(row.title_hint())
                    })
                })
            {
                self.open(now)?;
                self.wait_for_chat(row)?;
                return Ok(());
            }
            let labels: Vec<String> = rows.into_iter().map(|row| row.label).collect();
            if labels == before || !self.move_chats(list, -(list.height * 0.7))? {
                if all_seen {
                    anyhow::bail!("a chat was not found again in the list of chats");
                }
                // It may stand above where the search began.
                all_seen = true;
                before.clear();
                self.begin_at_first_chat()?;
                continue;
            }
            before = labels;
        }
    }

    /// The chat on screen as LINE saves it itself, with its photos where they are wanted.
    fn saved_by_line(&mut self, title: &str, list: Frame, number: usize) -> Result<Option<Chat>> {
        let folder = self.options.folder.clone();
        let name = format!("chat-{number:04}");
        let Some(file) = self.screen.save_chat(&folder, &name)? else {
            return Ok(None);
        };
        let mut pictures = None;
        if self.options.photos && self.screen.shows_photos() {
            // Where the app saves a photo as the file it is, the photos are worth going back
            // through the chat for; a picture of the app's window is only taken of the latest
            // ones.
            let taken = if self.screen.keeps_photos_whole() {
                self.photos_back(title, &file, list, number)
            } else {
                self.pictures(title, &file, list, number)
            };
            match taken {
                Ok(taken) => pictures = taken,
                Err(error) => {
                    if std::env::var_os("GLB_READER_TRACE").is_some() {
                        eprintln!("photos: {error:#}");
                    }
                }
            }
        }
        Ok(Some(Chat::Saved {
            title: title.to_string(),
            file,
            pictures,
        }))
    }

    fn reading_options(&self) -> super::Options {
        super::Options {
            since: self.options.since.max(self.look_back),
            limit: self.options.per_chat,
            from_here: false,
            newest_day: None,
        }
    }

    /// The chat on screen by what the app tells of its screen.
    fn read_tree(&mut self, name: &str, options: super::Options) -> Result<Transcript> {
        let beside = match &mut self.beside {
            Some(make) => watched(make()),
            None => None,
        };
        let mut reader = Reader::new(
            &mut *self.screen,
            &self.source,
            options,
            Arc::clone(&self.control),
        );
        if let Some(beside) = beside {
            reader = reader.beside(beside);
        }
        if self.options.screens {
            reader = reader.keep_screens(Keeper::new(&self.options.folder, name));
        }
        if self.options.photos {
            reader = reader.take_pictures(&self.options.folder, name, photos_opened());
        }
        finished(&mut reader, true)
    }

    /// The chat on screen from pictures of the screen alone.
    fn read_pictures(
        &mut self,
        title: &str,
        name: &str,
        options: super::Options,
    ) -> Result<Transcript> {
        let beside = match &mut self.beside {
            Some(make) => watched(make()),
            None => None,
        };
        let make = self.pictures.as_mut().context("no reader of pictures")?;
        let mut screen = make()?;
        let mut reader = Reader::new(
            screen.as_mut(),
            &self.source,
            options,
            Arc::clone(&self.control),
        );
        if let Some(beside) = beside {
            reader = reader.beside(beside);
        }
        if self.options.screens {
            reader = reader.keep_screens(Keeper::new(&self.options.folder, name));
        }
        let mut transcript = finished(&mut reader, false)?;
        // The title is told by the app, which has it whole; a picture may show it cut.
        transcript.title = title.to_string();
        if transcript.lines.is_empty() {
            anyhow::bail!(
                "Nothing could be read from the pictures of this chat: its looks (theme, font \
                 size, background) are not understood yet"
            );
        }
        Ok(transcript)
    }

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
                // The chat that was open before is still there: reading it would tell that the
                // one asked for was read.
                if let Some((title, _)) = &last
                    && self.shown.as_ref() == Some(title)
                    && !row.may_be_titled(title)
                {
                    anyhow::bail!("LINE went on showing another chat than the one asked for");
                }
                // A title LINE words differently in the two places: trust the click.
                return last.context("LINE did not open the chat that was asked for");
            }
        }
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

/// A photo or a video of a chat LINE saved as text, as a line of a transcript of files.
fn file_line(day: &NaiveDate, minute: &str, kind: &str, media: Option<Media>) -> Line {
    Line {
        date: *day,
        time: Some(minute.to_string()),
        sender: Some(String::new()),
        text: if kind == "video" {
            "[影片]"
        } else {
            "[照片]"
        }
        .to_string(),
        media,
        ..Line::default()
    }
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
    // Before that, the one by which the rows are as high as they were: two stickers of one
    // minute read the same, and are seldom of one height to the point.
    let of_other_height = |moved: f64| {
        (last.iter())
            .filter(|before| {
                let same = now.iter().find(|after| {
                    after.text == before.text && (low(after) - low(before) - moved).abs() < 2.0
                });
                same.is_some_and(|after| (after.height - before.height).abs() >= 1.0)
            })
            .count()
    };
    let moved = votes
        .into_iter()
        .filter_map(|vote| Some(((missing(vote.0)?, of_other_height(vote.0)), vote.0)))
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

/// Whether what LINE shows is where one signs in: fields for a name and a password, one over
/// the other, and no list at all.
fn asks_to_sign_in(root: &Node) -> bool {
    let all = root.walk();
    let fields: Vec<&&Node> = all.iter().filter(|node| node.role == Role::Edit).collect();
    !all.iter()
        .any(|node| matches!(node.role, Role::List | Role::Row))
        && matches!(fields.as_slice(), [name, password]
            if (name.frame.x - password.frame.x).abs() < 4.0
                && (name.frame.width - password.frame.width).abs() < 4.0
                && name.frame.bottom() <= password.frame.y + 4.0)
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
    fn a_line_that_asks_to_sign_in_is_not_taken_for_one_without_its_list() {
        let field = |label: &str, y: f64| node(Role::Edit, label, (245.0, y, 279.0, 42.0), vec![]);
        let button = || node(Role::Button, "Log in", (245.0, 284.0, 280.0, 42.0), vec![]);
        let window = |children| node(Role::Window, "LINE", (193.0, 40.0, 604.0, 421.0), children);
        let signing_in = vec![field("Mail", 189.0), field("Password", 232.0), button()];
        assert!(asks_to_sign_in(&window(signing_in)));
        // The field of the search and the one messages are written in.
        let list = node(Role::List, "", (0.0, 60.0, 300.0, 400.0), vec![]);
        let search = || node(Role::Edit, "Search", (10.0, 20.0, 200.0, 20.0), vec![]);
        let write = || node(Role::Edit, "", (320.0, 400.0, 400.0, 40.0), vec![]);
        assert!(!asks_to_sign_in(&window(vec![search(), list, write()])));
        assert!(!asks_to_sign_in(&window(vec![search(), write()])));
        assert!(!asks_to_sign_in(&window(vec![button()])));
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

    /// Two stickers of one minute; the list went less far than it was asked to.
    #[test]
    fn rows_that_read_the_same_are_told_by_their_height() {
        let last = look(&[
            ("sticker", 1216.0, 193.0),
            ("sticker", 1409.0, 195.0),
            ("photo", 1604.0, 420.0),
        ]);
        let now = look(&[("sticker", 1357.0, 193.0), ("sticker", 1550.0, 195.0)]);
        assert_eq!(known_rows(&last, &now, Some(564.0)), Some((2, 141.0)));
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

#[cfg(test)]
mod row_tests {
    use super::*;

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

    #[test]
    fn what_a_reading_ended_of_says_whether_the_chat_is_done_with() {
        let read = |ended| {
            Chat::Read(Transcript {
                ended,
                lines: vec![Line::default()],
                read_back_to: Some(NaiveDate::default()),
                ..Transcript::default()
            })
        };
        assert!(ends_well(&read(Ended::Beginning)) && ends_well(&read(Ended::Memory)));
        assert!(!ends_well(&read(Ended::Stopped)) && !ends_well(&read(Ended::Left)));
        let nothing = Transcript {
            ended: Ended::Time,
            ..Transcript::default()
        };
        assert!(!ends_well(&Chat::Read(nothing)));
        assert!(refused(&crate::sight::NotPlain.into()));
        assert!(refused(&Refused("no".into()).into()));
        assert!(!refused(&anyhow::anyhow!("no")));
    }
}
