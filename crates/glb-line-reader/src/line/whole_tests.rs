//! Whole runs over a made-up app: a list of chats, each a list of rows that grows, jumps and
//! fetches as LINE's does, read from the outside as a run reads LINE.

use super::chats::key_of;
use super::*;
use crate::control::Control;
use chrono::NaiveTime;
use std::cell::Cell;
use std::rc::Rc;

/// Numbers that are the same in every run (xorshift).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % sides
    }
}

/// What a line of a chat says: day, time where LINE shows one, sender, text.
type Said = (NaiveDate, Option<String>, Option<String>, String);

struct MadeUpChat {
    title: String,
    /// What its row in the list of chats says after the title.
    last: String,
    rows: Vec<(String, f64)>,
    said: Vec<Said>,
}

/// How LINE behaves in a run.
#[derive(Clone, Copy, Default)]
struct Manners {
    /// The list tells its rows in view or not, as far as they are fetched.
    tells_all: bool,
    /// Rows grow while they are looked at (a link gets its card, a photo its height).
    grows: bool,
    /// The list goes further than it was asked to, by more than it shows.
    jumps: bool,
}

struct App {
    chats: Vec<MadeUpChat>,
    open: Option<usize>,
    opened: Vec<usize>,
    /// How far the open list stands above its newest end.
    back: f64,
    /// How many of its rows, from the newest on, are there.
    fetched: usize,
    manners: Manners,
    dice: Dice,
    /// How much of LINE's memory is used, and whether it can be started again.
    memory: Rc<Cell<u64>>,
    each_look: u64,
    restarts: Option<usize>,
    /// The list of chats does not open this one.
    broken: Option<usize>,
    /// The list takes the press for this one, and nothing comes of it.
    deaf: Option<usize>,
    /// The row that is drawn with a mark of unread messages, whatever its elements tell.
    marked: Option<usize>,
    /// Whether the pictures of the rows tell nothing of such marks.
    blurred: bool,
    /// How many chats the list shows at a time, and the first of them that is in view now.
    shows: usize,
    first: usize,
    /// So many turns of the wheel the list of chats does not answer after a chat was opened.
    sleepy: usize,
    sleeps: usize,
    /// Every so many looks at the list of chats it tells none of them (0: it always does).
    blank_each: usize,
    list_looks: usize,
    /// Its search goes to a day.
    has_calendar: bool,
    /// How many rows are there when a chat is opened.
    fetched_at_first: usize,
    /// How often an open chat was looked at.
    looks: usize,
    /// It saves the first so many chats as text, and the open one is closed by that.
    saves: usize,
    /// This one does not open again after it was saved.
    lost: Option<usize>,
}

const CHATS: Frame = Frame {
    x: 0.0,
    y: 50.0,
    width: 190.0,
    height: 600.0,
};
const LIST: Frame = Frame {
    x: 200.0,
    y: 50.0,
    width: 400.0,
    height: 600.0,
};

fn node(role: Role, label: &str, frame: Frame, handle: usize, children: Vec<Node>) -> Node {
    Node {
        role,
        native_role: String::new(),
        label: label.to_string(),
        value: String::new(),
        frame,
        handle,
        children,
    }
}

/// A chat of so many messages, many of which say the same as others near them.
fn made_up_chat(title: &str, messages: usize, dice: &mut Dice) -> MadeUpChat {
    let mut day = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
    let mut minute = 13 * 60;
    let (mut rows, mut said) = (Vec::new(), Vec::new());
    let words = ["好", "收到", "明天見", "哈哈哈", "[貼圖]"];
    let who = ["Alice", "Bob", "Carol"];
    let divider = |day: NaiveDate| (day.format("%Y年%-m月%-d日").to_string(), 24.0);
    rows.push(divider(day));
    for n in 0..messages {
        minute += dice.roll(3) as u32;
        if minute >= 23 * 60 || dice.roll(40) == 0 {
            day += chrono::Duration::days(1 + dice.roll(3) as i64);
            minute = 13 * 60;
            rows.push(divider(day));
        }
        if dice.roll(25) == 0 {
            let text = format!("{}已收回訊息", who[dice.roll(3) as usize]);
            rows.push((text.clone(), 28.0));
            said.push((day, None, None, text));
        }
        let text = match dice.roll(3) {
            0 => words[dice.roll(5) as usize].to_string(),
            _ => format!("第{n}則訊息"),
        };
        let sender = who[dice.roll(3) as usize];
        let clock = format!("下午 {}:{:02}", minute / 60 - 12, minute % 60);
        let height = match dice.roll(12) {
            0 => 200.0 + dice.roll(200) as f64,
            1 => 780.0,
            _ => 40.0 + dice.roll(30) as f64,
        };
        rows.push((format!("{sender}, {text}, {clock}"), height));
        said.push((
            day,
            Some(format!("{:02}:{:02}", minute / 60, minute % 60)),
            Some(sender.to_string()),
            text,
        ));
    }
    MadeUpChat {
        title: title.to_string(),
        last: "最後一則, 下午 9:41".to_string(),
        rows,
        said,
    }
}

impl App {
    fn new(chats: Vec<MadeUpChat>, manners: Manners, seed: u64) -> Self {
        Self {
            chats,
            open: None,
            opened: Vec::new(),
            back: 0.0,
            fetched: 0,
            manners,
            dice: Dice(seed | 1),
            memory: Rc::default(),
            each_look: 0,
            restarts: None,
            broken: None,
            deaf: None,
            marked: None,
            blurred: false,
            shows: usize::MAX,
            first: 0,
            sleepy: 0,
            sleeps: 0,
            blank_each: 0,
            list_looks: 0,
            has_calendar: false,
            fetched_at_first: 40,
            looks: 0,
            saves: 0,
            lost: None,
        }
    }

    fn there(&self) -> &[(String, f64)] {
        let rows = &self.chats[self.open.expect("an open chat")].rows;
        &rows[rows.len() - self.fetched..]
    }

    fn frames(&self) -> Vec<Frame> {
        let there = self.there();
        let mut y = LIST.bottom() + self.back - there.iter().map(|row| row.1).sum::<f64>();
        there
            .iter()
            .map(|(_, height)| {
                let frame = Frame {
                    y,
                    height: *height,
                    ..LIST
                };
                y += height;
                frame
            })
            .collect()
    }
}

impl Screen for App {
    fn tells_all_rows(&self) -> bool {
        self.manners.tells_all
    }

    fn read(&mut self) -> Result<Node> {
        let whole = Frame {
            x: 0.0,
            y: 0.0,
            width: 600.0,
            height: 700.0,
        };
        let mut parts = vec![node(Role::List, "", CHATS, 0, vec![])];
        if let Some(open) = self.open {
            let title = Frame {
                y: 15.0,
                height: 20.0,
                ..LIST
            };
            let name = self.chats[open].title.clone();
            parts.push(node(Role::Button, &name, title, 0, vec![]));
            parts.push(node(Role::List, "", LIST, 0, vec![]));
        }
        Ok(node(Role::Window, "", whole, 0, parts))
    }

    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        if list.x < LIST.x {
            self.list_looks += 1;
            if self.blank_each > 0 && self.list_looks.is_multiple_of(self.blank_each) {
                return Ok(Vec::new());
            }
            return Ok(self
                .chats
                .iter()
                .enumerate()
                .skip(self.first)
                .take(self.shows)
                .map(|(at, chat)| {
                    let place = Frame {
                        y: list.y + (at - self.first) as f64 * 40.0,
                        height: 40.0,
                        ..list
                    };
                    let label = format!("{}, {}", chat.title, chat.last);
                    let button = node(Role::Button, &label, place, at + 1, vec![]);
                    node(Role::Row, "", place, 0, vec![button])
                })
                .collect());
        }
        self.looks += 1;
        self.memory.set(self.memory.get() + self.each_look);
        if self.manners.grows && self.dice.roll(4) == 0 {
            // A row in view grows: what is older goes up, what is newer stays.
            let at = self
                .frames()
                .iter()
                .position(|frame| frame.y > list.y + 50.0 && frame.bottom() < list.bottom());
            if let (Some(at), Some(open)) = (at, self.open) {
                let more = 30.0 + self.dice.roll(120) as f64;
                let first = self.chats[open].rows.len() - self.fetched;
                if self.chats[open].rows[first + at].1 < 70.0 {
                    self.chats[open].rows[first + at].1 += more;
                }
            }
        }
        let frames = self.frames();
        let told = |frame: &Frame| {
            self.manners.tells_all || (frame.y < list.bottom() && frame.bottom() > list.y)
        };
        Ok(self
            .there()
            .iter()
            .zip(&frames)
            .filter(|(_, frame)| told(frame))
            .map(|((text, _), frame)| {
                let words = node(Role::Text, text, *frame, 0, vec![]);
                node(Role::Row, "", *frame, 0, vec![words])
            })
            .collect())
    }

    fn save_chat(
        &mut self,
        folder: &std::path::Path,
        name: &str,
    ) -> Result<Option<std::path::PathBuf>> {
        if self.open.is_none_or(|open| open >= self.saves) {
            return Ok(None);
        }
        let file = folder.join(format!("{name}.txt"));
        std::fs::write(&file, "")?;
        if self.open.is_some() && self.open == self.lost {
            self.broken = self.lost;
        }
        // The list of chats goes on a little by itself, past the one that is open.
        let last = self.chats.len().saturating_sub(self.shows);
        self.first = self.open.map_or(self.first, |open| open + 1).min(last);
        self.open = None;
        Ok(Some(file))
    }

    fn draws_unread(&mut self, row: usize) -> Option<bool> {
        (!self.blurred).then_some(self.marked == Some(row))
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        if handle > 0 && self.deaf == Some(handle - 1) {
            return Ok(());
        }
        if handle > 0 && self.broken != Some(handle - 1) {
            self.open = Some(handle - 1);
            self.opened.push(handle - 1);
            // LINE moves its list of chats by itself when one is opened.
            self.first = self.first.saturating_sub(2);
            self.sleeps = self.sleepy;
            self.back = 0.0;
            self.fetched = self.chats[handle - 1].rows.len().min(self.fetched_at_first);
        } else if handle > 0 {
            anyhow::bail!("this chat does not open");
        }
        Ok(())
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        if list.x < LIST.x {
            if self.sleeps > 0 {
                self.sleeps -= 1;
                return Ok(true);
            }
            let by = (distance.abs() / 40.0) as usize;
            let last = self.chats.len().saturating_sub(self.shows);
            self.first = if distance > 0.0 {
                self.first.saturating_sub(by)
            } else {
                (self.first + by).min(last)
            };
            return Ok(true);
        }
        if self.open.is_none() {
            return Ok(true);
        }
        let mut goes = distance * (0.6 + self.dice.roll(41) as f64 / 100.0);
        if self.manners.jumps && distance > 0.0 && self.dice.roll(12) == 0 {
            goes += list.height * 1.5;
        }
        let high: f64 = self.there().iter().map(|row| row.1).sum();
        self.back = (self.back + goes).clamp(0.0, (high - list.height).max(0.0));
        // At its upper end the list fetches what is older.
        let all = self.chats[self.open.unwrap_or(0)].rows.len();
        if self.back >= high - list.height - 1.0 {
            self.fetched = (self.fetched + 25).min(all);
        }
        Ok(true)
    }

    fn start_anew(&mut self) -> Result<bool> {
        let Some(times) = self.restarts else {
            return Ok(false);
        };
        self.restarts = Some(times + 1);
        self.memory.set(0);
        self.open = None;
        Ok(true)
    }

    fn go_to_day(&mut self, day: NaiveDate) -> Result<bool> {
        let open = self.open.expect("an open chat");
        let divider = day.format("%Y年%-m月%-d日").to_string();
        let rows = &self.chats[open].rows;
        let at = rows.iter().position(|row| row.0 == divider);
        let Some(at) = at.filter(|_| self.has_calendar) else {
            return Ok(false);
        };
        // The divider stands a little under the upper edge, with some of what is older there.
        self.fetched = (rows.len() - at + 10).min(rows.len());
        let newer: f64 = rows[at..].iter().map(|row| row.1).sum();
        self.back = (newer - LIST.height + 60.0).max(0.0);
        Ok(true)
    }

    fn waits_for_rest(&self) -> bool {
        true
    }

    fn today(&self) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()
    }

    fn describe(&self) -> String {
        "a made-up app".to_string()
    }
}

/// How many lines of `truth` are not in `read` in their order, and how many of `read` are
/// none of them.
fn compared(truth: &[Said], read: &[Said]) -> (usize, usize) {
    let mut row = vec![0usize; read.len() + 1];
    for said in truth {
        let mut corner = 0;
        for (at, other) in read.iter().enumerate() {
            let above = row[at + 1];
            row[at + 1] = if said == other {
                corner + 1
            } else {
                above.max(row[at])
            };
            corner = above;
        }
    }
    let both = row[read.len()];
    (truth.len() - both, read.len() - both)
}

fn said(transcript: &Transcript) -> Vec<Said> {
    transcript
        .lines
        .iter()
        .map(|line| {
            (
                line.date,
                line.time.clone(),
                line.sender.clone(),
                line.text.clone(),
            )
        })
        .collect()
}

fn run(app: &mut App, options: ChatsOptions) -> (Vec<Chat>, Result<usize>) {
    let mut chats = Vec::new();
    let read =
        Chats::new(app, "line-test", options, Arc::new(Control::default())).read_all(|chat| {
            chats.push(chat);
            Ok(())
        });
    (chats, read)
}

fn by_the_tree() -> ChatsOptions {
    ChatsOptions {
        saving: Saving::Never,
        tree: true,
        ..ChatsOptions::default()
    }
}

/// So many made-up chats read by a run: lines there were, lost, too many, and the chats that
/// lost some without a word.
fn read_many(chats: u64, manners: Manners) -> (usize, usize, usize, usize) {
    let mut sums = (0, 0, 0, 0);
    for seed in 0..chats {
        let chat = made_up_chat("讀書會", 120, &mut Dice(seed * 7919 + 13));
        let truth = chat.said.clone();
        let mut app = App::new(vec![chat], manners, seed * 31 + 5);
        let (read, outcome) = run(&mut app, by_the_tree());
        assert_eq!(outcome.unwrap(), 1);
        let [Chat::Read(transcript)] = read.as_slice() else {
            panic!("one chat is one reading")
        };
        assert_eq!((transcript.method, transcript.format), ("tree", FORMAT));
        let (lost, extra) = compared(&truth, &said(transcript));
        sums.0 += truth.len();
        sums.1 += lost;
        sums.2 += extra;
        sums.3 += usize::from(lost > 0 && transcript.gaps == 0 && transcript.reached_start);
    }
    sums
}

#[test]
fn a_list_that_goes_its_own_way_is_read_whole() {
    let jumps = Manners {
        jumps: true,
        ..Manners::default()
    };
    for manners in [Manners::default(), jumps] {
        let (lines, lost, extra, _) = read_many(8, manners);
        assert!(lines > 800);
        assert_eq!((lost, extra), (0, 0));
    }
}

#[test]
fn a_list_that_tells_all_its_rows_is_read_whole_while_they_grow() {
    for grows in [false, true] {
        let manners = Manners {
            tells_all: true,
            grows,
            jumps: false,
        };
        let (_, lost, extra, _) = read_many(8, manners);
        assert_eq!((lost, extra), (0, 0));
    }
}

/// The joiner this one took the place of wrote 171 lines of 1494 twice on these chats.
#[test]
fn rows_that_grow_while_they_are_read_lose_nothing_and_double_next_to_nothing() {
    let manners = Manners {
        grows: true,
        ..Manners::default()
    };
    let (lines, lost, extra, silent) = read_many(12, manners);
    assert_eq!((lost, silent), (0, 0));
    assert!(extra * 100 <= lines, "{extra} of {lines} twice");
}

fn three_chats() -> Vec<MadeUpChat> {
    let mut dice = Dice(77);
    ["一", "二", "三"]
        .map(|title| made_up_chat(title, 60, &mut dice))
        .into()
}

struct Meter(Rc<Cell<u64>>);

impl Beside for Meter {
    fn memory(&mut self) -> Option<super::Memory> {
        Some(super::Memory {
            used: self.0.get(),
            limit: 100_000,
        })
    }

    fn chat_in_front(&mut self) -> Option<bool> {
        Some(true)
    }
}

#[test]
fn a_chat_that_fails_does_not_end_the_run() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.broken = Some(1);
    let (read, outcome) = run(&mut app, by_the_tree());
    assert_eq!(outcome.unwrap(), 2);
    assert!(matches!(&read[0], Chat::Read(t) if t.title == "一" && t.reached_start));
    assert!(matches!(&read[1], Chat::Failed { title, method: None, .. } if title == "二"));
    assert!(matches!(&read[2], Chat::Read(t) if t.title == "三" && t.reached_start));
}

#[test]
fn all_chats_are_read_wherever_the_list_stood_and_however_it_moves_by_itself() {
    let mut dice = Dice(31);
    let chats = (0..40).map(|n| made_up_chat(&format!("聊天{n}"), 12, &mut dice));
    let mut app = App::new(chats.collect(), Manners::default(), 9);
    (app.shows, app.first, app.sleepy, app.blank_each) = (15, 22, 2, 3);
    let (read, outcome) = run(&mut app, by_the_tree());
    let failed: Vec<_> = (read.iter())
        .filter(|chat| matches!(chat, Chat::Failed { .. }))
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(outcome.unwrap(), 40);
    assert_eq!(app.opened, (0..40).collect::<Vec<_>>());
}

#[test]
fn a_list_that_tells_no_chat_is_not_one_that_was_read() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.blank_each = 1;
    let error = run(&mut app, by_the_tree()).1.unwrap_err();
    assert!(error.to_string().contains("told no chat"), "{error:#}");
}

#[test]
fn a_chat_left_open_is_not_taken_for_the_one_asked_for() {
    let folder = tempfile::tempdir().unwrap();
    let options = || ChatsOptions {
        known: Some(folder.path().join("known.json")),
        ..by_the_tree()
    };
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.deaf = Some(1);
    let (read, outcome) = run(&mut app, options());
    assert_eq!(outcome.unwrap(), 2);
    assert!(matches!(&read[1], Chat::Failed { title, method: None, .. } if title == "二"));
    // It was not read, so the next run asks for it again, and for it alone.
    app.deaf = None;
    let (read, outcome) = run(&mut app, options());
    assert_eq!(outcome.unwrap(), 1);
    assert!(matches!(&read[0], Chat::Read(t) if t.title == "二" && t.reached_start));
}

#[test]
fn a_run_goes_on_where_the_one_before_it_ended() {
    let folder = tempfile::tempdir().unwrap();
    let options = |most, ways: &str| ChatsOptions {
        known: Some(folder.path().join("known.json")),
        ways: ways.to_string(),
        max_chats: most,
        ..by_the_tree()
    };
    let mut app = App::new(three_chats(), Manners::default(), 9);
    run(&mut app, options(Some(1), "")).1.unwrap();
    assert_eq!(app.opened, [0]);
    run(&mut app, options(None, "")).1.unwrap();
    assert_eq!(app.opened, [0, 1, 2]);
    run(&mut app, options(None, "")).1.unwrap();
    assert_eq!(app.opened, [0, 1, 2]);
    // Read in another way they are read anew.
    run(&mut app, options(None, "picture")).1.unwrap();
    assert_eq!(app.opened, [0, 1, 2, 0, 1, 2]);
}

/// Read three chats of which each fills four tenths of LINE's memory or more.
fn read_with_memory(restarts: Option<usize>, each_look: u64) -> (App, Vec<Chat>) {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.each_look = each_look;
    app.restarts = restarts;
    let used = Rc::clone(&app.memory);
    let mut chats = Vec::new();
    Chats::new(&mut app, "line-test", by_the_tree(), Arc::default())
        .beside(Box::new(move || {
            Ok(Box::new(Meter(Rc::clone(&used))) as Box<dyn Beside>)
        }))
        .read_all(|chat| {
            chats.push(chat);
            Ok(())
        })
        .unwrap();
    (app, chats)
}

#[test]
fn where_the_chats_before_filled_lines_memory_it_is_started_again() {
    let looks = {
        let (app, _) = read_with_memory(None, 1);
        app.memory.get()
    };
    // One chat fits, two do not.
    let (app, chats) = read_with_memory(Some(0), 150_000 / looks.max(1));
    assert!(app.restarts.unwrap() > 0);
    assert_eq!(chats.len(), 3);
    for chat in &chats {
        assert!(matches!(chat, Chat::Read(t) if t.reached_start), "{chat:?}");
    }
}

/// Read one long chat of which LINE's memory holds only a part.
fn read_in_parts(has_calendar: bool, manners: Manners, seed: u64) -> (App, Transcript) {
    let chats = vec![made_up_chat("長", 900, &mut Dice(seed))];
    let mut app = App::new(chats, manners, seed);
    app.each_look = 400;
    app.restarts = Some(0);
    app.has_calendar = has_calendar;
    let used = Rc::clone(&app.memory);
    let mut read = Vec::new();
    Chats::new(&mut app, "line-test", by_the_tree(), Arc::default())
        .beside(Box::new(move || {
            Ok(Box::new(Meter(Rc::clone(&used))) as Box<dyn Beside>)
        }))
        .read_all(|chat| {
            read.push(chat);
            Ok(())
        })
        .unwrap();
    let Some(Chat::Read(transcript)) = read.pop() else {
        panic!("one chat is read");
    };
    (app, transcript)
}

#[test]
fn a_chat_longer_than_lines_memory_is_read_in_parts_that_meet() {
    let mut most = 0;
    for seed in 1..8 {
        let (app, read) = read_in_parts(true, Manners::default(), seed);
        assert!(app.restarts.unwrap() > 0, "{seed}");
        most = most.max(app.restarts.unwrap());
        assert!(read.reached_start, "{seed}: {:?}", read.ended);
        assert_eq!(read.gaps, 0, "{seed}");
        let said: Vec<_> = app.chats[0].said.iter().map(|said| &said.3).collect();
        let had: Vec<_> = read.lines.iter().map(|line| &line.text).collect();
        assert_eq!(had, said, "{seed}");
    }
    assert!(most > 1, "some are read in more than two parts");
    // Where LINE cannot be taken to a day, what fits is kept, and that it is not all is said.
    let (_, read) = read_in_parts(false, Manners::default(), 3);
    assert!(read.ended == Ended::Memory && !read.reached_start && !read.lines.is_empty());
}

#[test]
fn a_day_longer_than_the_time_allowed_is_kept_and_tried_again() {
    let folder = tempfile::tempdir().unwrap();
    let options = |time| ChatsOptions {
        known: Some(folder.path().join("known.json")),
        per_chat: time,
        ..by_the_tree()
    };
    for tells_all in [false, true] {
        let manners = Manners {
            tells_all,
            ..Manners::default()
        };
        // One day of many messages: the first look shows a few of them.
        let mut chat = made_up_chat("一", 300, &mut Dice(5));
        let is_divider = |row: &(String, f64)| row.0.starts_with("2026年");
        let longest = chat.rows.chunk_by(|_, next| !is_divider(next));
        chat.rows = longest.max_by_key(|day| day.len()).unwrap().to_vec();
        let mut app = App::new(vec![chat], manners, 9);
        app.fetched_at_first = 15;
        let rows = app.chats[0].rows.len();
        assert!(rows > 30, "{rows}");
        // In the list its latest message is of today.
        let today = Screen::today(&app);
        let (read, outcome) = run(&mut app, options(Some(Duration::ZERO)));
        outcome.unwrap();
        let Chat::Read(part) = &read[0] else {
            panic!("{:?}", read[0]);
        };
        assert!(!part.lines.is_empty() && part.lines.iter().all(|line| line.date == today));
        assert!(part.ended == Ended::Time && part.read_back_to.is_none());
        // It is not taken for read; once it was read whole, it is.
        let (read, _) = run(&mut app, options(None));
        assert!(
            matches!(&read[0], Chat::Read(t) if t.reached_start),
            "{tells_all}"
        );
        assert!(run(&mut app, options(None)).0.is_empty());
        std::fs::remove_file(folder.path().join("known.json")).unwrap();
    }
}

#[test]
fn parts_that_do_not_meet_are_kept_with_a_gap_between_them() {
    let line = |day: u32, time: &str, text: &str| Line {
        date: NaiveDate::from_ymd_opt(2026, 3, day).unwrap(),
        time: Some(time.to_string()),
        sender: Some("Alice".to_string()),
        text: text.to_string(),
        ..Line::default()
    };
    let read = |lines: Vec<Line>| Transcript {
        title: "一".to_string(),
        gaps: 1,
        lines,
        ..Transcript::default()
    };
    let newer = || {
        read(vec![
            line(5, "09:00", "a"),
            line(5, "09:01", "b"),
            line(6, "09:00", "c"),
        ])
    };
    let older = read(vec![
        line(4, "10:00", "z"),
        line(5, "09:00", "a"),
        line(5, "09:01", "b"),
    ]);
    let whole = super::join(newer(), older).unwrap();
    let said: Vec<_> = whole.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        (said.as_slice(), whole.gaps),
        (&["z", "a", "b", "c"][..], 2)
    );
    // A sender told differently, or a message that came late to its place, is no reason.
    let mut other = line(5, "09:00", "a");
    other.sender = Some(String::new());
    let late = vec![
        line(4, "10:00", "z"),
        line(5, "08:59", "y"),
        other,
        line(5, "09:01", "b"),
    ];
    let whole = super::join(newer(), read(late)).unwrap();
    assert_eq!((whole.lines.len(), whole.gaps), (4, 2));
    // What does not meet is kept, and that something may be missing there is said.
    for apart in [
        // It ends before the day the newer part begins with.
        vec![line(4, "10:00", "z")],
        // That day begins with something else there.
        vec![
            line(4, "10:00", "z"),
            line(5, "09:00", "x"),
            line(5, "09:01", "y"),
        ],
    ] {
        let whole = super::join(newer(), read(apart)).unwrap();
        assert_eq!((whole.lines.len(), whole.gaps), (4, 3));
        let told: Vec<_> = whole.lines.iter().map(|line| line.gap_before).collect();
        assert_eq!(told, [false, true, false, false]);
    }
    // Nothing older in it.
    for nothing in [vec![line(5, "09:00", "a"), line(5, "09:01", "b")], vec![]] {
        let left = super::join(newer(), read(nothing)).unwrap_err();
        assert_eq!((left.lines.len(), left.gaps), (3, 1));
    }
}

#[test]
fn a_line_that_is_full_and_not_started_again_ends_the_run_with_what_was_read() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.memory.set(90_000);
    let used = Rc::clone(&app.memory);
    let mut chats = Vec::new();
    let mut reader = Chats::new(&mut app, "line-test", by_the_tree(), Arc::default()).beside(
        Box::new(move || Ok(Box::new(Meter(Rc::clone(&used))) as Box<dyn Beside>)),
    );
    reader
        .read_all(|chat| {
            chats.push(chat);
            Ok(())
        })
        .unwrap();
    assert!(reader.line_is_full());
    // What was not come to is told.
    assert_eq!((reader.why_over(), reader.not_reached()), (Over::Full, 2));
    assert!(!reader.whole_list());
    assert_eq!(chats.len(), 1);
    assert!(matches!(&chats[0], Chat::Read(t) if t.ended == Ended::Memory && !t.reached_start));
}

#[test]
fn a_second_way_is_a_reading_of_its_own_and_its_failure_leaves_the_first() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    let mut asked = 0;
    let mut chats = Vec::new();
    Chats::new(&mut app, "line-test", by_the_tree(), Arc::default())
        .from_pictures(Box::new(|| {
            asked += 1;
            if asked == 2 {
                return Err(crate::sight::NotPlain.into());
            }
            let mut other = App::new(three_chats(), Manners::default(), 5);
            other.press(asked)?;
            Ok(Box::new(other))
        }))
        .read_all(|chat| {
            chats.push(chat);
            Ok(())
        })
        .unwrap();
    assert_eq!(chats.len(), 6);
    assert!(matches!(&chats[1], Chat::Read(t) if t.title == "一" && !t.lines.is_empty()));
    assert!(matches!(&chats[2], Chat::Read(t) if t.title == "二"));
    assert!(
        matches!(&chats[3], Chat::Failed { title, method: Some("picture"), .. } if title == "二")
    );
    assert!(matches!(&chats[5], Chat::Read(t) if t.title == "三"));
}

#[test]
fn a_chat_closed_by_saving_it_is_opened_again_and_what_was_saved_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let options = || ChatsOptions {
        saving: Saving::Beside,
        folder: folder.path().to_path_buf(),
        known: Some(folder.path().join("known.json")),
        ..by_the_tree()
    };
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.saves = 3;
    app.lost = Some(0);
    let (chats, outcome) = run(&mut app, options());
    assert_eq!(outcome.unwrap(), 3);
    assert_eq!(chats.len(), 6);
    assert!(matches!(&chats[0], Chat::Saved { title, .. } if title == "一"));
    assert!(matches!(&chats[1], Chat::Failed { title, method: Some("tree"), .. } if title == "一"));
    assert!(matches!(&chats[3], Chat::Read(t) if t.title == "二" && !t.lines.is_empty()));
    assert!(matches!(&chats[5], Chat::Read(t) if t.title == "三" && !t.lines.is_empty()));
    // Its window was not read, so the next run does that.
    (app.lost, app.broken) = (None, None);
    let (chats, outcome) = run(&mut app, options());
    assert_eq!(outcome.unwrap(), 1);
    assert!(matches!(&chats[1], Chat::Read(t) if t.title == "一" && !t.lines.is_empty()));
}

#[test]
fn a_chat_closed_by_saving_it_is_found_again_above_where_the_list_stands() {
    let folder = tempfile::tempdir().unwrap();
    let options = ChatsOptions {
        saving: Saving::Beside,
        folder: folder.path().to_path_buf(),
        ..by_the_tree()
    };
    let mut dice = Dice(5);
    let chats = (0..18).map(|n| made_up_chat(&format!("第{n}個"), 4, &mut dice));
    let mut app = App::new(chats.collect(), Manners::default(), 9);
    app.saves = 2;
    // (As many as the list has room for.)
    app.shows = 15;
    let (chats, outcome) = run(&mut app, options);
    assert_eq!(outcome.unwrap(), 18);
    let read = |chat: &&Chat| matches!(chat, Chat::Read(t) if !t.lines.is_empty());
    assert_eq!(chats.iter().filter(read).count(), 18);
}

#[test]
fn chats_kept_from_pictures_alone_are_refused_one_by_one() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    let mut chats = Vec::new();
    let options = ChatsOptions {
        saving: Saving::Never,
        ..ChatsOptions::default()
    };
    // Three refusals in a row are no sign that LINE cannot be read.
    let read = Chats::new(&mut app, "line-test", options, Arc::default())
        .from_pictures(Box::new(|| Err(crate::sight::NotPlain.into())))
        .read_all(|chat| {
            chats.push(chat);
            Ok(())
        });
    assert_eq!(read.unwrap(), 0);
    assert_eq!(chats.len(), 3);
    assert!(chats.iter().all(|c| matches!(c, Chat::Failed { .. })));
}

/// Chats without members: one title, each with what its row says.
fn same_title(rows: &[&str]) -> Vec<MadeUpChat> {
    let mut dice = Dice(41);
    rows.iter()
        .map(|last| {
            let mut chat = made_up_chat("無成員", 20, &mut dice);
            chat.last = (*last).to_string();
            chat
        })
        .collect()
}

#[test]
fn chats_that_look_alike_are_each_read() {
    let folder = tempfile::tempdir().unwrap();
    let options = || ChatsOptions {
        known: Some(folder.path().join("known.json")),
        ..by_the_tree()
    };
    let alike = "好, 2026/12/20";
    let mut app = App::new(
        same_title(&[alike, alike, "哈, 2026/12/2"]),
        Manners::default(),
        9,
    );
    assert_eq!(run(&mut app, options()).1.unwrap(), 3);
    assert_eq!(app.opened, [0, 1, 2]);

    // The two alone are known again; a third one that looks like them is not passed over.
    std::fs::remove_file(folder.path().join("known.json")).unwrap();
    let mut app = App::new(same_title(&[alike, alike]), Manners::default(), 9);
    run(&mut app, options()).1.unwrap();
    run(&mut app, options()).1.unwrap();
    assert_eq!(app.opened, [0, 1]);
    let mut app = App::new(same_title(&[alike, alike, alike]), Manners::default(), 9);
    run(&mut app, options()).1.unwrap();
    assert_eq!(app.opened, [0, 1, 2]);

    // Of two that look alike the first failed: none of them is taken for read.
    std::fs::remove_file(folder.path().join("known.json")).unwrap();
    let mut app = App::new(same_title(&[alike, alike]), Manners::default(), 9);
    app.broken = Some(0);
    assert_eq!(run(&mut app, options()).1.unwrap(), 1);
    app.broken = None;
    assert_eq!(run(&mut app, options()).1.unwrap(), 2);
}

#[test]
fn chats_asked_for_by_a_title_are_all_that_have_it() {
    let mut app = App::new(
        same_title(&["好, 2026/12/20", "哈, 2026/12/2"]),
        Manners::default(),
        9,
    );
    let options = ChatsOptions {
        only: vec!["無成員".to_string(), "沒有這個".to_string()],
        ..by_the_tree()
    };
    let mut reader = Chats::new(&mut app, "line-test", options, Arc::default());
    assert_eq!(reader.read_all(|_| Ok(())).unwrap(), 2);
    // One title no chat has.
    assert_eq!((reader.not_reached(), reader.whole_list()), (1, true));
}

#[test]
fn what_a_run_did_not_read_is_counted() {
    let told = |rows: &[&str], options: ChatsOptions, broken| {
        let mut app = App::new(same_title(rows), Manners::default(), 9);
        app.broken = broken;
        // So that the numbers may be of unread messages.
        app.blurred = true;
        let mut reader = Chats::new(&mut app, "line-test", options, Arc::default());
        let read = reader.read_all(|_| Ok(())).unwrap();
        (
            read,
            reader.left_out(),
            reader.left_unread(),
            reader.not_reached(),
            reader.why_over(),
        )
    };
    let unread = || ChatsOptions {
        skip_unread: true,
        ..by_the_tree()
    };
    let rows = [
        "3, 好, 2026/12/20",
        "3, 好, 2026/12/20",
        "哈, 2026/12/2",
        "嗯, 2026/12/1",
    ];
    assert_eq!(told(&rows, unread(), Some(2)), (1, 1, 2, 0, Over::Done));
    let one = ChatsOptions {
        max_chats: Some(1),
        ..unread()
    };
    assert_eq!(told(&rows, one, None), (1, 0, 2, 1, Over::Enough));
}

#[test]
fn a_chat_that_is_written_in_again_during_the_run_is_not_read_without_end() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    let mut reader = Chats::new(&mut app, "line-test", by_the_tree(), Arc::default());
    let row = |label: &str| ChatRow::of_label(1, label);
    let before = row("一, 好, 下午 1:00");
    assert_eq!(reader.left(std::slice::from_ref(&before)).len(), 1);
    reader.opened.insert(key_of(&before), 1);
    reader.begun = NaiveTime::from_hms_opt(13, 30, 0).unwrap();
    assert!(reader.left(&[row("一, 又一則, 下午 1:31")]).is_empty());
    assert_eq!(reader.not_told_apart(), 0);
    // Another chat of the name, last written in before the run, is one to read.
    let two = [row("一, 又一則, 下午 1:31"), row("一, 嗯, 2026/12/20")];
    assert_eq!(reader.left(&two).len(), 1);
    // Where two have the name, the row that was written in may be either, and that is told.
    assert_eq!(reader.not_told_apart(), 1);
}

#[test]
fn a_computer_is_not_said_to_have_the_beginning_of_a_chat() {
    let folder = tempfile::tempdir().unwrap();
    let options = || ChatsOptions {
        known: Some(folder.path().join("known.json")),
        ..by_the_tree()
    };
    let mut app = App::new(three_chats(), Manners::default(), 9);
    let mut read = Vec::new();
    for _ in 0..2 {
        Chats::new(&mut app, "line-windows", options(), Arc::default())
            .read_all(|chat| {
                read.push(chat);
                Ok(())
            })
            .unwrap();
    }
    // They are read once: LINE there has no more of them.
    assert_eq!(read.len(), 3);
    for chat in &read {
        let Chat::Read(chat) = chat else {
            panic!("{chat:?}")
        };
        assert!(chat.ended == Ended::ThisComputer && !chat.reached_start);
        assert_eq!(chat.read_back_to, Some(chat.lines[0].date));
    }
}

/// Something is written in a chat, on a day of December or on the last day there is.
fn write_in(chat: &mut MadeUpChat, day: Option<u32>, messages: u32) {
    if let Some(day) = day {
        let day = NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
        let divider = day.format("%Y年%-m月%-d日").to_string();
        chat.rows.push((divider, 24.0));
        chat.said.push((day, None, None, String::new()));
    }
    let day = chat.said.last().unwrap().0;
    chat.said
        .retain(|said| !(said.1.is_none() && said.3.is_empty()));
    let before = chat.said.len();
    for n in 0..messages {
        let (text, minute) = (format!("新的第{}則", before + n as usize), before % 60);
        chat.rows
            .push((format!("Alice, {text}, 下午 11:{minute:02}"), 50.0));
        chat.said.push((
            day,
            Some(format!("23:{minute:02}")),
            Some("Alice".to_string()),
            text,
        ));
    }
    chat.last = format!("新的{}, {}", chat.said.len(), day.format("%Y/%-m/%-d"));
}

#[test]
fn a_chat_that_was_read_is_read_back_to_there_while_another_stays_unread() {
    let folder = tempfile::tempdir().unwrap();
    let options = |known: bool| ChatsOptions {
        known: known.then(|| folder.path().join("known.json")),
        skip_unread: true,
        ..by_the_tree()
    };
    let mut chats: Vec<MadeUpChat> = ["一", "二", "三"]
        .map(|title| made_up_chat(title, 400, &mut Dice(title.len() as u64 + 90)))
        .into();
    for chat in &mut chats {
        write_in(chat, Some(1), 6);
    }
    chats[2].last = "2, 好, 2026/12/1".to_string();
    let mut app = App::new(chats, Manners::default(), 9);
    app.marked = Some(3);
    // What a backup has of each chat after every run, each reading taken in by the days it has.
    let mut stored: Vec<Vec<Said>> = vec![Vec::new(); 3];
    let mut looks = Vec::new();
    for turn in 0..5u32 {
        // On a new day, on the same day, in both chats, in none.
        match turn {
            1 => write_in(&mut app.chats[0], Some(5), 9),
            2 => write_in(&mut app.chats[0], None, 4),
            3 => {
                write_in(&mut app.chats[0], Some(9), 30);
                write_in(&mut app.chats[1], Some(8), 2);
            }
            _ => {}
        }
        (app.looks, app.open) = (0, None);
        app.opened.clear();
        let mut reader = Chats::new(&mut app, "line-test", options(true), Arc::default());
        let mut read = Vec::new();
        reader
            .read_all(|chat| {
                read.push(chat);
                Ok(())
            })
            .unwrap();
        assert_eq!((reader.left_unread(), reader.not_joined()), (1, 0));
        drop(reader);
        for chat in read {
            let Chat::Read(chat) = chat else {
                panic!("{chat:?}")
            };
            assert_eq!(chat.gaps, 0);
            let at = app
                .chats
                .iter()
                .position(|c| c.title == chat.title)
                .unwrap();
            let first = chat.lines[0].date;
            stored[at].retain(|said| said.0 < first);
            stored[at].extend(said(&chat));
        }
        looks.push((app.looks, app.opened.clone()));
        for (at, had) in stored.iter().take(2).enumerate() {
            assert_eq!(had, &app.chats[at].said, "{turn}");
        }
        assert!(stored[2].is_empty());
    }
    let opened: Vec<&[usize]> = looks.iter().map(|look| look.1.as_slice()).collect();
    assert_eq!(opened, [&[0, 1][..], &[0], &[0], &[0, 1], &[]]);
    // A look goes about a third of a screen, and a whole chat takes many.
    let looks: Vec<usize> = looks.iter().map(|look| look.0).collect();
    for later in &looks[1..] {
        assert!(later * 5 < looks[0], "{looks:?}");
    }
}

#[test]
fn a_chat_that_no_longer_has_what_was_read_is_read_whole() {
    let folder = tempfile::tempdir().unwrap();
    let options = || ChatsOptions {
        known: Some(folder.path().join("known.json")),
        ..by_the_tree()
    };
    let mut chat = made_up_chat("一", 200, &mut Dice(5));
    write_in(&mut chat, Some(1), 9);
    let mut app = App::new(vec![chat], Manners::default(), 9);
    run(&mut app, options()).1.unwrap();
    // What it was read up to is gone, and something else stands on that day.
    for at in 0..9 {
        let row = app.chats[0].rows.len() - 1 - at;
        app.chats[0].rows[row].0 = format!("Bob, 別的{at}, 下午 {}:00", 10 - at);
    }
    app.chats[0].last = "別的, 2026/12/1".to_string();
    let mut read = Vec::new();
    let mut reader = Chats::new(&mut app, "line-test", options(), Arc::default());
    reader
        .read_all(|chat| {
            read.push(chat);
            Ok(())
        })
        .unwrap();
    assert_eq!(reader.not_joined(), 1);
    let [Chat::Read(read)] = read.as_slice() else {
        panic!("one reading, not two")
    };
    assert!(read.reached_start && read.gaps == 0 && read.lines.len() > 200);
}

#[test]
fn a_chat_not_read_to_its_beginning_is_not_taken_for_read_back_to_there() {
    let folder = tempfile::tempdir().unwrap();
    let options = |since, time| ChatsOptions {
        known: Some(folder.path().join("known.json")),
        since,
        per_chat: time,
        ..by_the_tree()
    };
    let mut chat = made_up_chat("一", 200, &mut Dice(5));
    write_in(&mut chat, Some(1), 3);
    write_in(&mut chat, Some(3), 3);
    let mut app = App::new(vec![chat], Manners::default(), 9);
    // Some days only, as they were asked for.
    let day = NaiveDate::from_ymd_opt(2026, 12, 2);
    run(&mut app, options(day, None)).1.unwrap();
    write_in(&mut app.chats[0], Some(5), 2);
    let read = run(&mut app, options(None, None)).0;
    assert!(matches!(&read[0], Chat::Read(t) if t.reached_start));
    // From then on what is new is enough, and it says how far it goes back.
    write_in(&mut app.chats[0], Some(7), 2);
    let read = run(&mut app, options(None, None)).0;
    let Chat::Read(new) = &read[0] else { panic!() };
    assert!(new.ended == Ended::Since && !new.reached_start && new.lines.len() == 4);
}

/// LINE names its parts anew, and the reader takes a chat for read: the picture tells better.
#[test]
fn a_mark_only_the_picture_shows_keeps_a_chat_closed() {
    for skip_unread in [true, false] {
        let mut app = App::new(three_chats(), Manners::default(), 9);
        app.marked = Some(2);
        let options = ChatsOptions {
            skip_unread,
            ..by_the_tree()
        };
        let mut reader = Chats::new(&mut app, "line-test", options, Arc::default());
        let (mut read, mut left) = (0, Vec::new());
        reader
            .read_all(|chat| {
                match chat {
                    Chat::Failed { why, .. } => left.push(why),
                    _ => read += 1,
                }
                Ok(())
            })
            .unwrap();
        drop(reader);
        assert_eq!(app.opened.contains(&1), !skip_unread);
        assert_eq!(
            (read, left.len()),
            if skip_unread { (2, 1) } else { (3, 0) }
        );
        assert!(left.iter().all(|why| why.contains("picture of this chat")));
    }
}

/// "Name, 1,234, message, day": the size of a large chat looks like a number of unread messages.
#[test]
fn the_size_of_a_chat_is_not_taken_for_unread_messages() {
    for marked in [None, Some(2)] {
        let mut chats = three_chats();
        chats[1].last = "1,234, 好, 2026/12/1".to_string();
        let mut app = App::new(chats, Manners::default(), 9);
        app.marked = marked;
        let options = ChatsOptions {
            skip_unread: true,
            ..by_the_tree()
        };
        let mut reader = Chats::new(&mut app, "line-test", options, Arc::default());
        let mut read = 0;
        reader
            .read_all(|chat| {
                read += usize::from(!matches!(chat, Chat::Failed { .. }));
                Ok(())
            })
            .unwrap();
        let left = reader.left_unread();
        assert_eq!((read, left), if marked.is_some() { (2, 1) } else { (3, 0) });
        drop(reader);
        assert_eq!(app.opened.contains(&1), marked.is_none());
    }
}

#[test]
fn a_row_cut_off_by_the_edge_of_the_list_is_no_other_chat() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    let mut reader = Chats::new(&mut app, "line-test", by_the_tree(), Arc::default());
    // As a phone tells them: the title for itself, and what the row shows of the last message.
    let row = |title: &str, said: &[&str]| {
        let mut row = ChatRow::of_label(1, title);
        row.title = Some(title.to_string());
        row.fields = said.iter().map(|field| (*field).to_string()).collect();
        row
    };
    let whole = row("一", &["一", "好", "2026/12/20"]);
    let mut cut = whole.clone();
    cut.cut = true;
    // Whether it has unread messages may be what is cut off: it is not opened, whoever asks.
    assert!(reader.open(&cut).is_err());
    let mut unread = whole.clone();
    unread.unread = Some(true);
    reader.options.skip_unread = true;
    assert!(reader.open(&unread).is_err());
    reader.options.skip_unread = false;
    assert!(reader.left(std::slice::from_ref(&cut)).is_empty());
    assert_eq!(reader.not_reached(), 1);
    assert_eq!(reader.left(std::slice::from_ref(&whole)).len(), 1);
    assert_eq!(reader.not_reached(), 0);
    // A row without a last message is a chat like any other, and the same chat with one.
    let bare = row("一", &[]);
    reader.options.skip_unread = true;
    assert!(reader.left(std::slice::from_ref(&bare)).is_empty() && reader.open(&bare).is_err());
    assert_eq!(reader.nothing_shown(), 1);
    // It is read as soon as its row tells more.
    assert_eq!(reader.left(std::slice::from_ref(&whole)).len(), 1);
    assert_eq!(reader.nothing_shown(), 0);
    reader.options.skip_unread = false;
    for (first, then) in [(&whole, &bare), (&bare, &whole)] {
        reader.opened.clear();
        assert_eq!(reader.left(std::slice::from_ref(first)).len(), 1);
        reader.opened.insert(key_of(first), 1);
        assert!(reader.left(std::slice::from_ref(then)).is_empty());
        // Two rows with the title are two chats.
        assert_eq!(reader.left(&[whole.clone(), bare.clone()]).len(), 1);
    }
    reader.opened.clear();
    reader.opened.insert(key_of(&whole), 1);
    // Another chat with the title is one to read.
    let other = row("一", &["一", "嗯", "2026/12/2"]);
    assert_eq!(reader.left(&[whole, other]).len(), 1);
}

#[test]
fn a_row_lower_than_the_others_at_the_edge_is_cut_off_whatever_it_shows() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let row = |y: f64, height: f64| {
        let place = |y| Frame {
            y,
            height: 10.0,
            ..CHATS
        };
        let part = |id: &str, text: &str, y| Node {
            native_role: format!("View#{id}"),
            value: text.to_string(),
            ..node(Role::Text, "", place(y), 0, vec![])
        };
        let parts = vec![
            part("name", "一", y),
            part("last_message", "好", y + 5.0),
            part("date", "2026/12/20", y),
        ];
        node(Role::Row, "", Frame { y, height, ..CHATS }, 0, parts)
    };
    // The list goes from 50 to 650.
    let rows = [
        row(50.0, 72.0),
        row(122.0, 60.0),
        row(182.0, 72.0),
        row(590.0, 60.0),
    ];
    let cut: Vec<bool> = super::chats::rows_of(&rows, CHATS, today)
        .iter()
        .map(ChatRow::is_cut_off)
        .collect();
    assert_eq!(cut, [false, false, false, true]);
}
