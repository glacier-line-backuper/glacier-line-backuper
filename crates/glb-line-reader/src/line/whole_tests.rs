//! Whole runs over a made-up app: a list of chats, each a list of rows that grows, jumps and
//! fetches as LINE's does, read from the outside as a run reads LINE.

use super::*;
use crate::control::Control;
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
            return Ok(self
                .chats
                .iter()
                .enumerate()
                .map(|(at, chat)| {
                    let place = Frame {
                        y: list.y + at as f64 * 40.0,
                        height: 40.0,
                        ..list
                    };
                    let label = format!("{}, 最後一則, 下午 9:41", chat.title);
                    let button = node(Role::Button, &label, place, at + 1, vec![]);
                    node(Role::Row, "", place, 0, vec![button])
                })
                .collect());
        }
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

    fn press(&mut self, handle: usize) -> Result<()> {
        if handle > 0 && self.broken != Some(handle - 1) {
            self.open = Some(handle - 1);
            self.opened.push(handle - 1);
            self.back = 0.0;
            self.fetched = self.chats[handle - 1].rows.len().min(40);
        } else if handle > 0 {
            anyhow::bail!("this chat does not open");
        }
        Ok(())
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        if list.x < LIST.x || self.open.is_none() {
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
            limit: 100,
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
    let (app, chats) = read_with_memory(Some(0), 150 / looks.max(1) + 1);
    assert!(app.restarts.unwrap() > 0);
    assert_eq!(chats.len(), 3);
    for chat in &chats {
        assert!(matches!(chat, Chat::Read(t) if t.reached_start), "{chat:?}");
    }
}

#[test]
fn a_line_that_is_full_and_not_started_again_ends_the_run_with_what_was_read() {
    let mut app = App::new(three_chats(), Manners::default(), 9);
    app.memory.set(90);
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
