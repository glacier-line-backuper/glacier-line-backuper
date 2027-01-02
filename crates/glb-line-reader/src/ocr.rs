//! LINE read from the picture of its screen, by text recognition.
//!
//! The last resort, for the day LINE no longer tells its screen to anybody: nothing is asked of
//! the app but its pixels. A recognizer finds the lines of text in a screenshot and where they
//! are; from where they are the screen is put together again in the shape Android itself
//! tells it (a chat list of rows, a chat of messages with their times), under the names LINE
//! gives those elements. So everything after that is the same code that reads the real thing.
//!
//! Recognized text has mistakes in it, in names and titles as well. What comes from here is a
//! copy to read, not an exact one; the other ways of reading are better wherever they work.

use crate::android::AndroidLine;
use crate::line::parse;
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

/// One line of text found in a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    pub text: String,
    pub frame: Frame,
}

/// Finds the text in a picture.
pub trait Recognizer {
    /// The lines of text in a PNG picture, with their places in pixels.
    fn lines(&mut self, png: &[u8]) -> Result<Vec<TextLine>>;
    /// The same word by word, for whoever knows better than the recognizer what belongs
    /// together.
    fn words(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        self.lines(png)
    }
    /// What the picture says at each of the given places, for a recognizer that reads one
    /// place at a time and cannot tell where on a picture a text is. `None` from the others.
    fn texts_at(&mut self, _png: &[u8], _frames: &[Frame]) -> Result<Option<Vec<String>>> {
        Ok(None)
    }
    /// As [`Recognizer::texts_at`], but each place is read as it is given, with no room
    /// added around it: for places that were cut to measure, one line of text each.
    fn texts_in(&mut self, png: &[u8], frames: &[Frame]) -> Result<Option<Vec<String>>> {
        self.texts_at(png, frames)
    }

    /// As [`Recognizer::texts_at`], of a picture that is there as its dots already, with
    /// `room` dots added around each place.
    fn texts_of(
        &mut self,
        _picture: &crate::vlm::Picture,
        _frames: &[Frame],
        _room: u32,
    ) -> Result<Option<Vec<String>>> {
        Ok(None)
    }

    fn describe(&self) -> String;
}

/// Tesseract, the free recognizer, run as a program: the picture goes in, a table of words
/// comes out.
pub struct Tesseract {
    /// The program and what comes before the arguments given here. Not just `tesseract` where
    /// it runs elsewhere: in a container, on another machine.
    command: Vec<String>,
    languages: String,
}

impl Tesseract {
    /// `command` as on a command line (`tesseract`, or `docker run --rm -i image`);
    /// `languages` as Tesseract names them (`chi_tra+eng`).
    pub fn new(command: &str, languages: &str) -> Result<Self> {
        let command: Vec<String> = command.split_whitespace().map(str::to_string).collect();
        if command.is_empty() {
            bail!("no program for text recognition was named");
        }
        Ok(Self {
            command,
            languages: languages.to_string(),
        })
    }
}

impl Recognizer for Tesseract {
    fn lines(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        Ok(parse_tsv(&self.table(png)?))
    }

    fn words(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        Ok(words_of(&self.table(png)?)
            .into_iter()
            .map(|(_, word)| word)
            .collect())
    }

    fn describe(&self) -> String {
        format!("Tesseract ({})", self.languages)
    }
}

impl Tesseract {
    /// Tesseract's table of the words in a picture.
    fn table(&self, png: &[u8]) -> Result<String> {
        let mut child = Command::new(&self.command[0])
            .args(&self.command[1..])
            // Sparse text: a chat is bubbles all over the picture, not a page.
            .args([
                "stdin",
                "stdout",
                "-l",
                &self.languages,
                "--psm",
                "11",
                "tsv",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| {
                format!(
                    "could not run {} for text recognition. Install Tesseract with the \
                     languages of your chats",
                    self.command[0]
                )
            })?;
        let mut input = child
            .stdin
            .take()
            .context("no way to hand over the picture")?;
        let picture = png.to_vec();
        let writer = std::thread::spawn(move || input.write_all(&picture));
        let out = child.wait_with_output()?;
        let _ = writer.join();
        if !out.status.success() {
            bail!(
                "text recognition failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }
}

/// Whether a character is written without spaces between words (Chinese, Japanese, Korean).
fn is_wide(ch: char) -> bool {
    (ch as u32) >= 0x2E80
}

/// Put two pieces of text together as they were written: words of the Latin kind with a space
/// between them, Chinese and Japanese without.
pub(crate) fn join(left: &mut String, right: &str) {
    let apart = match (left.chars().last(), right.chars().next()) {
        (Some(a), Some(b)) => !is_wide(a) && !is_wide(b),
        _ => false,
    };
    if apart {
        left.push(' ');
    }
    left.push_str(right);
}

/// The words of Tesseract's table, each with the line Tesseract counts it to.
fn words_of(table: &str) -> Vec<((u32, u32, u32), TextLine)> {
    let mut words = Vec::new();
    for row in table.lines().skip(1) {
        let fields: Vec<&str> = row.split('\t').collect();
        if fields.len() < 12 || fields[0] != "5" {
            continue;
        }
        let word = fields[11].trim();
        let number = |at: usize| fields[at].parse::<f64>().unwrap_or(0.0);
        let key = |at: usize| fields[at].parse::<u32>().unwrap_or(0);
        if word.is_empty() || number(10) < 0.0 {
            continue;
        }
        let frame = Frame {
            x: number(6),
            y: number(7),
            width: number(8),
            height: number(9),
        };
        words.push((
            (key(2), key(3), key(4)),
            TextLine {
                text: word.to_string(),
                frame,
            },
        ));
    }
    words
}

/// Tesseract's table of words, as lines of text.
pub fn parse_tsv(table: &str) -> Vec<TextLine> {
    let mut lines: Vec<((u32, u32, u32), TextLine)> = Vec::new();
    for (line, TextLine { text: word, frame }) in words_of(table) {
        let word = word.as_str();
        match lines.iter_mut().find(|(of, _)| *of == line) {
            Some((_, known)) => {
                let right = (known.frame.x + known.frame.width).max(frame.x + frame.width);
                let bottom = known.frame.bottom().max(frame.bottom());
                known.frame.x = known.frame.x.min(frame.x);
                known.frame.y = known.frame.y.min(frame.y);
                known.frame.width = right - known.frame.x;
                known.frame.height = bottom - known.frame.y;
                join(&mut known.text, word);
            }
            None => lines.push((
                line,
                TextLine {
                    text: word.to_string(),
                    frame,
                },
            )),
        }
    }
    let mut lines: Vec<TextLine> = lines.into_iter().map(|(_, line)| line).collect();
    lines.sort_by(|a, b| {
        a.frame
            .y
            .total_cmp(&b.frame.y)
            .then(a.frame.x.total_cmp(&b.frame.x))
    });
    lines
}

/// What LINE writes under the time of a message of the user's own that was read.
fn is_read_mark(text: &str) -> bool {
    const MARKS: [&str; 6] = ["Read", "已讀", "已读", "既読", "อ่านแล้ว", "읽음"];
    MARKS.iter().any(|mark| {
        text.strip_prefix(mark)
            .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()))
    })
}

/// The time of a message as the recognizer may have read it.
fn clock(line: &TextLine, width: f64, height: f64) -> Option<String> {
    if line.frame.height > height * 0.025 || line.frame.width > width * 0.2 {
        return None;
    }
    let text = line.text.trim().replace('\u{202f}', " ");
    parse::parse_clock(&text).map(|_| text)
}

struct Builder {
    frames: Vec<Frame>,
}

impl Builder {
    fn node(
        &mut self,
        role: Role,
        id: &str,
        value: &str,
        frame: Frame,
        children: Vec<Node>,
    ) -> Node {
        self.frames.push(frame);
        Node {
            role,
            native_role: format!("Recognized#{id}"),
            label: String::new(),
            value: value.to_string(),
            frame,
            handle: self.frames.len() - 1,
            children,
        }
    }
}

fn right(frame: &Frame) -> f64 {
    frame.x + frame.width
}

fn spanning(parts: &[&TextLine]) -> Frame {
    let x = parts.iter().map(|l| l.frame.x).fold(f64::MAX, f64::min);
    let y = parts.iter().map(|l| l.frame.y).fold(f64::MAX, f64::min);
    let r = parts.iter().map(|l| right(&l.frame)).fold(0.0, f64::max);
    let b = parts.iter().map(|l| l.frame.bottom()).fold(0.0, f64::max);
    Frame {
        x,
        y,
        width: r - x,
        height: b - y,
    }
}

/// A count in brackets at the end of a title: the members of a group.
fn without_count(title: &str) -> (&str, &str) {
    let Some(open) = title.rfind('(') else {
        return (title.trim(), "");
    };
    let inside = title[open + 1..].split(')').next().unwrap_or("");
    if !inside.is_empty() && inside.chars().all(|c| c.is_ascii_digit() || c == ',') {
        (title[..open].trim(), inside)
    } else {
        (title.trim(), "")
    }
}

/// The screen of LINE on a phone, put together from the lines of text in its picture, in the
/// shape and under the names Android tells it. The frames of the elements are the second part
/// of the answer, by handle.
pub fn phone_screen(
    lines: &[TextLine],
    width: f64,
    height: f64,
    today: NaiveDate,
) -> (Node, Vec<Frame>) {
    let mut builder = Builder { frames: Vec::new() };
    let whole = Frame {
        x: 0.0,
        y: 0.0,
        width,
        height,
    };
    // Not the status bar of the phone, and not what is no line of text at all.
    let lines: Vec<&TextLine> = lines
        .iter()
        .filter(|l| {
            l.frame.bottom() > height * 0.055
                && !(l.frame.width > width * 0.9 && l.frame.height > height * 0.04)
                && !l.text.trim().is_empty()
        })
        .collect();
    // The bar of tabs at the bottom is what tells the main screen from a chat.
    let tabs: Vec<&&TextLine> = lines
        .iter()
        .filter(|l| l.frame.y > height * 0.94 && l.frame.height < height * 0.02)
        .collect();
    let children = if tabs.len() >= 3 {
        chat_list(&mut builder, &lines, width, height)
    } else {
        chat(&mut builder, &lines, width, height, today)
    };
    let mut root = builder.node(Role::Window, "screen", "", whole, children);
    root.native_role = "Recognized".to_string();
    (root, builder.frames)
}

fn chat_list(builder: &mut Builder, lines: &[&TextLine], width: f64, height: f64) -> Vec<Node> {
    let bottom = height * 0.92;
    // Each chat has the time of its latest message at the right, on the line of its name.
    let marks: Vec<&TextLine> = lines
        .iter()
        .copied()
        .filter(|l| {
            l.frame.x > width * 0.7
                && right(&l.frame) > width * 0.88
                && l.frame.y > height * 0.12
                && l.frame.bottom() < bottom
                && l.frame.height < height * 0.02
                && {
                    let text = l.text.trim().replace('\u{202f}', " ");
                    parse::parse_clock(&text).is_some()
                        || parse::parse_day(&text, NaiveDate::default()).is_some()
                }
        })
        .collect();
    let in_text = |l: &TextLine| l.frame.x > width * 0.17 && l.frame.x < width * 0.7;
    // The rows are all of one height; where the time of a chat was not recognized, its row
    // must not be taken for a part of the one above.
    let mut apart: Vec<f64> = marks
        .windows(2)
        .map(|two| two[1].frame.y - two[0].frame.y)
        .collect();
    apart.sort_by(f64::total_cmp);
    let row_height = apart
        .first()
        .copied()
        .unwrap_or(height * 0.074)
        .max(height * 0.05);
    let mut rows = Vec::new();
    for (at, mark) in marks.iter().enumerate() {
        let top = mark.frame.y - height * 0.02;
        let end = marks
            .get(at + 1)
            .map_or(bottom, |next| next.frame.y - height * 0.02)
            .min(top + row_height);
        let middle = |frame: &Frame| frame.y + frame.height / 2.0;
        let on_the_line =
            |l: &TextLine| (middle(&l.frame) - middle(&mark.frame)).abs() < height * 0.01;
        let mut name: Vec<&TextLine> = lines
            .iter()
            .copied()
            .filter(|l| in_text(l) && on_the_line(l) && l.frame.height > height * 0.011)
            .collect();
        name.sort_by(|a, b| a.frame.x.total_cmp(&b.frame.x));
        if name.is_empty() {
            continue;
        }
        let mut title = String::new();
        for part in &name {
            join(&mut title, part.text.trim());
        }
        let (title, members) = without_count(&title);
        let mut last = String::new();
        for l in lines.iter().filter(|l| {
            in_text(l) && l.frame.y > mark.frame.bottom() && l.frame.bottom() <= end + 4.0
        }) {
            join(&mut last, l.text.trim());
        }
        let unread = lines.iter().any(|l| {
            l.frame.x > width * 0.85 && l.frame.y > mark.frame.bottom() && l.frame.bottom() <= end
        });
        let mut parts = vec![
            builder.node(Role::Text, "name", title, spanning(&name), Vec::new()),
            builder.node(Role::Text, "date", mark.text.trim(), mark.frame, Vec::new()),
        ];
        if !members.is_empty() {
            parts.push(builder.node(Role::Text, "member_count", members, mark.frame, Vec::new()));
        }
        if !last.is_empty() {
            parts.push(builder.node(Role::Text, "last_message", &last, mark.frame, Vec::new()));
        }
        if unread {
            parts.push(builder.node(
                Role::Text,
                "unread_message_count",
                "",
                mark.frame,
                Vec::new(),
            ));
        }
        let frame = Frame {
            x: 0.0,
            y: top,
            width,
            height: end - top,
        };
        rows.push(builder.node(Role::Row, "root", "", frame, parts));
    }
    let top = rows.first().map_or(height * 0.15, |row| row.frame.y);
    let frame = Frame {
        x: 0.0,
        y: top,
        width,
        height: bottom - top,
    };
    vec![builder.node(Role::List, "chat_list_recycler_view", "", frame, rows)]
}

fn chat(
    builder: &mut Builder,
    lines: &[&TextLine],
    width: f64,
    height: f64,
    today: NaiveDate,
) -> Vec<Node> {
    let (top, bottom) = (height * 0.1125, height * 0.918);
    let mut found = Vec::new();
    // The name of the chat stands in the bar at the top, after the arrow back.
    let mut header: Vec<&TextLine> = lines
        .iter()
        .copied()
        .filter(|l| l.frame.y < top && l.frame.x < width * 0.6 && l.frame.height > height * 0.012)
        .collect();
    header.sort_by(|a, b| a.frame.x.total_cmp(&b.frame.x));
    if let Some(first) = header.first() {
        // The arrow back is read as one sign or another.
        let text = first
            .text
            .trim_start_matches(|c: char| !c.is_alphanumeric());
        let (title, _) = without_count(text);
        if !title.is_empty() {
            found.push(builder.node(Role::Text, "header_title", title, first.frame, Vec::new()));
        }
    }

    let inside: Vec<&TextLine> = lines
        .iter()
        .copied()
        .filter(|l| l.frame.y >= top && l.frame.bottom() <= bottom)
        .collect();
    let centred = |l: &TextLine| {
        let middle = l.frame.x + l.frame.width / 2.0;
        (middle - width / 2.0).abs() < width * 0.06 && l.frame.x > width * 0.2
    };
    // What divides the screen into messages: the days, and the time under each message.
    enum Mark<'a> {
        Day(&'a TextLine),
        Time(&'a TextLine, String),
    }
    let mut marks: Vec<Mark> = Vec::new();
    let mut words: Vec<&TextLine> = Vec::new();
    for line in inside.iter().copied() {
        let text = line.text.trim();
        if let Some(time) = clock(line, width, height) {
            marks.push(Mark::Time(line, time));
        } else if centred(line) && parse::parse_day(text, today).is_some() {
            marks.push(Mark::Day(line));
        } else if !is_read_mark(text) {
            words.push(line);
        }
    }
    marks.sort_by(|a, b| {
        let y = |m: &Mark| match m {
            Mark::Day(l) | Mark::Time(l, _) => l.frame.bottom(),
        };
        y(a).total_cmp(&y(b))
    });

    let mut rows = Vec::new();
    let mut after = top;
    for mark in &marks {
        match mark {
            Mark::Day(line) => {
                let text = builder.node(
                    Role::Text,
                    "chat_ui_date_indicator_text",
                    line.text.trim(),
                    line.frame,
                    Vec::new(),
                );
                let frame = Frame {
                    x: 0.0,
                    y: line.frame.y - 10.0,
                    width,
                    height: line.frame.height + 20.0,
                };
                rows.push(builder.node(
                    Role::Row,
                    "chat_ui_row_date_indicator",
                    "",
                    frame,
                    vec![text],
                ));
                after = line.frame.bottom();
            }
            Mark::Time(line, time) => {
                let until = line.frame.bottom() + height * 0.006;
                let middle = |l: &TextLine| l.frame.y + l.frame.height / 2.0;
                let mut said: Vec<&TextLine> = words
                    .iter()
                    .copied()
                    .filter(|l| middle(l) > after && middle(l) <= until)
                    .collect();
                // The picture of who wrote it stands at the very left; the recognizer may read
                // something into it.
                let picture = said.iter().any(|l| right(&l.frame) < width * 0.12);
                said.retain(|l| right(&l.frame) >= width * 0.12);
                // A line in the middle with no time of its own is LINE's, not anybody's.
                let (notices, mut said): (Vec<&TextLine>, Vec<&TextLine>) = said
                    .into_iter()
                    .partition(|l| centred(l) && l.frame.height < height * 0.016);
                for notice in notices {
                    let text = builder.node(
                        Role::Text,
                        "chat_ui_row_system_msg_text",
                        notice.text.trim(),
                        notice.frame,
                        Vec::new(),
                    );
                    let frame = Frame {
                        x: 0.0,
                        y: notice.frame.y - 6.0,
                        width,
                        height: notice.frame.height + 12.0,
                    };
                    rows.push(builder.node(
                        Role::Row,
                        "chat_ui_row_swipeable_framelayout",
                        "",
                        frame,
                        vec![text],
                    ));
                }
                said.sort_by(|a, b| a.frame.y.total_cmp(&b.frame.y));
                // The user's own messages stand at the right, with the time to their left.
                let own = match said.iter().map(|l| l.frame.x).min_by(f64::total_cmp) {
                    Some(left) => line.frame.x < left,
                    None => !picture && line.frame.x >= width * 0.55,
                };
                let mut parts = vec![builder.node(
                    Role::Text,
                    "chat_ui_row_timestamp",
                    time,
                    line.frame,
                    Vec::new(),
                )];
                // In a group the name stands above the bubble, a little to the left of its text.
                if !own && said.len() >= 2 {
                    let rest = said[1..].iter().map(|l| l.frame.x).fold(f64::MAX, f64::min);
                    if said[0].frame.x + width * 0.012 <= rest
                        && said[0].frame.bottom() <= said[1].frame.y + 4.0
                    {
                        let name = said.remove(0);
                        parts.push(builder.node(
                            Role::Text,
                            "chat_ui_row_sender",
                            name.text.trim(),
                            name.frame,
                            Vec::new(),
                        ));
                    }
                }
                let mut text = String::new();
                for part in &said {
                    join(&mut text, part.text.trim());
                }
                let bubble = if said.is_empty() {
                    line.frame
                } else {
                    spanning(&said)
                };
                if !text.is_empty() {
                    parts.push(builder.node(
                        Role::Text,
                        "chat_ui_message_text",
                        &text,
                        bubble,
                        Vec::new(),
                    ));
                }
                if own {
                    let frame = Frame {
                        x: bubble.x.max(width * 0.25),
                        ..bubble
                    };
                    parts.push(builder.node(
                        Role::Other,
                        "chat_ui_row_message_layout",
                        "",
                        frame,
                        Vec::new(),
                    ));
                } else {
                    parts.push(builder.node(
                        Role::Other,
                        "chat_ui_row_thumbnail",
                        "",
                        line.frame,
                        Vec::new(),
                    ));
                }
                let y = bubble.y.min(line.frame.y) - 8.0;
                let frame = Frame {
                    x: 0.0,
                    y,
                    width,
                    height: until - y,
                };
                rows.push(builder.node(
                    Role::Row,
                    "chat_ui_row_swipeable_framelayout",
                    "",
                    frame,
                    parts,
                ));
                after = until;
            }
        }
    }
    let frame = Frame {
        x: 0.0,
        y: top,
        width,
        height: bottom - top,
    };
    found.push(builder.node(Role::List, "chathistory_message_list", "", frame, rows));
    found
}

/// LINE on an Android device, read from screenshots. The device is touched the way
/// [`AndroidLine`] touches it; only the looking is different.
pub struct RecognizedPhone {
    phone: AndroidLine,
    recognizer: Box<dyn Recognizer>,
    frames: Vec<Frame>,
    today: NaiveDate,
}

impl RecognizedPhone {
    pub fn new(phone: AndroidLine, recognizer: Box<dyn Recognizer>) -> Self {
        let today = phone.today();
        Self {
            phone,
            recognizer,
            frames: Vec::new(),
            today,
        }
    }
}

/// How large a PNG picture is, from its first bytes.
fn png_size(png: &[u8]) -> Option<(f64, f64)> {
    if png.len() < 24 || &png[1..4] != b"PNG" {
        return None;
    }
    let number = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    Some((f64::from(number(16)), f64::from(number(20))))
}

impl Screen for RecognizedPhone {
    fn begin(&mut self) -> Result<()> {
        self.phone.begin()
    }

    fn end(&mut self) {
        self.phone.end();
    }

    fn today(&self) -> NaiveDate {
        self.today
    }

    fn utc_offset_minutes(&self) -> Option<i32> {
        self.phone.utc_offset_minutes()
    }

    fn read(&mut self) -> Result<Node> {
        let png = self.phone.screenshot()?;
        let (width, height) = png_size(&png).context("the device gave no picture of its screen")?;
        let lines = self.recognizer.lines(&png)?;
        let (root, frames) = phone_screen(&lines, width, height, self.today);
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            // For diagnosis: the screen as it was understood, without what the chats say.
            eprintln!("picture {width}x{height}, {} lines of text", lines.len());
            for node in root.walk() {
                eprintln!(
                    "  {:>5.0}{:>6.0}{:>6.0}{:>5.0} {} {}",
                    node.frame.x,
                    node.frame.y,
                    node.frame.width,
                    node.frame.height,
                    node.id(),
                    crate::mask(&node.value)
                );
            }
        }
        self.frames = frames;
        Ok(root)
    }

    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        let root = self.read()?;
        let near = |frame: &Frame| (frame.x - list.x).abs() + (frame.y - list.y).abs();
        Ok(root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List)
            .min_by(|a, b| near(&a.frame).total_cmp(&near(&b.frame)))
            .map(|n| n.children.clone())
            .unwrap_or_default())
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        let frame = self
            .frames
            .get(handle)
            .context("that element is from an older picture of the screen")?;
        self.phone
            .tap(frame.x + frame.width / 2.0, frame.y + frame.height / 2.0)
    }

    fn set_text(&mut self, handle: usize, text: &str) -> Result<()> {
        self.phone.set_text(handle, text)
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        self.phone.scroll(list, distance)
    }

    fn back(&mut self) -> Result<bool> {
        Screen::back(&mut self.phone)
    }

    fn scrolled(&self) -> Option<f64> {
        self.phone.scrolled()
    }

    fn waits_for_rest(&self) -> bool {
        self.phone.waits_for_rest()
    }

    fn reading_chat(&mut self, title: &str) {
        self.phone.reading_chat(title);
    }

    fn line_version(&self) -> Option<String> {
        self.phone.line_version()
    }

    fn describe(&self) -> String {
        format!(
            "{}, read by {}",
            self.phone.describe(),
            self.recognizer.describe()
        )
    }
}

/// How far the words found in pictures agree with what the app itself tells, summed up over a
/// run. No word of a chat is kept, only counts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Agreement {
    /// Elements of text the app told.
    pub texts: usize,
    /// Of them, those the picture gave letter for letter.
    pub exact: usize,
    /// The characters the app told, and how many of them the picture gave in the same order.
    pub characters: usize,
    pub found: usize,
    /// The characters the picture gave for those elements. A window often tells more of an
    /// element than it draws (a long message cut short), so how much of what was read is
    /// right says more than how much of what was told was found.
    pub read: usize,
}

/// What a message is measured by: the characters the app told, or, where the screen plainly
/// drew less than that (LINE folds long messages and cuts long lines short) and what it drew
/// was read right, the characters read.
pub(crate) fn measure(told: usize, read: usize, common: usize) -> usize {
    if read >= 4 && read * 5 < told * 4 && common * 10 >= read * 9 {
        read
    } else {
        told
    }
}

/// How many characters two texts have in common, in the same order.
pub(crate) fn in_common(a: &[char], b: &[char]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (at, y) in b.iter().enumerate() {
            let above = row[at + 1];
            row[at + 1] = if x == y {
                diagonal + 1
            } else {
                above.max(row[at])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

fn leaves<'a>(node: &'a mut Node, found: &mut Vec<&'a mut Node>) {
    if node.children.is_empty() {
        if node.role == Role::Text {
            found.push(node);
        }
        return;
    }
    for child in &mut node.children {
        leaves(child, found);
    }
}

/// Give the elements of text of a screen the words found in its picture: where each element is
/// comes from the app, what it says from the picture. What the app itself said they hold is
/// dropped; it only goes into the count of how far the two agree.
pub fn words_into(roots: &mut [Node], words: &[TextLine], agreement: &mut Agreement) {
    let mut texts = Vec::new();
    for root in roots {
        leaves(root, &mut texts);
    }
    let mut held: Vec<Vec<&TextLine>> = vec![Vec::new(); texts.len()];
    for word in words {
        let (x, y) = (
            word.frame.x + word.frame.width / 2.0,
            word.frame.y + word.frame.height / 2.0,
        );
        // A word belongs to the smallest element it lies in.
        let inside = |frame: &Frame| {
            x >= frame.x && x <= frame.x + frame.width && y >= frame.y && y <= frame.bottom()
        };
        let home = texts
            .iter()
            .enumerate()
            .filter(|(_, node)| inside(&node.frame))
            .min_by(|a, b| {
                (a.1.frame.width * a.1.frame.height)
                    .total_cmp(&(b.1.frame.width * b.1.frame.height))
            })
            .map(|(at, _)| at);
        if let Some(at) = home {
            held[at].push(word);
        }
    }
    for (node, words) in texts.into_iter().zip(held) {
        let seen = written(words);
        if !node.value.trim().is_empty() {
            agreement.count(&node.value, &seen);
        }
        node.value = seen;
    }
}

/// Words put together as they are written: line by line from the top, each from the left.
/// Words whose middles are less than half a word's height apart stand on one line.
pub(crate) fn written(mut words: Vec<&TextLine>) -> String {
    words.sort_by(|a, b| a.frame.y.total_cmp(&b.frame.y));
    let mut lines: Vec<Vec<&TextLine>> = Vec::new();
    for word in words {
        let middle = word.frame.y + word.frame.height / 2.0;
        match lines.last_mut() {
            Some(line)
                if line.iter().any(|other| {
                    (other.frame.y + other.frame.height / 2.0 - middle).abs()
                        < other.frame.height.max(word.frame.height) / 2.0
                }) =>
            {
                line.push(word)
            }
            _ => lines.push(vec![word]),
        }
    }
    let mut seen = String::new();
    for mut line in lines {
        line.sort_by(|a, b| a.frame.x.total_cmp(&b.frame.x));
        for word in line {
            join(&mut seen, &word.text);
        }
    }
    seen
}

impl Agreement {
    /// Take one text into the count: what the app told and what the picture gave.
    fn count(&mut self, told: &str, read: &str) {
        let plain = |text: &str| {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<Vec<_>>()
        };
        let (told, read) = (plain(told), plain(read));
        self.texts += 1;
        self.exact += usize::from(told == read);
        self.characters += told.len();
        self.read += read.len();
        self.found += in_common(&told, &read);
    }
}

/// How far the words found in the picture of a window agree with what the app tells of the
/// rows of its lists, for the rows that are in view. Nothing of what they say is kept.
pub fn rows_against(root: &Node, words: &[TextLine]) -> Agreement {
    let mut agreement = Agreement::default();
    for list in root.walk().into_iter().filter(|n| n.role == Role::List) {
        for row in &list.children {
            let frame = row.frame;
            if frame.height <= 0.0 || frame.y < list.frame.y || frame.bottom() > list.frame.bottom()
            {
                continue;
            }
            // What the row says: its own name, or else what the texts inside it say.
            let told = if row.text().trim().is_empty() {
                row.walk()
                    .into_iter()
                    .map(Node::text)
                    .filter(|text| !text.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                row.text().to_string()
            };
            if told.trim().is_empty() {
                continue;
            }
            let inside = words
                .iter()
                .filter(|word| {
                    let (x, y) = (
                        word.frame.x + word.frame.width / 2.0,
                        word.frame.y + word.frame.height / 2.0,
                    );
                    x >= frame.x
                        && x <= frame.x + frame.width
                        && y >= frame.y
                        && y <= frame.bottom()
                })
                .collect();
            let read = written(inside);
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                // For diagnosis, without what the row says: sizes and counts.
                let mut one = Agreement::default();
                one.count(&told, &read);
                eprintln!(
                    "row {:.0}x{:.0} at {:.0},{:.0}: told {} characters, read {}, in common {}",
                    frame.width,
                    frame.height,
                    frame.x,
                    frame.y,
                    one.characters,
                    read.chars().filter(|c| !c.is_whitespace()).count(),
                    one.found
                );
            }
            agreement.count(&told, &read);
        }
    }
    agreement
}

/// The element of a message's text, as LINE for Android names it.
const MESSAGE: &str = "chat_ui_message_text";

/// LINE on an Android device, read both ways at once: what the chat says and where comes
/// from the app, as in [`AndroidLine`], and is what is kept; each message is then laid against
/// the picture of the screen, which says how much of it could really be seen there.
pub struct HybridPhone {
    phone: AndroidLine,
    recognizer: Box<dyn Recognizer>,
    /// For each message looked at: how many characters the app told, and how many of them
    /// the picture gave.
    seen: std::collections::HashMap<String, (usize, usize)>,
    /// How many elements lay under something else when they were looked at, and kept what
    /// the app told of them.
    covered: usize,
    /// The picture the latest look at the rows was laid against, if it took one.
    picture: Option<Vec<u8>>,
    /// No message is looked at before then: the list stands still meanwhile, most of a second.
    not_before: Option<Instant>,
}

impl HybridPhone {
    pub fn new(phone: AndroidLine, recognizer: Box<dyn Recognizer>) -> Self {
        Self {
            phone,
            recognizer,
            seen: std::collections::HashMap::new(),
            covered: 0,
            picture: None,
            not_before: None,
        }
    }

    /// Lay the messages in view that were not looked at before against a picture of the
    /// screen. What the app told stays; the picture only says how much of it could be seen.
    /// `covers` is what lies over the elements on the screen: under it the picture shows the
    /// cover, not the element, so such an element is not judged.
    ///
    /// A quarter of the time goes into this at most: messages that come by meanwhile are not
    /// looked at.
    fn see(&mut self, roots: &mut [Node], covers: &[Frame], list: Frame) -> Result<()> {
        if self.not_before.is_some_and(|then| Instant::now() < then) {
            return Ok(());
        }
        let hidden = |frame: &Frame| covers.iter().any(|c| crate::android::overlap(c, frame));
        let mut texts = Vec::new();
        for root in roots.iter_mut() {
            leaves(root, &mut texts);
        }
        let before = texts.len();
        texts.retain(|node| node.id() == MESSAGE && !node.value.trim().is_empty());
        let messages = texts.len();
        texts.retain(|node| !hidden(&node.frame));
        self.covered += messages - texts.len();
        // Whole on the screen, and not looked at before.
        texts.retain(|node| {
            node.frame.y >= list.y
                && node.frame.bottom() <= list.bottom()
                && !self.seen.contains_key(&node.value)
        });
        if texts.is_empty() {
            return Ok(());
        }
        let began = Instant::now();
        let png = self.phone.screenshot()?;
        let pictured = began.elapsed();
        let frames: Vec<Frame> = texts.iter().map(|node| node.frame).collect();
        // A recognizer that reads one place at a time is shown each element for itself;
        // another reads the whole picture, and its words go to the element they lie in.
        let read: Vec<String> = match self.recognizer.texts_at(&png, &frames)? {
            Some(read) => read,
            None => {
                let words = self.recognizer.words(&png)?;
                frames
                    .iter()
                    .map(|frame| {
                        written(
                            words
                                .iter()
                                .filter(|word| {
                                    let x = word.frame.x + word.frame.width / 2.0;
                                    let y = word.frame.y + word.frame.height / 2.0;
                                    x >= frame.x
                                        && x <= frame.x + frame.width
                                        && y >= frame.y
                                        && y <= frame.bottom()
                                })
                                .collect(),
                        )
                    })
                    .collect()
            }
        };
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!(
                "seen: picture {} ms, {} of {before} texts read in {} ms",
                pictured.as_millis(),
                frames.len(),
                (began.elapsed() - pictured).as_millis()
            );
        }
        for (node, shown) in texts.into_iter().zip(read) {
            let plain =
                |text: &str| -> Vec<char> { text.chars().filter(|c| !c.is_whitespace()).collect() };
            let (said, shown) = (plain(&node.value), plain(&shown));
            let found = in_common(&said, &shown);
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                // counts only: no word of the chat
                eprintln!(
                    "check: told {} read {} common {} at {:.0},{:.0} {:.0}x{:.0}",
                    said.len(),
                    shown.len(),
                    found,
                    node.frame.x,
                    node.frame.y,
                    node.frame.width,
                    node.frame.height
                );
            }
            let of = measure(said.len(), shown.len(), found);
            self.seen.insert(node.value.clone(), (of, found));
        }
        self.picture = Some(png);
        self.not_before = Some(Instant::now() + began.elapsed() * 3);
        Ok(())
    }
}

impl Screen for HybridPhone {
    fn begin(&mut self) -> Result<()> {
        self.phone.begin()
    }

    fn end(&mut self) {
        self.phone.end();
    }

    fn today(&self) -> NaiveDate {
        self.phone.today()
    }

    fn utc_offset_minutes(&self) -> Option<i32> {
        self.phone.utc_offset_minutes()
    }

    fn read(&mut self) -> Result<Node> {
        // What the reader finds its way by (the title of a chat, the buttons) stays as the
        // app tells it: the screen shortens a long title, and a chat taken for another is
        // worse than a misread word. Only what is kept, the messages, comes from the picture.
        self.phone.read()
    }

    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        self.picture = None;
        let mut rows = self.phone.rows_in_view(list)?;
        // The rows of the list of chats are found by, not kept: they stay as told, too.
        let messages = rows
            .iter()
            .any(|row| row.walk().iter().any(|n| n.id().starts_with("chat_ui_")));
        if messages {
            let covers = self.phone.covers().to_vec();
            if let Err(error) = self.see(&mut rows, &covers, list) {
                eprintln!("check: {error:#}");
            }
        }
        Ok(rows)
    }

    fn draws_unread(&mut self, row: usize) -> Option<bool> {
        self.phone.draws_unread(row)
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        self.phone.press(handle)
    }

    fn set_text(&mut self, handle: usize, text: &str) -> Result<()> {
        self.phone.set_text(handle, text)
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        self.phone.scroll(list, distance)
    }

    fn back(&mut self) -> Result<bool> {
        Screen::back(&mut self.phone)
    }

    fn scrolled(&self) -> Option<f64> {
        self.phone.scrolled()
    }

    fn step_part(&self) -> f64 {
        self.phone.step_part()
    }

    fn shown(&mut self, list: Frame) -> Result<Option<crate::keep::Shown>> {
        use crate::keep::{Dots, Shown};
        match self.picture.take() {
            Some(png) => Ok(self
                .phone
                .shows_chat()
                .then(|| Shown::of(Dots::Png(png), list, 0.0, 0.0, 1.0))),
            None => self.phone.shown(list),
        }
    }

    fn covered(&self) -> &[Frame] {
        self.phone.covered()
    }

    fn seen(&self, text: &str) -> Option<u8> {
        let (told, found) = self.seen.get(text)?;
        (*told > 0).then(|| (found * 100 / told).min(100) as u8)
    }

    fn agreement(&self) -> Option<Agreement> {
        // Summed up over the messages looked at, each by what it is measured by.
        let mut sum = Agreement::default();
        for (of, found) in self.seen.values() {
            sum.texts += 1;
            sum.exact += usize::from(found == of);
            sum.characters += of;
            sum.found += found;
            sum.read += found;
        }
        Some(sum)
    }

    fn waits_for_rest(&self) -> bool {
        self.phone.waits_for_rest()
    }

    fn reading_chat(&mut self, title: &str) {
        self.phone.reading_chat(title);
    }

    fn line_version(&self) -> Option<String> {
        self.phone.line_version()
    }

    fn describe(&self) -> String {
        format!(
            "{}, checked by {}",
            self.phone.describe(),
            self.recognizer.describe()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::phone;

    #[test]
    fn a_folded_message_is_measured_by_what_the_screen_drew() {
        // 856 characters told, 150 drawn and read right: measured by the 150
        assert_eq!(measure(856, 150, 149), 150);
        // read short and wrong: by what was told
        assert_eq!(measure(40, 20, 9), 40);
        // nearly all of it read: by what was told
        assert_eq!(measure(30, 28, 28), 30);
        // two characters prove nothing
        assert_eq!(measure(30, 2, 2), 30);
    }

    #[test]
    fn words_go_to_the_element_they_lie_in() {
        let text = |value: &str, x: f64, y: f64, width: f64, height: f64| Node {
            role: Role::Text,
            native_role: "android.widget.TextView".to_string(),
            label: String::new(),
            value: value.to_string(),
            frame: Frame {
                x,
                y,
                width,
                height,
            },
            handle: 0,
            children: Vec::new(),
        };
        let mut row = text("", 0.0, 0.0, 1000.0, 200.0);
        row.role = Role::Row;
        row.children = vec![
            text("see you at nine", 100.0, 20.0, 600.0, 120.0),
            text("09:05", 720.0, 100.0, 120.0, 40.0),
            text("gone", 100.0, 150.0, 300.0, 40.0),
        ];
        let words = [
            line("at", 290.0, 82.0, 60.0, 40.0),
            line("see", 110.0, 30.0, 90.0, 40.0),
            line("you", 210.0, 32.0, 90.0, 40.0),
            line("nine", 110.0, 80.0, 120.0, 40.0),
            line("09:05", 725.0, 102.0, 110.0, 36.0),
            line("stray", 900.0, 10.0, 80.0, 30.0),
        ];
        let mut agreement = Agreement::default();
        words_into(std::slice::from_mut(&mut row), &words, &mut agreement);
        let values: Vec<&str> = row.children.iter().map(|n| n.value.as_str()).collect();
        // The second line was found in another order than it is written, and one text not at
        // all: what the app said about it is not kept.
        assert_eq!(values, ["see you nine at", "09:05", ""]);
        assert_eq!(
            agreement,
            Agreement {
                texts: 3,
                exact: 1,
                characters: 12 + 5 + 4,
                found: 10 + 5,
                read: 12 + 5,
            }
        );
    }

    fn line(text: &str, x: f64, y: f64, width: f64, height: f64) -> TextLine {
        TextLine {
            text: text.to_string(),
            frame: Frame {
                x,
                y,
                width,
                height,
            },
        }
    }

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 27).unwrap()
    }

    #[test]
    fn the_table_of_words_becomes_lines() {
        let table = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                     4\t1\t1\t1\t1\t0\t100\t200\t300\t40\t-1\t\n\
                     5\t1\t1\t1\t1\t1\t100\t200\t80\t40\t91\tsee\n\
                     5\t1\t1\t1\t1\t2\t200\t202\t60\t38\t90\tyou\n\
                     5\t1\t2\t1\t1\t1\t100\t300\t40\t40\t80\t明\n\
                     5\t1\t2\t1\t1\t2\t150\t300\t40\t40\t80\t天\n\
                     5\t1\t2\t1\t1\t3\t200\t300\t40\t40\t80\t見\n";
        let lines = parse_tsv(table);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "see you");
        assert_eq!(lines[0].frame.width, 160.0);
        assert_eq!(lines[1].text, "明天見");
    }

    #[test]
    fn a_chat_list_is_told_by_the_times_at_the_right() {
        let lines = [
            line("Chats", 44.0, 177.0, 133.0, 41.0),
            line("Hiking club (12)", 206.0, 412.0, 400.0, 44.0),
            line("10:21 PM", 919.0, 414.0, 117.0, 21.0),
            line("see you on Sunday", 207.0, 461.0, 500.0, 40.0),
            line("Ann", 206.0, 590.0, 100.0, 40.0),
            line("Yesterday", 900.0, 592.0, 136.0, 21.0),
            line("ok", 206.0, 640.0, 60.0, 40.0),
            line("3", 980.0, 650.0, 30.0, 30.0),
            line("Home", 105.0, 2287.0, 62.0, 17.0),
            line("Chats", 375.0, 2286.0, 60.0, 18.0),
            line("VOOM", 630.0, 2287.0, 92.0, 17.0),
            line("Wallet", 908.0, 2287.0, 74.0, 17.0),
        ];
        let (root, frames) = phone_screen(&lines, 1080.0, 2400.0, day());
        let window = phone::window(&root).expect("LINE's screen");
        let list = window.chat_list.expect("the chat list");
        assert!(window.message_list.is_none());
        let rows: Vec<_> = list
            .children
            .iter()
            .filter_map(|row| phone::chat_row(row, day()))
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title.as_deref(), Some("Hiking club"));
        assert_eq!(rows[0].unread, Some(false));
        assert_eq!(rows[1].title.as_deref(), Some("Ann"));
        assert_eq!(rows[1].unread, Some(true));
        assert_eq!(rows[1].last, day().pred_opt());
        // A row is pressed in its middle.
        assert!(frames[rows[0].handle].height > 100.0);
    }

    #[test]
    fn a_chat_is_told_by_the_time_under_each_message() {
        use parse::{Item, Sender};
        let lines = [
            line("< Hiking club (12)", 54.0, 175.0, 400.0, 48.0),
            line("Yesterday", 479.0, 312.0, 124.0, 28.0),
            // Somebody else, in a group: the name above the bubble.
            line("Ann", 118.0, 400.0, 60.0, 30.0),
            line("are we still on", 150.0, 450.0, 300.0, 40.0),
            line("for Sunday?", 150.0, 500.0, 220.0, 40.0),
            line("9:41 PM", 470.0, 512.0, 100.0, 30.0),
            // The user's own, read by three.
            line("Read 3", 640.0, 600.0, 70.0, 20.0),
            line("9:45 PM", 620.0, 628.0, 100.0, 30.0),
            line("yes", 760.0, 610.0, 80.0, 40.0),
            // A sticker of the user's own: a time and nothing to read.
            line("9:46 PM", 640.0, 900.0, 100.0, 30.0),
            line("Aa", 200.0, 2290.0, 40.0, 30.0),
        ];
        let (root, _) = phone_screen(&lines, 1080.0, 2400.0, day());
        let window = phone::window(&root).expect("LINE's screen");
        assert_eq!(window.title.as_deref(), Some("Hiking club"));
        let list = window.message_list.expect("the messages");
        let items: Vec<Item> = list
            .children
            .iter()
            .flat_map(|row| phone::entries(row, day()))
            .map(|found| found.item)
            .collect();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], Item::Date(day().pred_opt().unwrap()));
        let Item::Message { sender, text, .. } = &items[1] else {
            panic!("a message")
        };
        assert_eq!(*sender, Sender::Named("Ann".to_string()));
        assert_eq!(text, "are we still on for Sunday?");
        let Item::Message { sender, text, .. } = &items[2] else {
            panic!("a message")
        };
        assert_eq!(*sender, Sender::Me);
        assert_eq!(text, "yes");
        let Item::Message { sender, text, .. } = &items[3] else {
            panic!("a message")
        };
        assert_eq!(*sender, Sender::Me);
        assert_eq!(text, parse::MEDIA_PLACEHOLDER);
    }
}
